#!/usr/bin/env python3
"""Normalize authored split-flow floorplans for validation and cache identity.

This module is deliberately pure Python/JSON (no nextpnr ctx).  It accepts the
current v1 floorplan dialect and emits a canonical, compiler-facing shape.  Gen
content-addressing keys on the meaning of a floorplan slot, not raw JSON spelling or
comments.

pre_place_gen.py uses the tile / Vivado-CLB boundary rectangle for non-interface
zones, so the normalized cache slot spec records that *actual placement frame* for
single-zone floorplans.  Switching placement to canonical grid zones would bump
this schema.
"""
from __future__ import annotations

import argparse
import json
import sys
from copy import deepcopy
from pathlib import Path
from typing import Any, Iterable, Mapping

EDGES = ("top", "bottom", "left", "right")
HORIZONTAL_EDGES = ("left", "right")
CACHE_SLOT_SCHEMA = 1  # pre_place_gen v1 semantics: legacy single zones may be tile-frame


class FloorplanSchemaError(RuntimeError):
    """Raised when an authored floorplan cannot be normalized safely."""


def load_json(path: str | Path) -> dict[str, Any]:
    with open(path) as f:
        return json.load(f)


def strip_cosmetic(obj: Any) -> Any:
    """Drop comments/study keys beginning with '_' recursively."""
    if isinstance(obj, dict):
        return {k: strip_cosmetic(v) for k, v in obj.items() if not str(k).startswith("_")}
    if isinstance(obj, list):
        return [strip_cosmetic(v) for v in obj]
    return obj


def _int_rect(src: Mapping[str, Any], keys: Iterable[str], ctx: str) -> dict[str, int]:
    missing = [k for k in keys if k not in src]
    if missing:
        raise FloorplanSchemaError(f"{ctx}: missing keys {missing}")
    try:
        out = {k: int(src[k]) for k in keys}
    except Exception as e:
        raise FloorplanSchemaError(f"{ctx}: coordinates must be integers ({e})") from e
    if "x0" in out and "x1" in out and out["x0"] > out["x1"]:
        raise FloorplanSchemaError(f"{ctx}: x0 > x1")
    if "y0" in out and "y1" in out and out["y0"] > out["y1"]:
        raise FloorplanSchemaError(f"{ctx}: y0 > y1")
    return out


def _rect_list(src: Mapping[str, Any], ctx: str) -> list[dict[str, int]]:
    """Canonicalize a set of POSSIBLY-OVERLAPPING inclusive grid rectangles: the
    authored form is a rect SET; the canonical form is the UNION — any two sets covering the same cells canonicalize
    identically, so overlap/decomposition is authoring freedom, never identity."""
    raw = src.get("rects")
    if not isinstance(raw, list) or not raw:
        raise FloorplanSchemaError(f"{ctx}.rects must be a non-empty list")
    rects = [_int_rect(r, ("x0", "x1", "y0", "y1"), f"{ctx}.rects[{i}]")
             for i, r in enumerate(raw)]
    return _union_slabs(rects)


def _union_slabs(rects: list[dict[str, int]]) -> list[dict[str, int]]:
    """Deterministic maximal-horizontal-slab decomposition of a rect-set's union:
    y-bands cut at every rect edge; per band the x-intervals are merged (overlap AND
    edge-adjacency — same covered cells); vertically-contiguous bands with identical
    interval lists merge back. A single rect round-trips to itself byte-identically
    (simple regions keep their content keys). MIRRORED in the native normalizer
    (store/src/floorplan.rs union_slabs) — change both or the parity test fails."""
    ys = sorted({r["y0"] for r in rects} | {r["y1"] + 1 for r in rects})
    bands: list[list] = []  # [y0, y1, ((x0, x1), ...)]
    for ya, yb in zip(ys, ys[1:]):
        ivs = sorted((r["x0"], r["x1"]) for r in rects
                     if r["y0"] <= ya and yb - 1 <= r["y1"])
        merged: list[list[int]] = []
        for x0, x1 in ivs:
            if merged and x0 <= merged[-1][1] + 1:
                merged[-1][1] = max(merged[-1][1], x1)
            else:
                merged.append([x0, x1])
        if merged:
            if bands and bands[-1][2] == tuple(map(tuple, merged))                     and bands[-1][1] + 1 == ya:
                bands[-1][1] = yb - 1
            else:
                bands.append([ya, yb - 1, tuple(map(tuple, merged))])
    slabs = [{"x0": x0, "x1": x1, "y0": y0, "y1": y1}
             for y0, y1, ivs in bands for (x0, x1) in ivs]
    slabs.sort(key=lambda r: (r["x0"], r["y0"], r["x1"], r["y1"]))
    return slabs


