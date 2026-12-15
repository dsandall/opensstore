# pre_place_gen.py — producer mode for the boundary manifest.
#
# Run via nextpnr-xilinx --pre-place.  Reads `build/opensstore-gen/logical_boundary.json`
# (written by the engine's boundary extract from the yosys JSON) and locks each
# annotated boundary FDRE to a fixed corner-tile BEL.  Writes
# `build/opensstore-gen/boundary_manifest.json` carrying:
#   - per-entry designator, bit, role (launch/capture), bel, int_tile, site
# That manifest is the as-built gen contract: emit_gen_manifest.py finalizes it,
# the obit ships it, and the pinned copy is the drift guard.
#
# Coordinate system: the part's own nextpnr grid, read from the chipdb (nothing here is
# device-specific). On the xc7a50t, for example:
#   nextpnr grid_x  10 .. 104  — CLB columns
#   nextpnr grid_y 105 .. 155  — bottom rows (grid_y=155 = Vivado Y0)
#
# Floorplan schema:
#   - legacy single-gen: `gen_master_region`
#   - multi-gen: `gen_regions[partition_id]`
#
# In both schemas, the selected region provides:
#   - nextpnr_grid: x0, x1, y1
#   - vivado_clb : x0, x1, y0, y1
#
# Boundary tiles take the topmost rows of the selected region; the gen logic
# region starts one row below the lowest boundary tile used.

import json
import os
import re
import sys

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
if _THIS_DIR not in sys.path:
    sys.path.insert(0, _THIS_DIR)
_SPLIT_DIR = os.path.dirname(_THIS_DIR)
if _SPLIT_DIR not in sys.path:
    sys.path.insert(0, _SPLIT_DIR)

from floorplan_regions import (carve_gen_region, load_floorplan_from_env,
                               resolve_partition_regions, tile_zone_to_grid)
import floorplan_schema as fps
from split_util import find_cell, write_json_if_changed as _write_json_if_changed  # noqa: E402
from bel_names import Bels, fabric_cell_type, int_tile as _int_tile  # noqa: E402


_GEN_BUILD_DIR = os.environ.get("BOUNDARY_GEN_BUILD_DIR", "build/opensstore-gen")
LOGICAL_MAP_PATH = f"{_GEN_BUILD_DIR}/logical_boundary.json"
MANIFEST_OUT_PATH = f"{_GEN_BUILD_DIR}/boundary_manifest.json"

tile_xy_re = re.compile(r"_X(\d+)Y(\d+)$")

IO_AND_GLOBAL = {
    "IBUF", "IBUF_IBUFDISABLE", "IBUF_INTERMDISABLE",
    "OBUF", "OBUFT",
    "BUFGCTRL", "BUFG_BUFG",
    "PSEUDO_GND", "PSEUDO_VCC",
    "PAD",
}


# ── Load logical map + floorplan region for this partition ───────────────────
with open(LOGICAL_MAP_PATH) as _f:
    _logical = json.load(_f)
if _logical.get("version") != 1:
    raise RuntimeError(
        f"[pre_place_gen] unsupported logical map version: {_logical.get('version')}"
    )
logical_entries = _logical["entries"]
partition_id = _logical.get("partition_id", _logical["top_module"])

_floorplan, _FLOORPLAN_SOURCE = load_floorplan_from_env("pre_place_gen")
_PLAN_EXPECTED_PORTS = None
try:
    _plan_name = os.environ.get("FRONTEND_PLAN_JSON", "split_flow.json")
    with open(_plan_name) as _pf:
        _plan = json.load(_pf)
    _PLAN_EXPECTED_PORTS = {
        p["partition_id"]: p.get("expected_ports", [])
        for p in _plan.get("partitions", []) if p.get("partition_id")
    }.get(partition_id)
except Exception:
    _PLAN_EXPECTED_PORTS = None
_region_map, _FLOORPLAN_MODE = resolve_partition_regions(
    _floorplan,
    _FLOORPLAN_SOURCE,
    [partition_id],
    "pre_place_gen",
    fields=("nextpnr_grid",),
)
_GEN_REGION = _region_map[partition_id]["nextpnr_grid"]

