# reserve_corridor.py — GEN-build --pre-route hook: "crudest possible"
# egress-corridor reservation.
#
# Mechanism: bind every general-routing wire owned by the INT tiles in a window of
# D interconnect columns just OUTSIDE the gen's boundary edge to a driverless blocker
# net, so the gen's standalone router keeps its interior routing OUT of the seam
# corridor. The cached gen routing then arrives egress-clear by construction, which a
# bind-time halo cannot deliver. The blocker net has no
# driver cell, so dump_routing skips it (gen_state stays clean); reserve_cleanup.py
# (--post-route) unbinds it before the routed.json --write, so nothing is cached and
# nothing needs ripping at bind — the reservation exists only inside this P&R run.
#
# Enabled by SPLIT_GEN_RESERVE_CORRIDOR=<D> (reservation depth in INT columns; unset/0
# = hook not installed, module_gen.mk swaps it in). Chained: emit_gen_manifest.py runs
# first (this hook occupies its --pre-route slot).
#
# Prints wires bound / already-bound / excluded-by-group, per tile column.
import json
import os
import re
import sys

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))

# ── 1. the displaced hook: the manifest must still be emitted ────────────────
# (fresh globals with the chained script's own __file__ — exec inherits the caller's
# otherwise, which breaks any path-relative import in the chained hook)
_MANIFEST = os.path.join(_THIS_DIR, "emit_gen_manifest.py")
try:
    _g = {"ctx": ctx, "__file__": _MANIFEST, "__name__": "__main__"}
    exec(compile(open(_MANIFEST).read(), _MANIFEST, "exec"), _g)
except SystemExit:
    pass

BLOCKER_NET = "$seam_blocker$"
# Wire-name groups that must stay bindable/available: clock + control distribution and
# the pseudo const network are global fabric, not seam corridor capacity.
_EXCLUDE = ("CLK", "PSEUDO", "CTRL", "GFA", "PHASER")

depth = int(os.environ.get("SPLIT_GEN_RESERVE_CORRIDOR", "0") or "0")
# depth > 0: reserve |depth| INT columns.  depth < 0: MEASURE-ONLY — compute the same
# corridor tile set but bind nothing; reserve_cleanup counts how much of the gen's own
# routing lands in the corridor either way (the baseline-vs-reserved spill metric).
if depth == 0:
    print("[reserve_corridor] SPLIT_GEN_RESERVE_CORRIDOR unset/0 — no reservation")
else:
    gen_dir = os.environ.get("BOUNDARY_GEN_BUILD_DIR", "build/opensstore-gen")
    lb = json.load(open(f"{gen_dir}/logical_boundary.json"))
    pid = lb["partition_id"]
    fp = json.load(open(os.environ["SPLIT_FLOORPLAN_JSON"]))
    blk = fp["gen_regions"][pid]
    grid = blk["nextpnr_grid"]
    if "rects" in grid:
        raise RuntimeError("[reserve_corridor] compound gen regions are not supported by the "
                           "single-edge corridor hook; use per-interface reservation")
    edge = (blk.get("boundary_zone") or {}).get("edge")
    if edge not in ("left", "right"):
        raise RuntimeError(f"[reserve_corridor] partition={pid}: boundary edge {edge!r} "
                           "unsupported (need left/right)")

    # ── 2. grid→Vivado tile-coordinate maps from the CLB bels:
    # CLB and its paired INT tile share X/Y in this arch.
    _xy = re.compile(r"_X(\d+)Y(\d+)$")
    xmap, ymap = {}, {}
    for bel in ctx.getBels():
        s = str(bel)
        tile = s.split("/")[0]
        if tile[:3] == "CLB" and "PSEUDO_GND" in s:
            loc = ctx.getBelLocation(s)
            m = _xy.search(tile)
            xmap[loc.x] = int(m.group(1))
            ymap[loc.y] = int(m.group(2))

    d = abs(depth)
    if edge == "right":
        ex = grid["x1"]
        if ex not in xmap:
            raise RuntimeError(f"[reserve_corridor] {pid}: edge col grid x={ex} has no CLB map")
        cols = range(xmap[ex] + 1, xmap[ex] + 1 + d)
    else:
        ex = grid["x0"]
        if ex not in xmap:
            raise RuntimeError(f"[reserve_corridor] {pid}: edge col grid x={ex} has no CLB map")
        cols = range(xmap[ex] - d, xmap[ex])
    rows = sorted({ymap[y] for y in range(grid["y0"], grid["y1"] + 1) if y in ymap})
    tiles = {f"INT_{lr}_X{c}Y{r}" for c in cols for lr in ("L", "R") for r in rows}

    sidecar = {"partition": pid, "depth": depth, "edge": edge,
               "int_cols": list(cols), "rows": rows, "tiles": sorted(tiles)}

    if depth < 0:
        print(f"[reserve_corridor] partition={pid} edge={edge} depth={depth}: MEASURE-ONLY — "
              f"corridor INT cols {list(cols)} x {len(rows)} rows, nothing reserved")
    else:
        # ── 3. bind every general-routing wire owned by a target tile to the blocker ──
        net = ctx.createNet(BLOCKER_NET)
        _PS = type(next(iter(ctx.cells))[1].belStrength)   # PlaceStrength ctor (codebase idiom)
        reserved_names = []
        already = excluded = 0
        for w in ctx.getWires():
            s = str(w)
            tile, _, wn = s.partition("/")
            if tile not in tiles:
                continue
            if any(t in wn for t in _EXCLUDE):
                excluded += 1
                continue
            try:
                ctx.bindWire(s, net, _PS(4))   # STRENGTH_LOCKED
                reserved_names.append(s)
            except Exception:
                already += 1                   # already bound (const net etc.) — leave it
        bound = len(reserved_names)
        sidecar["reserved_wires"] = reserved_names   # cleanup checks offender membership
        print(f"[reserve_corridor] partition={pid} edge={edge} depth={depth}: "
              f"INT cols {list(cols)} x {len(rows)} rows -> {bound} wires reserved "
              f"({already} already bound, {excluded} excluded as clock/const/ctrl) "
              f"on net {BLOCKER_NET}")
        if bound == 0:
            raise RuntimeError("[reserve_corridor] reservation requested but bound 0 wires — "
                               "tile-name derivation is wrong; refusing to run a placebo")

    # sidecar for reserve_cleanup (separate hook invocation)
    with open(f"{gen_dir}/corridor_tiles.json", "w") as f:
        json.dump(sidecar, f)