def _rect_minus(a: dict[str, int], b: dict[str, int]) -> list[dict[str, int]]:
    """`a` minus `b` as up to four disjoint rects (inclusive coords). Empty when b
    covers a; [a] when disjoint. Used for union containment — mirrored in
    store/src/floorplan.rs rect_minus."""
    if a["x0"] > b["x1"] or b["x0"] > a["x1"] or a["y0"] > b["y1"] or b["y0"] > a["y1"]:
        return [dict(a)]
    out = []
    if a["y0"] < b["y0"]:
        out.append({"x0": a["x0"], "x1": a["x1"], "y0": a["y0"], "y1": b["y0"] - 1})
    if a["y1"] > b["y1"]:
        out.append({"x0": a["x0"], "x1": a["x1"], "y0": b["y1"] + 1, "y1": a["y1"]})
    ymid0, ymid1 = max(a["y0"], b["y0"]), min(a["y1"], b["y1"])
    if a["x0"] < b["x0"]:
        out.append({"x0": a["x0"], "x1": b["x0"] - 1, "y0": ymid0, "y1": ymid1})
    if a["x1"] > b["x1"]:
        out.append({"x0": b["x1"] + 1, "x1": a["x1"], "y0": ymid0, "y1": ymid1})
    return out


def _rect_bbox(rects: list[dict[str, int]]) -> dict[str, int]:
    return {"x0": min(r["x0"] for r in rects), "x1": max(r["x1"] for r in rects),
            "y0": min(r["y0"] for r in rects), "y1": max(r["y1"] for r in rects)}


def edge_band_grid(gx0: int, gy0: int, gx1: int, gy1: int, edge: str, width: int) -> dict[str, int]:
    """A `width`-deep boundary band on one edge of a gen region, IN NEXTPNR-GRID COORDS —
    the placement frame (getBelLocation), the single source of truth. Direction is
    unambiguous there: right = high grid_x, left = low grid_x, top = LOW grid_y, bottom =
    high grid_y (the device render flips y, so render-top == low grid_y). Returns a grid rect {x0,y0,x1,y1}; pre_place_gen selects boundary FFs whose
    getBelLocation falls inside it. This sidesteps the CLB-tile / vivado-CLB frames that map
    non-linearly to the placement grid. floorplan_regions re-exports it."""
    if edge not in EDGES:
        raise FloorplanSchemaError(f"unknown edge {edge!r}; expected one of {EDGES}")
    w = max(1, int(width))
    if edge == "right":
        return {"x0": max(gx0, gx1 - w + 1), "x1": gx1, "y0": gy0, "y1": gy1}
    if edge == "left":
        return {"x0": gx0, "x1": min(gx1, gx0 + w - 1), "y0": gy0, "y1": gy1}
    if edge == "top":  # render-top == low grid_y
        return {"x0": gx0, "x1": gx1, "y0": gy0, "y1": min(gy1, gy0 + w - 1)}
    return {"x0": gx0, "x1": gx1, "y0": max(gy0, gy1 - w + 1), "y1": gy1}


