# arch_identity.py - routing-dump arch-identity guard (minimal form).
#
# Reused gen routing is dumped (dump_routing.py) as opaque {tile,index} ints that are
# valid ONLY for a fixed nextpnr-xilinx fork commit + chipdb build. A rebuild that shifts
# wire/pip indexing would silently rebind a stale dump to the WRONG wires. This module stamps every routing dump with the arch identity and lets
# consumers REFUSE (hard error) a dump whose stamp != the current arch identity.
#
# The load-bearing key is the CHIPDB sha256: the dumped {tile,index} indices are an
# encoding of the chipdb (.bba/.bin), so a chipdb rebuild that shifts indexing changes
# this hash. The nextpnr fork commit is recorded best-effort and treated as ADVISORY:
# the in-image nextpnr is built from a COPY of the submodule with no .git (Dockerfile),
# so the commit can't always be read inside the bind container.
#
# Both the producer (dump_routing.py, --post-route, host nextpnr) and bind-side consumers
# import this. __file__ resolves the repo root, which is the host worktree on the host and
# /repo in the bind container; the chipdb under toolchains/opensstore/build/chipdb/ is
# reachable identically in both, so the stamp computed at dump time and at bind time match
# for a faithful (non-stale) dump.
#
# A stronger form (store routing by prjxray-stable wire/pip names and resolve to
# {tile,index} at bind time) is not built.
import os
import sys
from pathlib import Path

_HERE = os.path.dirname(os.path.abspath(__file__))
_SPLIT_DIR = os.path.dirname(_HERE)
if _SPLIT_DIR not in sys.path:
    sys.path.insert(0, _SPLIT_DIR)
from split_util import sha256_file as _sha256_file  # noqa: E402
# bind -> split_flow -> opensstore -> repo root
_OPENSSTORE = Path(__file__).resolve().parents[2]
_ROOT = str(_OPENSSTORE.parents[1])
_CHIPDB_DIR = str(_OPENSSTORE / "build" / "chipdb")
_NEXTPNR_SUBMODULE = os.path.relpath(_OPENSSTORE / "nextpnr-xilinx", _ROOT)


def _chipdb_path():
    """Resolve the chipdb the bind/gen builds use, relative to this file (host or /repo)."""
    # sstore passes the compiled part's own chipdb (whatever the part) to the routing
    # producer/consumer child processes.  The directory scan below is a developer
    # fallback and knows only the Basys3 die when several chipdbs are present.
    configured = os.environ.get("SHORTSHIFT_ARCH_CHIPDB")
    if configured:
        cp = os.path.abspath(configured)
        if os.path.isfile(cp):
            return cp
    if os.path.isdir(_CHIPDB_DIR):
        bins = sorted(f for f in os.listdir(_CHIPDB_DIR) if f.endswith(".bin"))
        if len(bins) == 1:
            return os.path.join(_CHIPDB_DIR, bins[0])
        # >1 part chipdb present: pin the Basys3 part so the key stays deterministic.
        cand = os.path.join(_CHIPDB_DIR, "xc7a50tcpg236.bin")
        if os.path.exists(cand):
            return cand
    return None


def _nextpnr_commit():
    """Best-effort (ADVISORY) submodule commit the superproject pins. None if unreadable
    (e.g. inside the bind container, where nextpnr has no .git)."""
    try:
        dotgit = os.path.join(_ROOT, _NEXTPNR_SUBMODULE, ".git")
        gitdir = dotgit
        if os.path.isfile(dotgit):
            line = open(dotgit).read().strip()
            if line.startswith("gitdir:"):
                gitdir = os.path.abspath(
                    os.path.join(os.path.dirname(dotgit), line.split(":", 1)[1].strip()))
        head = open(os.path.join(gitdir, "HEAD")).read().strip()
        if head.startswith("ref:"):
            return open(os.path.join(gitdir, head.split(None, 1)[1])).read().strip()
        if len(head) == 40:
            return head
    except Exception:
        pass
    return None


def stamp():
    """The arch identity to embed in a routing dump (dump_routing.py -> state['arch'])."""
    cp = _chipdb_path()
    configured_sha = os.environ.get("SHORTSHIFT_ARCH_CHIPDB_SHA256")
    return {
        "schema": 1,
        "chipdb_sha256": configured_sha or (_sha256_file(cp) if cp else None),
        "chipdb_name": os.path.basename(cp) if cp else None,
        "nextpnr_commit": _nextpnr_commit(),
    }


def assert_matches(dumped, who="routing_consumer"):
    """Hard-refuse a routing dump whose arch identity != the current arch.

    Enforced key: chipdb_sha256 -- the dumped {tile,index} ints are only valid for the
    chipdb they were produced against. A missing/None stamp is ALSO refused (a dump from
    before this guard, which cannot be proven current). nextpnr_commit is advisory: warned
    on, not enforced, since it is unreadable in the container.
    Raises RuntimeError on any refusal (the bind aborts)."""
    cur = stamp()
    if not dumped or dumped.get("chipdb_sha256") is None:
        raise RuntimeError(
            "[%s] routing dump has no arch-identity stamp (chipdb_sha256). Refusing to "
            "bind opaque {tile,index} routing that cannot be proven current -- re-dump the "
            "gen against this nextpnr+chipdb (rebuild the gen)." % who)
    if cur.get("chipdb_sha256") is None:
        raise RuntimeError(
            "[%s] cannot resolve the current chipdb to validate the routing dump's arch "
            "identity (looked under %s)." % (who, _CHIPDB_DIR))
    if dumped["chipdb_sha256"] != cur["chipdb_sha256"]:
        raise RuntimeError(
            "[%s] STALE routing dump: chipdb sha256 mismatch -- the dumped {tile,index} "
            "indices were produced against a DIFFERENT chipdb build and would rebind to "
            "the WRONG wires.\n  dump:    %s (%s)\n  current: %s (%s)\nRe-dump the gen "
            "against the current nextpnr+chipdb (rebuild the gen)." % (
                who, dumped["chipdb_sha256"], dumped.get("chipdb_name"),
                cur["chipdb_sha256"], cur.get("chipdb_name")))
    dc, cc = dumped.get("nextpnr_commit"), cur.get("nextpnr_commit")
    if dc and cc and dc != cc:
        print("[%s] WARNING: nextpnr fork commit differs (dump %s vs current %s); chipdb "
              "matches so {tile,index} indexing is presumed valid, but verify the fork "
              "did not change the routing serialisation." % (who, dc, cc))
