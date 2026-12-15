#!/usr/bin/env python3
"""Contract: every bind publishes a keyed package whose manifest member
sha256s match the stored bytes, addressed by bind_stats.bind_action_key. Validates the most
recent two_gen_pipeline bind + its package; SKIPs when no bind/store exists here."""
import hashlib
import json
import os
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
EX = REPO / "examples" / "gen_pipeline"
STATS = EX / "build" / "opensstore-bind" / "bind_stats.json"

# bind_routed.json + the floorplan snapshot are DEFAULT members: a package must preserve
# the routed design + the exact floorplan it solved under, not just the flashable
# bitstream. An older package fails this gate — rebuild the bind to regenerate it.
REQUIRED_MEMBERS = {
    "bind.fasm", "bind.bit", "bind_stats.json", "bind_top.v",
    "glue_source.json", "bind_route.out",
    "bind_routed.json", "floorplan.resolved.json", "floorplan.provenance.json",
}


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def main():
    if not STATS.exists():
        print(f"SKIP test_store_bind_package: {STATS} absent (no bind built here)")
        return 0
    d = json.load(open(STATS))
    key = d.get("bind_action_key")
    if not key:
        print("SKIP test_store_bind_package: bind_stats has no bind_action_key "
              "(stale build or the SPLIT_BIND_PY path)")
        return 0
    pkg = EX / ".sstore" / "actions" / "bind" / key
    if not pkg.is_dir():
        print(f"SKIP test_store_bind_package: package {key[:16]}… not in store "
              "(store wiped since the build)")
        return 0
    man = json.load(open(pkg / "manifest.json"))
    assert man["bind_action_key"] == key
    members = man["members"]
    missing = REQUIRED_MEMBERS - set(members)
    assert not missing, f"package missing required members: {missing}"
    # every member's bytes match its manifest sha (the package is the durable address —
    # a specific run-nonced .bit is only citable through this hash table)
    for name, want in members.items():
        got = sha(pkg / name)
        assert got == want, f"{name}: {got} != {want}"
    # the packaged stats are the ORIGINAL run's (never a from_cache copy of a copy)
    pkg_stats = json.loads((pkg / "bind_stats.json").read_text())
    assert not pkg_stats.get("from_cache"), "a package must hold the original solve's stats"
    assert pkg_stats["bind_action_key"] == key
    # the packaged floorplan is THE floorplan bind_stats claims placed the gens, and its
    # bytes were verified against the selected content key at package time
    prov = json.loads((pkg / "floorplan.provenance.json").read_text())
    assert prov["content_key"] == pkg_stats["floorplan"]["content_key"], \
        "packaged floorplan provenance disagrees with bind_stats.floorplan"
    assert prov["verified"] is True, \
        "floorplan bytes changed between resolve and bind (snapshot unverified)"
    print(f"PASS 1 test (bind package {key[:16]}…: {len(members)} members verified)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
