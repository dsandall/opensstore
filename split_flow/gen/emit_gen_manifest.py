#!/usr/bin/env python3
"""emit_gen_manifest.py — Pre-route hook that reads back placed boundary FF
positions and writes the boundary manifest.

Run via nextpnr --pre-route emit_gen_manifest.py (legacy fork or himbaechel; bel_names.py).
Placement is complete (cells are placed); routing has not yet moved anything.

Reads `build/opensstore-gen/logical_boundary.json` for cell identities + roles,
reads each cell's placed BEL from the nextpnr context, derives site/int_tile,
and writes `build/opensstore-gen/boundary_manifest.json`.

The placer may choose positions within a boundary zone, so the actual BELs are
known only once placement is complete.
"""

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
from split_util import find_cell, write_json_if_changed as _write_json_if_changed  # noqa: E402
from bel_names import Bels  # noqa: E402

_GEN_BUILD_DIR = os.environ.get("BOUNDARY_GEN_BUILD_DIR", "build/opensstore-gen")
LOGICAL_MAP_PATH = f"{_GEN_BUILD_DIR}/logical_boundary.json"
MANIFEST_OUT_PATH = f"{_GEN_BUILD_DIR}/boundary_manifest.json"

tile_xy_re = re.compile(r"_X(\d+)Y(\d+)$")


def _int_tile_from_bel(bel_str, clb_by_grid):
    """Derive the INT tile name from a placed BEL string.

    Uses *clb_by_grid* — a dict mapping (grid_x, grid_y) → CLB tile name —
    built from CLB tile BELs in the nextpnr context.  The CLB tile name
    carries Vivado coordinates (e.g. CLBLM_L_X27Y12), and the INT tile is
    derived from it (same as pre_place_gen.py):
        CLBLM_L_X27Y12 → INT_L_X27Y12
        CLBLL_R_X28Y12 → INT_R_X28Y12
    """
    loc = ctx.getBelLocation(bel_str)
    grid_key = (loc.x, loc.y)
    clb_tile = clb_by_grid.get(grid_key)
    if clb_tile is None:
        raise ValueError(
            f"[emit_gen_manifest] no CLB tile for BEL {bel_str} at grid {grid_key}"
        )
    # CLB tile name format: CLB{LL|LM}_{L|R}_X<col>Y<row>
    # INT tile format:      INT_{L|R}_X<col>Y<row>
    parts = clb_tile.split("_")
    # parts = ["CLBLL", "L", "X27Y12"] or ["CLBLM", "R", "X27Y12"]
    return f"INT_{parts[1]}_{parts[2]}"


# ── Load logical map ────────────────────────────────────────────────────────
if not os.path.exists(LOGICAL_MAP_PATH):
    print("[emit_gen_manifest] no logical_boundary.json — skipping", file=sys.stderr)
    sys.exit(0)

with open(LOGICAL_MAP_PATH) as f:
    logical = json.load(f)

if logical.get("version") != 1:
    raise RuntimeError(
        f"[emit_gen_manifest] unsupported logical map version: {logical.get('version')}"
    )

entries = logical["entries"]
partition_id = logical.get("partition_id", logical["top_module"])

if not entries:
    print(f"[emit_gen_manifest] partition={partition_id}: no boundary entries — skipping")
    sys.exit(0)

# ── Build lookups from the nextpnr context ──────────────────────────────────
cell_by_name = {}
clb_by_grid = {}   # (grid_x, grid_y) -> CLB tile name (Vivado coords)
for name, cell in ctx.cells:
    cell_by_name[name] = cell
_BELS = Bels(ctx)
clb_by_grid = _BELS.clb_tiles()
_UNPLACED = ("UNPLACED", "", "None", "BelId()")


# ── Read back placed BELs and build the manifest ────────────────────────────
manifest_entries = []
missing = 0