# Persist the floorplan this build ACTUALLY used (the variant from SPLIT_FLOORPLAN_JSON),
# so renderers draw the real region instead of the default examples/<ex>/floorplan.json.
_write_json_if_changed(f"{_GEN_BUILD_DIR}/floorplan.used.json", _floorplan)

GEN_X0, GEN_X1, GEN_Y1 = _GEN_REGION["x0"], _GEN_REGION["x1"], _GEN_REGION["y1"]

# ── Resolve boundary zones: per-interface or the single zone ─
# Normalize the authored floorplan once, then adapt its canonical zone records to
# placement semantics. Single/manual zones with authored vivado_clb stay in the "tile"
# frame (v1 floorplans); interface zones stay in nextpnr placement-grid coords.
_norm_floorplan = fps.normalize_floorplan(
    _floorplan, {partition_id: _PLAN_EXPECTED_PORTS or []})
_norm_pid = partition_id if partition_id in _norm_floorplan["regions"] else "<legacy>"
_norm_boundary = _norm_floorplan["regions"][_norm_pid]["boundary"]
_NORM_REGION = _norm_floorplan["regions"][_norm_pid]["region"]
_GEN_RECTS = _NORM_REGION.get("rects", [_NORM_REGION["grid"]])
_COMPOUND_REGION = len(_GEN_RECTS) > 1
_IFACE_MODE = _norm_boundary.get("mode") == "interfaces"
if _COMPOUND_REGION and not _IFACE_MODE:
    raise RuntimeError("[pre_place_gen] compound gen regions require boundary_zone.interfaces; "
                       "single-zone carving cannot preserve a compound shape")
_zone_strategy = _norm_boundary.get("strategy", _norm_boundary.get("mode"))
_consumer_edge = None
_ENTRY_ZONES = []

if _IFACE_MODE:
    for _name, _z in _norm_boundary.get("interfaces", {}).items():
        _ENTRY_ZONES.append({"frame": _z["frame"], "edge": _z.get("edge"),
                             "signals": set(_z.get("signals", [])),
                             "bands": [dict(r) for r in (_z["rects"] if "rects" in _z else [_z["rect"]])]})
    if _norm_boundary.get("default"):
        _z = _norm_boundary["default"]
        _ENTRY_ZONES.append({"frame": _z["frame"], "edge": _z.get("edge"),
                             "signals": None,
                             "bands": [dict(r) for r in (_z["rects"] if "rects" in _z else [_z["rect"]])]})
else:
    _z = _norm_boundary["default"]
    _consumer_edge = _z.get("edge") if _z.get("edge") in ("left", "right") else None
    _ENTRY_ZONES = [{"frame": _z["frame"], "edge": _consumer_edge, "signals": None,
                     "bands": [dict(r) for r in (_z["rects"] if "rects" in _z else [_z["rect"]])] }]


def _zone_for(signal, designator, iface="default"):
    for z in _ENTRY_ZONES:
        if (z["signals"] is None or iface in z["signals"] or
                signal in z["signals"] or designator in z["signals"]):
            return z
    raise RuntimeError(
        f"[pre_place_gen] partition={partition_id}: boundary signal '{signal}' "
        f"(iface={iface}) matches no interface and there is no 'default' zone in the floorplan")


# ── Discover corner tiles + AFF BELs ─────────────────────────────────────────
# corner_tiles: (ty, tx, clb_tile, grid_x, grid_y) -- tile-name X/Y (tile-frame filter) AND
# the BEL's true placement-grid location (getBelLocation), so a zone can filter in either
# frame. Scanned device-wide; per-zone bands restrict it (below). bel_names reads the tile
# name from the chipdb (legacy engine) or prjxray's tilegrid (himbaechel): same tiles, same grid.
_BELS = Bels(ctx)
corner_tiles = []
for (_gx, _gy), _tile in _BELS.clb_tiles().items():
    m = tile_xy_re.search(_tile)
    if m:
        corner_tiles.append((int(m.group(2)), int(m.group(1)), _tile, _gx, _gy))
corner_tiles.sort(key=lambda t: (t[3], t[4]))
# ALL FFX BELs (AFF, BFF, CFF, DFF) per location, for multi-cell binding; site-X order.
aff_by_loc = _BELS.ff_bels_by_loc()