def raw_regions(floorplan: Mapping[str, Any]) -> dict[str, dict[str, Any]]:
    """Return authored region blocks keyed by partition id; legacy maps to <legacy>."""
    if "gen_regions" in floorplan:
        regs = floorplan["gen_regions"]
        if not isinstance(regs, dict):
            raise FloorplanSchemaError("gen_regions must be an object")
        return {str(k): deepcopy(v) for k, v in regs.items()}
    if "gen_master_region" in floorplan:
        return {"<legacy>": deepcopy(floorplan["gen_master_region"])}
    raise FloorplanSchemaError("expected gen_regions or legacy gen_master_region")


def _normalize_region(block: Mapping[str, Any], partition_id: str) -> dict[str, Any]:
    ctx = f"{partition_id}.region"
    if "nextpnr_grid" not in block:
        raise FloorplanSchemaError(f"{ctx}: missing nextpnr_grid")

    display: dict[str, Any] = {}
    vivado_clb = None
    if "vivado_clb" in block:
        vivado_clb = _int_rect(block["vivado_clb"], ("x0", "x1", "y0", "y1"), f"{ctx}.vivado_clb")
        display["vivado_clb"] = vivado_clb
    if "vivado_int" in block:
        display["vivado_int"] = _int_rect(block["vivado_int"], ("x0", "x1", "y0", "y1"), f"{ctx}.vivado_int")

    grid_src = dict(block["nextpnr_grid"])
    if "rects" in grid_src:
        rects = _rect_list(grid_src, f"{ctx}.nextpnr_grid")
        return {"grid": _rect_bbox(rects), "rects": rects, "display": display}
    if "y0" not in grid_src:
        if vivado_clb is None:
            raise FloorplanSchemaError(f"{ctx}.nextpnr_grid: missing y0 and no vivado_clb to derive it")
        # The same conversion pre_place_gen.py uses.
        grid_src["y0"] = int(grid_src["y1"]) - (vivado_clb["y1"] - vivado_clb["y0"])
    grid = _int_rect(grid_src, ("x0", "x1", "y0", "y1"), f"{ctx}.nextpnr_grid")
    return {"grid": grid, "display": display}


def _nearest_horizontal_edge(partition_id: str, block: Mapping[str, Any], all_blocks: Mapping[str, Any], fallback: str) -> str:
    if fallback not in HORIZONTAL_EDGES:
        fallback = "right"
    my = block.get("vivado_clb") or {}
    if not all(k in my for k in ("x0", "x1")):
        return fallback
    best_gap = None
    best_edge = fallback
    for pid, other_block in all_blocks.items():
        if pid == partition_id:
            continue
        other = other_block.get("vivado_clb") or {}
        if not all(k in other for k in ("x0", "x1")):
            continue
        gap_right = other["x0"] - my["x1"] - 1 if other["x0"] > my["x1"] else None
        gap_left = my["x0"] - other["x1"] - 1 if my["x0"] > other["x1"] else None
        for gap, edge in ((gap_right, "right"), (gap_left, "left")):
            if gap is not None and (best_gap is None or gap < best_gap):
                best_gap = gap
                best_edge = edge
    return best_edge


def _auto_legacy_tile_rect(block: Mapping[str, Any], all_blocks: Mapping[str, Any], partition_id: str, bz: Mapping[str, Any]) -> tuple[dict[str, int], str, int]:
    """Match resolve_boundary_zone(auto)'s CLB/tile rectangle semantics."""
    clb = _int_rect(block.get("vivado_clb", {}), ("x0", "x1", "y0", "y1"), f"{partition_id}.vivado_clb")
    width = max(1, min(int(bz.get("width", bz.get("width_cols", 2))), clb["x1"] - clb["x0"] + 1))
    edge = _nearest_horizontal_edge(partition_id, block, all_blocks, bz.get("edge", "right"))
    if edge == "right":
        x0, x1 = clb["x1"] - width + 1, clb["x1"]
    else:
        x0, x1 = clb["x0"], clb["x0"] + width - 1
    return {"x0": x0, "x1": x1, "y0": clb["y0"], "y1": clb["y1"]}, edge, width


