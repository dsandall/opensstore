# pre_place_mono.py — nextpnr-xilinx --pre-place hook for the mono-fp flow.
#
# The whole design arrives as ONE flat netlist (mono_fp_synth.py stamped gen membership
# into cell-name prefixes via submod + late flatten). This hook applies the authored
# floorplan to that single P&R:
#
#   SPLIT_MONOFP_SCOPE=union   — all gen cells constrained to the union of every gen
#                                region (gens may intermix inside it).
#   SPLIT_MONOFP_SCOPE=per-gen — each gen's cells constrained to its own region.
#   SPLIT_BIND_CONFINE_REST    — the contract confine_rest knob (RestConfinement);
#                                this is the mono-fp implementation. "interspersed" = glue
#                                unconstrained; "outside" = glue confined to the
#                                complement of the AUTHORED region union (the bind's
#                                confine_frozen.py complements placed bboxes — here
#                                nothing is placed yet, so authored geometry is the
#                                region). Unset defaults to "interspersed", matching bind.
#
# Uses the full authored rect union per gen — no boundary carving, no anchor FFs:
# mono-fp has no seam contract. BRAM is pre-pinned into its constraining region
# (HeAP's region legaliser cannot place region-constrained BRAM);
# DSP stays HeAP-placed (cascade clusters, same policy as pre_place_gen).
import json
import os
import sys

_MONO_DIR = os.path.dirname(os.path.abspath(__file__))
_SPLIT_DIR = os.path.dirname(_MONO_DIR)
for _p in (_MONO_DIR, os.path.join(_SPLIT_DIR, "gen"), _SPLIT_DIR):
    if _p not in sys.path:
        sys.path.insert(0, _p)
import floorplan_schema as fps  # noqa: E402
from bel_names import Bels, fabric_cell_type  # noqa: E402
from monofp_common import (classify_cell, group_prefixes, load_plan,  # noqa: E402
                           region_rects, resolve_floorplan_path)

SCOPE = os.environ.get("SPLIT_MONOFP_SCOPE", "")
CONFINE_REST = os.environ.get("SPLIT_BIND_CONFINE_REST") or "interspersed"
if SCOPE not in ("union", "per-gen"):
    raise RuntimeError(f"[pre_place_mono] SPLIT_MONOFP_SCOPE={SCOPE!r} (want union | per-gen)")
if CONFINE_REST not in ("interspersed", "outside"):
    raise RuntimeError(
        f"[pre_place_mono] SPLIT_BIND_CONFINE_REST={CONFINE_REST!r} "
        f"(want outside | interspersed)")
_BUILD_DIR = os.environ.get("SPLIT_MONOFP_BUILD_DIR", "build/opensstore-mono-fp")

_plan_path = os.environ.get("FRONTEND_PLAN_JSON")
if not _plan_path:
    raise RuntimeError("[pre_place_mono] FRONTEND_PLAN_JSON is required")
_plan = load_plan(_plan_path)
_pids = [p["partition_id"] for p in _plan["partitions"]]

_fp_path = resolve_floorplan_path(_plan_path, _plan)
with open(_fp_path) as _f:
    _floorplan = json.load(_f)
_norm = fps.normalize_floorplan(
    _floorplan, {p["partition_id"]: p.get("expected_ports", []) for p in _plan["partitions"]})
_pid_rects = region_rects(_norm, _pids, _fp_path)

# scope -> constrained groups: {group: rect list}. Prefix map mirrors mono_fp_synth.
_prefixes = group_prefixes(_plan, SCOPE)
if SCOPE == "union":
    _group_rects = {"union": [r for pid in _pids for r in _pid_rects[pid]]}
else:
    _group_rects = dict(_pid_rects)
_all_rects = [r for rects in _pid_rects.values() for r in rects]


def _in_rects(x, y, rects):
    return any(r["x0"] <= x <= r["x1"] and r["y0"] <= y <= r["y1"] for r in rects)


# ── classify every cell by name prefix (denominators first) ─────────
_members = {g: [] for g in _group_rects}
_glue_cells = []
for _name, _cell in ctx.cells:
    g = classify_cell(_name, _prefixes)
    if g is not None:
        _members[g].append(_name)
    else:
        _glue_cells.append(_name)
_total_cells = sum(len(v) for v in _members.values()) + len(_glue_cells)
for _g in _group_rects:
    if not _members[_g]:
        raise RuntimeError(
            f"[pre_place_mono] group {_g!r} matched 0 of {_total_cells} cells — the "
            f"synthesis script and this hook disagree on prefixes (did the netlist come "
            f"from mono_fp_synth.py with the same scope?)")

# The pre-pack types this fabric locks/constrains (same families as the split flow).
_HARD_BRAM = ("RAMB36E1_RAMB36E1", "RAMB18E1_RAMB18E1", "RAMBFIFO36E1_RAMBFIFO36E1")
# Skip-list for constraining: IO / clocking / power cells place on their own columns.
_IO_GLOBAL_SUBSTR = ("IOB", "BUFG", "PSEUDO", "PAD", "IBUF", "OBUF", "MMCM", "PLL",
                     "BUFH", "BUFR")