# Cheap geometry preflight against the actual loaded chipdb. Compound rectangles are already
# canonicalized and overlap-rejected by floorplan_schema; here we reject off-device or wholly
# non-placeable regions before HeAP gets a chance to spend thousands of attempts on them.
_all_bel_locs = [ctx.getBelLocation(b) for b in ctx.getBels()]
_dev_x0 = min(l.x for l in _all_bel_locs)
_dev_x1 = max(l.x for l in _all_bel_locs)
_dev_y0 = min(l.y for l in _all_bel_locs)
_dev_y1 = max(l.y for l in _all_bel_locs)
for _r in _GEN_RECTS:
    if not (_dev_x0 <= _r["x0"] <= _r["x1"] <= _dev_x1 and
            _dev_y0 <= _r["y0"] <= _r["y1"] <= _dev_y1):
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id}: region {_r} outside chipdb BEL "
            f"bounds x={_dev_x0}..{_dev_x1}, y={_dev_y0}..{_dev_y1}")
_slice_sites = {
    _BELS.site(b) for b in ctx.getBels()
    if _BELS.site(b).startswith("SLICE_") and
    any(r["x0"] <= ctx.getBelLocation(b).x <= r["x1"] and
        r["y0"] <= ctx.getBelLocation(b).y <= r["y1"] for r in _GEN_RECTS)
}
if not _slice_sites:
    raise RuntimeError(
        f"[pre_place_gen] partition={partition_id}: region {_GEN_RECTS} contains no SLICE sites")
print(f"[pre_place_gen] preflight partition={partition_id}: geometry ok, "
      f"{len(_slice_sites)} SLICE sites in {_GEN_RECTS}")


# ── ONE membership frame — the placement grid ────────
# "tile"-frame zones are converted here, with ctx in hand, to their exact
# placement-grid rectangle. The conversion REFUSES to place if the grid bbox
# would select a different tile set than the authored tile filter — silently
# moving boundary FFs is the failure mode this gate exists to prevent. Pool
# ORDER still sorts on tile-name coords (carried in the tuples) so the selection
# sequence stays bit-identical.
for _z in _ENTRY_ZONES:
    if _z["frame"] != "tile":
        continue
    if len(_z["bands"]) != 1:
        raise RuntimeError("[pre_place_gen] compound tile-frame boundary zones are unsupported; "
                           "author compound zones in nextpnr grid coordinates")
    _tile_band = _z["bands"][0]
    _gr, _extra, _missing = tile_zone_to_grid(
        [(t[0], t[1], t[3], t[4]) for t in corner_tiles], _tile_band)
    if _extra or _missing:
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id}: tile-frame zone {_tile_band} is not "
            f"exactly grid-rect-representable (extra={_extra[:4]}, missing={_missing[:4]}); "
            f"refusing to convert — author an explicit per-interface/grid zone instead")
    if _gr is None:
        continue  # empty either way; the pool-size check below reports it
    print(f"[pre_place_gen] partition={partition_id}: tile zone {_tile_band} -> grid {_gr} "
          f"(exact)")
    _z["bands"], _z["frame"] = [_gr], "grid"


# Per-zone tile pool: membership by the BEL's placement-grid location for every zone;
# sorting keeps the topmost-row + consumer-edge column bias on tile-name coords
# (selection order is bit-stable).
def _in_band(zone, t):
    cx, cy = t[3], t[4]
    return any(b["x0"] <= cx <= b["x1"] and b["y0"] <= cy <= b["y1"]
               for b in zone["bands"])


def _spread_order(pool):
    # knob gen_ff_spread: consume corner tiles EVENLY across the
    # zone instead of packing one end — a deterministic bit-reversal permutation
    # of the sorted pool, so ANY allocation prefix lands near-uniformly spread.
    n = len(pool)
    if n <= 2:
        return pool
    bits = max(1, (n - 1).bit_length())
    order = sorted(range(n), key=lambda i: int(format(i, f"0{bits}b")[::-1], 2))
    return [pool[i] for i in order]


_FF_SPREAD = os.environ.get("SPLIT_GEN_FF_SPREAD", "0") not in ("", "0")