def _grid_zone_from_spec(spec: Mapping[str, Any], region_grid: Mapping[str, int], ctx: str) -> dict[str, Any]:
    if "rects" in spec:
        rects = _rect_list(spec, ctx)
        zone = {"frame": "grid", "rects": rects}
        edge = spec.get("edge")
        if edge is not None:
            if edge not in EDGES:
                raise FloorplanSchemaError(f"{ctx}.edge={edge!r}; expected one of {EDGES}")
            zone["edge"] = edge
        return zone
    if "nextpnr_grid" in spec:
        grid = _int_rect(spec["nextpnr_grid"], ("x0", "x1", "y0", "y1"), f"{ctx}.nextpnr_grid")
        zone = {"frame": "grid", "rect": grid}
        edge = spec.get("edge")
        if edge is not None:
            if edge not in EDGES:
                raise FloorplanSchemaError(f"{ctx}.edge={edge!r}; expected one of {EDGES}")
            zone["edge"] = edge
        return zone
    edge = spec.get("edge")
    if edge not in EDGES:
        raise FloorplanSchemaError(f"{ctx}: expected edge in {EDGES} or explicit nextpnr_grid")
    width = int(spec.get("width", spec.get("width_cols", 2)))
    return {"frame": "grid", "rect": edge_band_grid(region_grid["x0"], region_grid["y0"], region_grid["x1"], region_grid["y1"], edge, width),
            "edge": edge, "width": width}


def _expected_ports_by_iface(expected_ports: Iterable[Mapping[str, Any]] | None) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {}
    for p in expected_ports or []:
        iface = p.get("iface")
        name = p.get("name")
        if iface and name:
            out.setdefault(str(iface), []).append(str(name))
    for names in out.values():
        names.sort()
    return out


def _normalize_boundary(block: Mapping[str, Any], all_blocks: Mapping[str, Any], partition_id: str,
                        region_grid: Mapping[str, int], expected_ports: Iterable[Mapping[str, Any]] | None) -> dict[str, Any]:
    bz = dict(block.get("boundary_zone") or {"strategy": "auto"})
    by_iface = _expected_ports_by_iface(expected_ports)

    if "interfaces" in bz:
        interfaces: dict[str, Any] = {}
        seen: set[str] = set()
        for name, spec in sorted((bz.get("interfaces") or {}).items()):
            zone = _grid_zone_from_spec(spec, region_grid, f"{partition_id}.boundary.interfaces.{name}")
            signals = sorted(set(str(s) for s in spec.get("signals", [])) or by_iface.get(str(name), []))
            overlap = seen.intersection(signals)
            if overlap:
                raise FloorplanSchemaError(f"{partition_id}: signals assigned to multiple interfaces: {sorted(overlap)}")
            seen.update(signals)
            if signals:
                zone["signals"] = signals
            interfaces[str(name)] = zone
        out = {"mode": "interfaces", "interfaces": interfaces}
        if "default" in bz:
            out["default"] = _grid_zone_from_spec(bz["default"], region_grid, f"{partition_id}.boundary.default")
        return out

    strategy = bz.get("strategy", "auto")
    if strategy == "context":
        raise FloorplanSchemaError(f"{partition_id}: boundary_zone strategy='context' is not implemented")
    if strategy not in ("auto", "manual"):
        raise FloorplanSchemaError(f"{partition_id}: unknown boundary_zone strategy {strategy!r}")

    if strategy == "manual":
        if "nextpnr_grid" not in bz:
            raise FloorplanSchemaError(f"{partition_id}.boundary: manual requires nextpnr_grid")
        grid_hint = _int_rect(bz["nextpnr_grid"], ("x0", "x1", "y0", "y1"), f"{partition_id}.boundary.nextpnr_grid")
        edge = bz.get("edge")
        if edge is not None and edge not in EDGES:
            raise FloorplanSchemaError(f"{partition_id}.boundary.edge={edge!r}; expected one of {EDGES}")
        # pre_place_gen's tile-frame path filters using _zone_clb when present.
        if "vivado_clb" in bz:
            rect = _int_rect(bz["vivado_clb"], ("x0", "x1", "y0", "y1"), f"{partition_id}.boundary.vivado_clb")
            default = {"frame": "tile", "rect": rect, "grid_hint": grid_hint}
        else:
            default = {"frame": "grid", "rect": grid_hint}
        if edge:
            default["edge"] = edge
        if "width" in bz or "width_cols" in bz:
            default["width"] = int(bz.get("width", bz.get("width_cols")))
        return {"mode": "single", "strategy": "manual", "default": default}

    rect, edge, width = _auto_legacy_tile_rect(block, all_blocks, partition_id, bz)
    return {"mode": "single", "strategy": "auto", "default": {"frame": "tile", "rect": rect, "edge": edge, "width": width}}


