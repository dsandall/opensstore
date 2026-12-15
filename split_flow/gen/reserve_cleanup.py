# reserve_cleanup.py — GEN-build --post-route hook paired with reserve_corridor.py
# Unbinds every wire of the $seam_blocker$ reservation net BEFORE the
# routed.json --write and the gen_state dump, so the cached gen artifacts carry no
# trace of the reservation — the corridor arrives EMPTY at the bind, which is the
# whole point. Then chains the displaced dump_routing.py (the normal --post-route
# occupant) so gen_state.json is still emitted from this same run.
#
# Prints how many blocker wires were released (must equal what
# reserve_corridor bound — a mismatch means something ripped the blocker mid-route).
import os
import sys

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
BLOCKER_NET = "$seam_blocker$"

released = 0
blocker = None
for nname, net in ctx.nets:
    if nname == BLOCKER_NET:
        blocker = net
        break
def _wire_keys(net):
    """net.wires is a wrapped WireMap; iteration yields KeyValue objects (.first =
    WireId) — normalize to wire-name strings (tuple/bare fallbacks kept for safety)."""
    out = []
    for item in net.wires:
        if hasattr(item, "first"):
            out.append(str(item.first))
        elif isinstance(item, tuple):
            out.append(str(item[0]))
        else:
            out.append(str(item))
    return out


if blocker is not None:
    wires = _wire_keys(blocker)
    for s in wires:
        try:
            ctx.unbindWire(s)
            released += 1
        except Exception as e:
            print(f"[reserve_cleanup] unbindWire({s}) failed: {e}")
    print(f"[reserve_cleanup] released {released} reserved wires from {BLOCKER_NET}")
else:
    print("[reserve_cleanup] no blocker net in this run (measure-only or reservation off)")

# ── corridor-occupancy metric (both modes): how much of the gen's OWN routing sits in
# the corridor tiles reserve_corridor computed? This is the spill the reservation is
# supposed to eliminate — measure-only runs (depth<0) give the baseline number.
import json  # noqa: E402
_gen_dir = os.environ.get("BOUNDARY_GEN_BUILD_DIR", "build/opensstore-gen")
try:
    _side = json.load(open(f"{_gen_dir}/corridor_tiles.json"))
    _tiles = set(_side["tiles"])
    # split by class: "blockable" = general routing the reservation governs;
    # "excluded" = the clock/const/ctrl groups reserve_corridor deliberately leaves
    # bindable — those legitimately remain in the corridor either way.
    _EXCL = ("CLK", "PSEUDO", "CTRL", "GFA", "PHASER")   # keep = reserve_corridor._EXCLUDE
    occ_block, occ_excl = 0, 0
    occ_nets = set()
    for nname, net in ctx.nets:
        if nname == BLOCKER_NET:
            continue
        for s in _wire_keys(net):
            tile, _, wn = s.partition("/")
            if tile in _tiles:
                if any(t in wn for t in _EXCL):
                    occ_excl += 1
                else:
                    occ_block += 1
                    occ_nets.add(nname)
    print(f"[reserve_cleanup] corridor occupancy (depth={_side['depth']}, "
          f"INT cols {_side['int_cols']}): {occ_block} blockable-class wires of "
          f"{len(occ_nets)} gen nets inside the corridor "
          f"(+{occ_excl} clock/const/ctrl-class, outside the reservation's scope)")
    # offender dump: which wires survived a full reservation, and who
    # does ctx think owns them (net.wires entry vs the global wire binding)
    if _side["depth"] > 0 and occ_block:
        shown = 0
        for nname, net in ctx.nets:
            if nname == BLOCKER_NET or shown >= 10:
                continue
            for s in _wire_keys(net):
                tile, _, wn = s.partition("/")
                if tile in _tiles and not any(t in wn for t in _EXCL):
                    owner = ctx.getBoundWireNet(s)
                    was_reserved = s in set(_side.get("reserved_wires") or [])
                    print(f"[reserve_cleanup]   offender {s} in net={nname} "
                          f"boundTo={getattr(owner, 'name', None)} reserved={was_reserved}")
                    shown += 1
                    if shown >= 10:
                        break
except FileNotFoundError:
    pass

# chain the displaced hook: gen_state.json must still be dumped from this run.
# Fresh globals with __file__ pointed at the chained script — exec inherits the
# caller's __file__ otherwise, which breaks dump_routing's sys.path/arch_identity.
_DUMP = os.path.join(os.path.dirname(_THIS_DIR), "bind", "dump_routing.py")
try:
    _g = {"ctx": ctx, "__file__": _DUMP, "__name__": "__main__"}
    exec(compile(open(_DUMP).read(), _DUMP, "exec"), _g)
except SystemExit:
    pass