def _pool_for(zone):
    pool = [t for t in corner_tiles if _in_band(zone, t)]
    if zone["edge"] == "left":
        pool.sort(key=lambda t: (-t[0], t[1]))   # topmost row, then lowest tx
    else:
        pool.sort(reverse=True)                  # highest ty (topmost), then highest tx
    return _spread_order(pool) if _FF_SPREAD else pool


_zone_pools = {id(z): _pool_for(z) for z in _ENTRY_ZONES}
_unique_boundary_tiles = {
    (t[0], t[1]) for pool in _zone_pools.values() for t in pool
}
# Simulate the exact greedy allocator before binding anything. This catches both gross pool
# shortage and an individual interface exhausting its zone (even when another zone has spare
# tiles), and makes the failure available to collectors rather than only to a text log.
_preflight_used_tiles = set()
_boundary_allocatable = 0
_boundary_failed_entry = None
for _entry in logical_entries:
    _designator = _entry["designator"]
    _zone = _zone_for(_entry.get("signal", _designator), _designator,
                      _entry.get("iface", "default"))
    _pick = next((t for t in _zone_pools[id(_zone)]
                  if (t[0], t[1]) not in _preflight_used_tiles), None)
    if _pick is None:
        _boundary_failed_entry = _entry
        break
    _preflight_used_tiles.add((_pick[0], _pick[1]))
    _boundary_allocatable += 1
_boundary_capacity = (_boundary_allocatable if _boundary_failed_entry is not None
                      else len(_unique_boundary_tiles))
_boundary_preflight = {
    "need": len(logical_entries),
    "available_corner_tiles": len(_unique_boundary_tiles),
    "allocatable_corner_tiles": _boundary_allocatable,
    # On a per-zone allocation failure, the allocatable prefix is the meaningful capacity;
    # using the union of unrelated zones would hide the shortfall below 100%.
    "utilization": (round(len(logical_entries) / _boundary_capacity, 4)
                    if _boundary_capacity else None),
}
if _boundary_failed_entry is not None:
    _write_json_if_changed(f"{_GEN_BUILD_DIR}/preflight.json", {
        "version": 1, "partition_id": partition_id, "status": "failed",
        "effective_slice_sites": None,
        "boundary": _boundary_preflight,
        "logic": {},
    })
    raise RuntimeError(
        f"[pre_place_gen] partition={partition_id}: need {len(logical_entries)} corner tiles "
        f"for boundary FFs, allocator can place {_boundary_allocatable} across zones "
        f"(failed signal '{_boundary_failed_entry.get('signal', _boundary_failed_entry['designator'])}')"
    )
_used_tiles = set()

# ── Resolve each logical entry to a real ctx cell ────────────────────────────
ctx_cell_by_name = {name: cell for name, cell in ctx.cells}