def normalize_floorplan(floorplan: Mapping[str, Any], expected_ports_by_partition: Mapping[str, Iterable[Mapping[str, Any]]] | None = None) -> dict[str, Any]:
    regs = raw_regions(floorplan)
    expected_ports_by_partition = expected_ports_by_partition or {}
    out: dict[str, Any] = {"schema": CACHE_SLOT_SCHEMA, "regions": {}}
    for pid, block in regs.items():
        region = _normalize_region(block, pid)
        boundary = _normalize_boundary(block, regs, pid, region["grid"], expected_ports_by_partition.get(pid))
        # Validate grid-frame INTERFACE zones sit inside the region (authored, multi-edge).
        # Tile-frame zones are in the legacy tile frame (containment not meaningful). The single
        # `default` boundary is NOT containment-checked: its grid rect is the device-true corner
        # band, which legitimately hugs or extends past the region's bottom
        # edge — pre_place_gen derives GEN_Y0 from the boundary, so the region grid y0 is a
        # cache-identity coord, not a placement bound.
        for zone in (boundary.get("interfaces") or {}).values():
            if zone.get("frame") != "grid":
                continue
            zone_rects = zone["rects"] if "rects" in zone else [zone["rect"]]
            region_rects = region.get("rects", [region["grid"]])
            for rect in zone_rects:
                # UNION containment: the region is the union of its slabs
                # — a zone may legally span several. Subtract every slab's coverage
                # from the zone; any remainder is genuinely outside.
                remainder = [rect]
                for outer in region_rects:
                    nxt = []
                    for piece in remainder:
                        nxt.extend(_rect_minus(piece, outer))
                    remainder = nxt
                    if not remainder:
                        break
                if remainder:
                    raise FloorplanSchemaError(f"{pid}: boundary interface zone {rect} outside region {region_rects}")
        region_norm = {"grid": region["grid"]}
        if "rects" in region:
            region_norm["rects"] = region["rects"]
        out["regions"][pid] = {
            "region": region_norm,
            "boundary": boundary,
            "display": region["display"],
            "source_floorplan_block": strip_cosmetic(block),
        }
    return out


def expected_ports_by_partition_from_plan(plan: Mapping[str, Any]) -> dict[str, list[Mapping[str, Any]]]:
    return {p["partition_id"]: p.get("expected_ports", [])
            for p in plan.get("partitions", []) if p.get("partition_id")}


def normalize_floorplan_file(path: str | Path, plan: Mapping[str, Any] | None = None,
                             expected_ports: Iterable[Mapping[str, Any]] | None = None,
                             partition_id: str | None = None) -> dict[str, Any]:
    if plan is not None:
        ep = expected_ports_by_partition_from_plan(plan)
    elif expected_ports is not None and partition_id is not None:
        ep = {partition_id: list(expected_ports)}
    else:
        ep = {}
    return normalize_floorplan(load_json(path), ep)


def cache_slot_spec(norm: Mapping[str, Any], partition_id: str) -> dict[str, Any]:
    r = norm["regions"][partition_id]
    return {"schema": CACHE_SLOT_SCHEMA,
            "semantics": "pre_place_gen_v1",
            "region": deepcopy(r["region"]),
            "boundary": deepcopy(r["boundary"])}