_BELS = Bels(ctx)


def _is_io_global(cell_type):
    t = str(cell_type)
    if _BELS.hb and not fabric_cell_type(t):
        return True    # himbaechel's IO cells are IOB33_* site parts and the like
    return any(s in t for s in _IO_GLOBAL_SUBSTR)


_cell_by_name = {name: cell for name, cell in ctx.cells}
_report_groups = {}
_STRENGTH_LOCKED = None


def _constrain_group(region_name, rects, cell_names, complement=False):
    """Create a BEL-set region (rect union, or its complement over SLICE/RAMB/DSP),
    preflight demand vs capacity, pre-pin BRAM, constrain the rest. Returns report."""
    global _STRENGTH_LOCKED
    ctx.createRectangularRegion(region_name, 1, 1, 0, 0)
    region_bels = 0
    bram_sites = {bt: [] for bt in _HARD_BRAM}
    capacity = {}
    for bel in ctx.getBels():
        loc = ctx.getBelLocation(bel)
        inside = _in_rects(loc.x, loc.y, rects)
        if complement:
            fabric = _BELS.is_fabric(str(bel))
            if not fabric or inside:
                continue
        elif not inside:
            continue
        ctx.addBelToRegion(region_name, bel)
        region_bels += 1
        bt = str(ctx.getBelType(bel))
        if bt.startswith(("SLICE_", "RAMB", "DSP48")) or bt == "CARRY4":
            capacity[bt] = capacity.get(bt, 0) + 1
        if bt in bram_sites:
            bram_sites[bt].append((loc.y, loc.x, bel))
    for bt in bram_sites:
        bram_sites[bt].sort()

    demand = {}
    for name in cell_names:
        bt = str(_cell_by_name[name].type)
        if bt.startswith(("SLICE_", "RAMB", "DSP48")) or bt == "CARRY4":
            demand[bt] = demand.get(bt, 0) + 1
    preflight = {}
    for bt, need in sorted(demand.items()):
        have = capacity.get(bt, 0)
        preflight[bt] = {"need": need, "compatible_bels": have}
        if need > have:
            _write_report("failed", region_name, preflight)
            raise RuntimeError(
                f"[pre_place_mono] {region_name}: resource preflight failed: {bt} need "
                f"{need}, region has {have} compatible BELs")
        print(f"[pre_place_mono] preflight {region_name}: {bt} {need}/{have} "
              f"compatible BELs ({100 * need / have:.1f}% used)")

    preplaced = set()
    used = {bt: 0 for bt in bram_sites}
    for name in sorted(cell_names):
        cell = _cell_by_name[name]
        bt = str(cell.type)
        if bt in bram_sites and used[bt] < len(bram_sites[bt]):
            if _STRENGTH_LOCKED is None:
                _STRENGTH_LOCKED = type(cell.belStrength)(4)
            ctx.bindBel(bram_sites[bt][used[bt]][2], cell, _STRENGTH_LOCKED)
            used[bt] += 1
            preplaced.add(name)
    constrained = 0
    for name in cell_names:
        if name in preplaced:
            continue
        cell = _cell_by_name[name]
        if _is_io_global(cell.type):
            continue
        ctx.constrainCellToRegion(name, region_name)
        constrained += 1
    return {"cells": len(cell_names), "constrained": constrained,
            "preplaced_bram": len(preplaced), "region_bels": region_bels,
            "rects": rects if not complement else "complement",
            "preflight": preflight}


def _write_report(status, failed_region=None, failed_preflight=None):
    data = {
        "version": 1, "flow": "mono-fp", "status": status,
        "scope": SCOPE, "confine_rest": CONFINE_REST, "floorplan": _fp_path,
        "total_cells": _total_cells, "glue_cells": len(_glue_cells),
        "groups": _report_groups,
    }
    if failed_region is not None:
        data["failed"] = {"region": failed_region, "preflight": failed_preflight}
    try:
        os.makedirs(_BUILD_DIR, exist_ok=True)
        with open(os.path.join(_BUILD_DIR, "monofp_preplace.json"), "w") as f:
            json.dump(data, f, indent=1, sort_keys=True)
    except OSError:
        pass


for _g in sorted(_group_rects):
    _report_groups[_g] = _constrain_group(f"monofp_{_g}", _group_rects[_g], _members[_g])

if CONFINE_REST == "outside":
    _report_groups["rest"] = _constrain_group(
        "monofp_rest", _all_rects, _glue_cells, complement=True)

_write_report("ok")
print(f"[pre_place_mono] scope={SCOPE} confine_rest={CONFINE_REST} floorplan={_fp_path}: "
      f"{_total_cells} cells = "
      + " + ".join(f"{_g}:{len(_members[_g])}" for _g in sorted(_members))
      + f" + glue:{len(_glue_cells)}"
      + ("" if CONFINE_REST == "outside" else " (glue unconstrained)"))