# Lock each entry to a corner-tile FFX BEL. Order matches logical_entries
# (already sorted by (designator, bit) by the engine's boundary extract).
manifest_entries = []
boundary_grid_ys = set()
boundary_cell_names = set()
for i, entry in enumerate(logical_entries):
    designator = entry["designator"]
    bit = entry["bit"]
    role = entry["role"]
    yosys_cell = entry["fdre_cell"]

    real_name, cell_obj = find_cell(ctx_cell_by_name, yosys_cell)
    if cell_obj is None:
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id} designator={designator} bit={bit} role={role}: "
            f"yosys-emitted cell '{yosys_cell}' not found in nextpnr ctx.cells. "
            f"Has the JSON or boundary map gone stale?"
        )
    if real_name in boundary_cell_names:
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id} designator={designator} bit={bit} role={role}: "
            f"boundary cell '{real_name}' was already assigned to an earlier boundary entry; "
            f"capture/launch boundaries must resolve to distinct FFs"
        )

    # Pick the next free corner tile in THIS entry's interface zone. Single zone:
    # every entry maps to the one pool in sorted order == corner_tiles[i].
    zone = _zone_for(entry.get("signal", designator), designator, entry.get("iface", "default"))
    pick = next((t for t in _zone_pools[id(zone)] if (t[0], t[1]) not in _used_tiles), None)
    if pick is None:
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id}: boundary zone for signal "
            f"'{entry.get('signal', designator)}' ran out of free corner tiles")
    _used_tiles.add((pick[0], pick[1]))
    ty, tx, clb_tile = pick[0], pick[1], pick[2]
    loc_x, loc_y = pick[3], pick[4]
    boundary_grid_ys.add(loc_y)
    aff_bels = aff_by_loc.get((loc_x, loc_y), [])
    if not aff_bels:
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id}: no FFX BEL at grid ({loc_x},{loc_y}) "
            f"for boundary tile {clb_tile}"
        )
    bel_to_bind = aff_bels[-1]   # highest SLICE X = SLICEL
    # The BIND does not need the boundary FFs pinned (it dumps + locks the *actual*
    # placement), and pinning them makes HeAP legalise the rest (incl. many BRAM) around
    # the locked cells, which stalls at ~16 BRAM. SPLIT_GEN_SKIP_ANCHOR_LOCK lets a gen
    # build place the boundary FFs freely; the dump still captures wherever they land.
    if not os.environ.get("SPLIT_GEN_SKIP_ANCHOR_LOCK"):
        ctx.bindBel(bel_to_bind, cell_obj, type(cell_obj.belStrength)(4))   # STRENGTH_LOCKED

    site = _BELS.site(bel_to_bind)            # SLICE_XnYm
    int_tile = _int_tile(clb_tile)            # CLBLM_L_XnYm -> INT_L_XnYm
    manifest_entries.append({
        "partition_id": entry.get("partition_id", partition_id),
        "iface": entry.get("iface", "default"),
        "signal": entry.get("signal", designator),
        "designator": designator,
        "bit": bit,
        "role": role,
        "fdre_cell": real_name,
        "bel": _BELS.site_form(bel_to_bind),
        "site": site,
        "int_tile": int_tile,
    })
    boundary_cell_names.add(real_name)

# ── Emit the manifest ────────────────────────────────────────────────────────
manifest = {
    "version": _logical["version"],
    "top_module": _logical["top_module"],
    "partition_id": partition_id,
    "flow": "gen",
    "entries": manifest_entries,
}
manifest_changed = _write_json_if_changed(MANIFEST_OUT_PATH, manifest)

n_launch = sum(1 for e in manifest_entries if e["role"] == "launch")
n_capture = sum(1 for e in manifest_entries if e["role"] == "capture")
print(
    f"[pre_place_gen] partition={partition_id} boundary FFs: {len(manifest_entries)} cells "
    f"({n_launch} launch, {n_capture} capture) -> {len(boundary_grid_ys)} tile rows; "
    f"manifest ({'updated' if manifest_changed else 'unchanged'}) -> {MANIFEST_OUT_PATH}"
)

# ── Gen region constraint ────────────────────────────────────────────────────
# SPLIT_GEN_NO_REGION: don't region-constrain the gen -- it place+routes freely over
# the whole device, like a monolithic build, and the bind locks wherever it landed.
# The region exists for MULTI-gen non-overlap; a single CPU gen + a tiny rest doesn't
# need it, and the region-constrained BRAM legaliser stalls at ~16 BRAM (free placement
# does 64 BRAM monolithically). Use for single big gens.
_region_y0 = _norm_floorplan["regions"][_norm_pid]["region"]["grid"]["y0"]
if _IFACE_MODE:
    # Multi-edge boundary: don't carve a single top row-band out of the region (boundary
    # FFs may sit on left/right/bottom edges too). Use the full gen rectangle -- the
    # boundary FFs are locked inside it and the logic legalises around them. y0 comes
    # from the normalized region (derived from vivado_clb when the authored grid omits it).
    GEN_Y0 = _region_y0
else:
    # Single boundary strip: carve its tile rows out of the gen logic region so the
    # region-constrained legaliser doesn't fight the locked anchors. carve_gen_region picks
    # the carve direction (top / bottom / none) by which leaves more logic rows; a top
    # strip keeps the byte-stable `max(rows)+1` y0. See floorplan_regions.
    GEN_Y0, GEN_Y1 = carve_gen_region(_region_y0, GEN_Y1, boundary_grid_ys)


def _in_gen_region(x, y):
    return any(r["x0"] <= x <= r["x1"] and r["y0"] <= y <= r["y1"]
               for r in _GEN_RECTS)