def cache_slot_spec_from_file(path: str | Path, partition_id: str,
                              expected_ports: Iterable[Mapping[str, Any]] | None = None) -> dict[str, Any]:
    norm = normalize_floorplan_file(path, expected_ports=expected_ports, partition_id=partition_id)
    # Legacy gen_master_region normalizes under <legacy>; map requested partition to it.
    pid = partition_id if partition_id in norm["regions"] else "<legacy>"
    return cache_slot_spec(norm, pid)


def _emit_slot_spec(argv: list[str]) -> int:
    """`emit-slot-spec` subcommand: the normalized slot spec for ONE partition as canonical
    JSON (sorted keys, compact separators) on stdout. This is the single source of truth for
    slot normalization: the Rust spec (store/src/spec.rs) hashes these EXACT bytes and never
    re-implements the logic. It reuses cache_slot_spec_from_file, so normalization lives in
    one place and cannot fork. --plan supplies iface expected_ports when present."""
    ap = argparse.ArgumentParser(prog="floorplan_schema.py emit-slot-spec")
    ap.add_argument("--floorplan", required=True)
    ap.add_argument("--partition", help="one partition (mutually exclusive with --all)")
    ap.add_argument("--all", action="store_true",
                    help="emit {partition_id: <single-mode text>} for EVERY plan partition "
                         "(one spawn instead of N; requires --plan)")
    ap.add_argument("--plan", help="split_flow.json for iface expected_ports (required by --all)")
    args = ap.parse_args(argv)
    if bool(args.partition) == bool(args.all):
        ap.error("exactly one of --partition / --all is required")

    def one(pid, expected_ports):
        spec = cache_slot_spec_from_file(args.floorplan, pid, expected_ports=expected_ports)
        # compact separators + sorted keys = the byte-stable form Rust digests.
        # This string IS the slot digest input — batch mode must
        # transport it VERBATIM (as a JSON string value), never re-serialize the object.
        return json.dumps(spec, sort_keys=True, separators=(",", ":"))

    ep = expected_ports_by_partition_from_plan(load_json(args.plan)) if args.plan else {}
    if args.all:
        if not args.plan:
            ap.error("--all requires --plan (the partition list comes from it)")
        pids = [p["partition_id"] for p in load_json(args.plan).get("partitions", [])]
        sys.stdout.write(json.dumps({pid: one(pid, ep.get(pid)) for pid in pids},
                                    sort_keys=True))
    else:
        sys.stdout.write(one(args.partition, ep.get(args.partition)))
    return 0


def main() -> int:
    # Subcommand dispatch is kept minimal so the legacy positional CLI below is unchanged.
    if len(sys.argv) > 1 and sys.argv[1] == "emit-slot-spec":
        return _emit_slot_spec(sys.argv[2:])
    if len(sys.argv) > 1 and sys.argv[1] == "content-envelope":
        # The syntax-independent identity of ONE floorplan file: the canonical bytes of
        # the PLAN-independent normalized envelope (no expected_ports — the key is a
        # property of the floorplan alone, not of the design it is applied to). sha256 of
        # EXACTLY these bytes is the floorplan content key
        # (opensstore-contract::floorplan_content_key) — the vault's `floorplan` option
        # value. Path, filename, formatting and key order never enter.
        sys.stdout.write(json.dumps(
            normalize_floorplan(load_json(sys.argv[2])),
            sort_keys=True, separators=(",", ":")))
        return 0
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("floorplan")
    ap.add_argument("--plan", help="optional split_flow.json for iface expected_ports")
    ap.add_argument("--partition", help="emit one partition only")
    ap.add_argument("--cache-slot-spec", action="store_true")
    args = ap.parse_args()
    plan = load_json(args.plan) if args.plan else None
    norm = normalize_floorplan_file(args.floorplan, plan=plan)
    obj: Any = norm
    if args.partition:
        pid = args.partition if args.partition in norm["regions"] else "<legacy>"
        obj = cache_slot_spec(norm, pid) if args.cache_slot_spec else norm["regions"][pid]
    print(json.dumps(obj, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