for entry in entries:
    designator = entry["designator"]
    bit = entry["bit"]
    role = entry["role"]
    yosys_cell = entry["fdre_cell"]

    real_name, cell_obj = find_cell(cell_by_name, yosys_cell)
    if cell_obj is None:
        print(
            f"[emit_gen_manifest] WARNING: partition={partition_id} "
            f"designator={designator} bit={bit} role={role}: "
            f"cell '{yosys_cell}' not found in ctx.cells (skipped)",
            file=sys.stderr,
        )
        missing += 1
        continue

    placed_bel = str(cell_obj.bel)
    if placed_bel in _UNPLACED:
        print(
            f"[emit_gen_manifest] WARNING: partition={partition_id} "
            f"designator={designator} bit={bit}: cell '{real_name}' "
            f"is UNPLACED — boundary zone may be too tight",
            file=sys.stderr,
        )
        missing += 1
        continue

    site = _BELS.site(placed_bel)  # SLICE_XnYm
    int_tile = _int_tile_from_bel(placed_bel, clb_by_grid)
    placed_bel = _BELS.site_form(placed_bel)

    manifest_entries.append({
        "partition_id": entry.get("partition_id", partition_id),
        "iface": entry.get("iface", "default"),
        "signal": entry.get("signal", designator),
        "designator": designator,
        "bit": bit,
        "role": role,
        "fdre_cell": real_name,
        "bel": placed_bel,
        "site": site,
        "int_tile": int_tile,
    })

# ── Gen placed-logic grid footprint (for rest exclusion) ────────────────────
# Bounding box, in nextpnr grid coords, of every placed SLICE (CLB logic +
# boundary FFs) this gen occupies: ground-truth footprint from the completed
# placement (floorplan-derived grid math mixes Vivado-row counts into grid
# coordinates and under/over-covers it).
def _grow_bbox(bbox, x, y):
    if bbox is None:
        return {"x0": x, "x1": x, "y0": y, "y1": y}
    bbox["x0"] = min(bbox["x0"], x)
    bbox["x1"] = max(bbox["x1"], x)
    bbox["y0"] = min(bbox["y0"], y)
    bbox["y1"] = max(bbox["y1"], y)
    return bbox


# Two footprints over the gen's placed SLICEs:
#  - footprint    : nextpnr grid coords (informational / fallback).
#  - vivado_clb_fp: Vivado CLB tile coords. The grid<->Vivado map is nonlinear, so
#    a grid rectangle does not image to the same physical tiles a Vivado rectangle
#    does; consumers matching on CLB tile names need this one.
footprint = None
vivado_clb_fp = None
for _name, _cell in ctx.cells:
    _bel = str(_cell.bel)
    if _bel in _UNPLACED:
        continue
    if not _BELS.site(_bel).startswith("SLICE"):
        continue
    _loc = ctx.getBelLocation(_bel)
    footprint = _grow_bbox(footprint, _loc.x, _loc.y)
    _clbtile = clb_by_grid.get((_loc.x, _loc.y))
    if _clbtile:
        _m = tile_xy_re.search(_clbtile)
        if _m:
            vivado_clb_fp = _grow_bbox(vivado_clb_fp, int(_m.group(1)), int(_m.group(2)))

# ── Write the manifest ──────────────────────────────────────────────────────
manifest = {
    "version": logical["version"],
    "top_module": logical["top_module"],
    "partition_id": partition_id,
    "flow": "gen",
    "gen_grid_footprint": footprint,
    "gen_vivado_clb": vivado_clb_fp,
    "entries": manifest_entries,
}
changed = _write_json_if_changed(MANIFEST_OUT_PATH, manifest)

n_launch = sum(1 for e in manifest_entries if e["role"] == "launch")
n_capture = sum(1 for e in manifest_entries if e["role"] == "capture")
print(
    f"[emit_gen_manifest] partition={partition_id}: {len(manifest_entries)} boundary FFs "
    f"({n_launch} launch, {n_capture} capture) discovered, "
    f"{missing} missing/unplaced; "
    f"manifest ({'updated' if changed else 'unchanged'}) -> {MANIFEST_OUT_PATH}"
)