def _in_effective_gen_region(x, y):
    # Single rectangles are carved around the boundary strip; compound/interface regions use
    # their explicit union unchanged. Use this predicate consistently for region BELs and hard
    # resource capacity/preplacement.
    if _COMPOUND_REGION:
        return _in_gen_region(x, y)
    return GEN_X0 <= x <= GEN_X1 and GEN_Y0 <= y <= GEN_Y1


# Compatible-BEL accounting after boundary carving.  Rectangular area and even raw SLICE
# site count hide columns/rows that cannot host a packed primitive.  This exact-type view is
# intentionally conservative: it hard-fails only impossible demand; high but legal occupancy
# is reported for floorplan sweeps rather than rejected by an uncalibrated threshold.
_logic_demand = {}
for _cell_name, _cell in ctx.cells:
    _ct = str(_cell.type)
    if _ct.startswith("SLICE_") or _ct == "CARRY4":
        _logic_demand[_ct] = _logic_demand.get(_ct, 0) + 1
_logic_capacity = {}
_effective_slice_sites = set()
for _bel in ctx.getBels():
    _loc = ctx.getBelLocation(_bel)
    if not _in_effective_gen_region(_loc.x, _loc.y):
        continue
    _bt = str(ctx.getBelType(_bel))
    if _bt.startswith("SLICE_") or _bt == "CARRY4":
        _logic_capacity[_bt] = _logic_capacity.get(_bt, 0) + 1
        if _BELS.site(_bel).startswith("SLICE_"):
            _effective_slice_sites.add(_BELS.site(_bel))
_logic_preflight = {}


def _record_preflight(status, hard=None):
    data = {
        "version": 1, "partition_id": partition_id, "status": status,
        "effective_slice_sites": len(_effective_slice_sites),
        "boundary": _boundary_preflight,
        "logic": _logic_preflight,
    }
    if hard is not None:
        data["hard"] = hard
    _write_json_if_changed(f"{_GEN_BUILD_DIR}/preflight.json", data)


for _bt, _need in sorted(_logic_demand.items()):
    _have = _logic_capacity.get(_bt, 0)
    _ratio = round(_need / _have, 4) if _have else None
    _logic_preflight[_bt] = {"need": _need, "compatible_bels": _have,
                             "utilization": _ratio}
    if _need > _have:
        _record_preflight("failed")
        raise RuntimeError(
            f"[pre_place_gen] partition={partition_id}: logic-resource preflight failed: "
            f"{_bt} need {_need}, effective region has {_have} compatible BELs")
    print(f"[pre_place_gen] preflight partition={partition_id}: {_bt} "
          f"{_need}/{_have} compatible BELs ({100 * _ratio:.1f}% used)")
_record_preflight("ok")


constrained = preplaced_hard = 0
if not os.environ.get("SPLIT_GEN_NO_REGION"):
    if _COMPOUND_REGION:
        # Region membership is an explicit BEL set for compound shapes. The dummy
        # rectangle creates the region object; addBelToRegion is the same API used
        # by bind/confine_frozen.py for its complement region.
        ctx.createRectangularRegion("gen_region", 1, 1, 0, 0)
        region_bels = 0
        for bel in ctx.getBels():
            loc = ctx.getBelLocation(bel)
            if _in_effective_gen_region(loc.x, loc.y):
                ctx.addBelToRegion("gen_region", bel)
                region_bels += 1
        print(f"[pre_place_gen] compound gen_region: {region_bels} BELs across {_GEN_RECTS}")
    else:
        ctx.createRectangularRegion("gen_region", GEN_X0, GEN_Y0, GEN_X1, GEN_Y1)

    # Pre-place BRAM onto distinct in-region sites. HeAP's legaliser cannot place
    # region-constrained BRAM even when in-region sites are free (stalls at ~16 BRAM),
    # so pin each to a site inside the region; the SLICE logic then legalises around
    # them. Order by (y,x) so the footprint is deterministic and compact. DSP48
    # cascades (ACOUT->ACIN / PCOUT->PCIN) are placement clusters that HeAP places
    # correctly (adjacent in a column); pinning them blindly
    # by (y,x) breaks the cascade route. BRAM has no such cluster and is the cell HeAP's
    # region legaliser actually fails on, so only BRAM needs pinning. Packed cells carry
    # the BEL type as their cell type (e.g. "RAMB36E1_RAMB36E1").
    HARD_BELS = ("RAMB36E1_RAMB36E1", "RAMB18E1_RAMB18E1",
                 "RAMBFIFO36E1_RAMBFIFO36E1")
    inreg = {bt: [] for bt in HARD_BELS}
    for b in ctx.getBels():
        bt = str(ctx.getBelType(b))
        if bt in inreg:
            loc = ctx.getBelLocation(b)
            if _in_effective_gen_region(loc.x, loc.y):
                inreg[bt].append((loc.y, loc.x, b))
    for bt in inreg:
        inreg[bt].sort()
    # Exact, deliberately bounded resource preflight. Packed hard-cell types match BEL types
    # on xc7; fail immediately when the authored region cannot hold them. DSP cascades remain
    # HeAP-placed (not pinned), but their gross site capacity is still cheap to validate.
    hard_demand = {}
    for _cell_name, _cell in ctx.cells:
        _bt = str(_cell.type)
        if _bt.startswith("RAMB") or _bt.startswith("DSP48"):
            hard_demand[_bt] = hard_demand.get(_bt, 0) + 1
    hard_capacity = {}
    for _bel in ctx.getBels():
        _loc = ctx.getBelLocation(_bel)
        if _in_effective_gen_region(_loc.x, _loc.y):
            _bt = str(ctx.getBelType(_bel))
            if _bt.startswith("RAMB") or _bt.startswith("DSP48"):
                hard_capacity[_bt] = hard_capacity.get(_bt, 0) + 1
    hard_preflight = {}
    for _bt, _need in sorted(hard_demand.items()):
        _have = hard_capacity.get(_bt, 0)
        _ratio = round(_need / _have, 4) if _have else None
        hard_preflight[_bt] = {"need": _need, "compatible_bels": _have,
                               "utilization": _ratio}
        if _need > _have:
            _record_preflight("failed", hard_preflight)
            raise RuntimeError(
                f"[pre_place_gen] partition={partition_id}: hard-resource preflight failed: "
                f"{_bt} need {_need}, region has {_have} compatible BELs")
        print(f"[pre_place_gen] preflight partition={partition_id}: {_bt} "
              f"{_need}/{_have} BELs ({100 * _ratio:.1f}% used)")
    _record_preflight("ok", hard_preflight)
    used = {bt: 0 for bt in inreg}
    preplaced_names = set()
    _PS = None
    for cell_name, cell in ctx.cells:
        bt = str(cell.type)
        if bt in inreg and used[bt] < len(inreg[bt]):
            if _PS is None:
                _PS = type(cell.belStrength)
            ctx.bindBel(inreg[bt][used[bt]][2], cell, _PS(4))   # STRENGTH_LOCKED
            used[bt] += 1
            preplaced_names.add(cell_name)
            preplaced_hard += 1

    # Region-constrain the remaining logic (+ boundary FFs, when the anchors are not
    # pinned to corner tiles -- otherwise they're already locked there).
    _anchors_pinned = not os.environ.get("SPLIT_GEN_SKIP_ANCHOR_LOCK")
    for cell_name, cell in ctx.cells:
        if cell.type in IO_AND_GLOBAL or cell_name in preplaced_names:
            continue
        if _BELS.hb and not fabric_cell_type(str(cell.type)):
            continue   # himbaechel's IO cells are IOB33_* site parts, not the legacy names above
        if cell_name in boundary_cell_names and _anchors_pinned:
            continue
        ctx.constrainCellToRegion(cell_name, "gen_region")
        constrained += 1
    if preplaced_hard:
        print("[pre_place_gen] pre-placed %d RAMB/DSP into the region "
              "(in-region sites: %s)"
              % (preplaced_hard, {k.split("_")[0]: len(v) for k, v in inreg.items() if v}))

print(
    f"[pre_place_gen] partition={partition_id} constrained {constrained} cells to gen_region "
    f"grid_x {GEN_X0}..{GEN_X1}, grid_y {GEN_Y0}..{GEN_Y1} "
    f"(boundary tile rows excluded: grid_y {sorted(boundary_grid_ys)}), "
    f"floorplan={_FLOORPLAN_SOURCE} mode={_FLOORPLAN_MODE}"
)
