import json
import os


_REQUIRED_KEYS = {
    "nextpnr_grid": ("x0", "x1", "y1"),
    "vivado_clb": ("x0", "x1", "y0", "y1"),
    "vivado_int": ("x0", "x1", "y0", "y1"),
}


def load_floorplan_from_env(tool_name):
    floorplan_path = os.environ.get("SPLIT_FLOORPLAN_JSON")
    if not floorplan_path:
        raise RuntimeError(
            f"[{tool_name}] SPLIT_FLOORPLAN_JSON is required and must point to a floorplan JSON"
        )

    with open(floorplan_path) as f:
        floorplan = json.load(f)

    return floorplan, floorplan_path


def _extract_region_block(region_block, field_name, partition_id, floorplan_path, tool_name):
    try:
        field = region_block[field_name]
    except KeyError:
        raise RuntimeError(
            f"[{tool_name}] missing required floorplan key: {field_name} "
            f"for partition '{partition_id}' in {floorplan_path}"
        )

    if field_name == "nextpnr_grid" and "rects" in field:
        rects = field["rects"]
        if not isinstance(rects, list) or not rects:
            raise RuntimeError(
                f"[{tool_name}] {field_name}.rects must be a non-empty list for partition "
                f"'{partition_id}' in {floorplan_path}")
        try:
            return {"x0": min(int(r["x0"]) for r in rects),
                    "x1": max(int(r["x1"]) for r in rects),
                    "y1": max(int(r["y1"]) for r in rects)}
        except (KeyError, TypeError, ValueError) as e:
            raise RuntimeError(
                f"[{tool_name}] invalid {field_name}.rects for partition '{partition_id}' "
                f"in {floorplan_path}: {e}") from e
    required = _REQUIRED_KEYS[field_name]
    try:
        return {k: field[k] for k in required}
    except KeyError as e:
        raise RuntimeError(
            f"[{tool_name}] missing required floorplan key: {field_name}.{e.args[0]} "
            f"for partition '{partition_id}' in {floorplan_path}"
        )


def resolve_boundary_zone(floorplan, floorplan_path, partition_id, gen_region, tool_name):
    """Resolve a boundary_zone spec to a concrete rectangle for *partition_id*.

    Returns (zone_clb, zone_grid, strategy, consumer_edge) where:
      zone_clb      = {x0, x1, y0, y1} in Vivado CLB coordinates (or None)
      zone_grid     = {x0, x1, y0, y1} in nextpnr grid coordinates
      consumer_edge = "left" | "right" | None — the gen-region edge that faces
                      this partition's consumer (the sibling gen / glue the
                      boundary FFs drive). For 'manual' it is the declared
                      `edge` hint; for 'auto' it is the neighbour-scan result
                      (`best_edge`). None when no direction can be derived.
                      pre_place_gen.py uses it to bias boundary-FF tile choice
                      toward the consumer; it is fmax-only and
                      does not affect the zone rectangle.
    The caller uses zone_grid directly for createRectangularRegion.

    Strategies:
      "manual"  — zone_grid comes from the floorplan (nextpnr_grid field).
      "auto"    — heuristic: edge toward the nearest neighbour partition,
                   width_cols columns deep, full Y span of the gen region.
      "context" — not yet implemented (reserved for future design-context pass).
    """
    gen_regions = floorplan.get("gen_regions", {})
    zone_spec = gen_regions.get(partition_id, {}).get("boundary_zone")
    if zone_spec is None:
        if "gen_regions" not in floorplan:
            # Single-gen schema (gen_master_region): there is no place to declare a
            # boundary_zone, so auto-derive one from the gen region. The 'auto'
            # strategy below works off gen_region alone (the neighbour scan is a
            # no-op with no other partitions).
            zone_spec = {"strategy": "auto"}
        else:
            raise RuntimeError(
                f"[{tool_name}] partition '{partition_id}' has no 'boundary_zone' in {floorplan_path}; "
                f"add a boundary_zone entry to gen_regions.{partition_id} (spec §5.1)"
            )

    strategy = zone_spec.get("strategy", "auto")

    if strategy == "manual":
        grid = zone_spec.get("nextpnr_grid")
        if grid is None:
            raise RuntimeError(
                f"[{tool_name}] partition '{partition_id}' boundary_zone strategy='manual' "
                f"requires nextpnr_grid in {floorplan_path}"
            )
        required = ("x0", "x1", "y0", "y1")
        missing = [k for k in required if k not in grid]
        if missing:
            raise RuntimeError(
                f"[{tool_name}] partition '{partition_id}' boundary_zone.nextpnr_grid "
                f"missing keys: {missing} in {floorplan_path}"
            )
        clb = zone_spec.get("vivado_clb")
        # The declared `edge` hint is the consumer-facing direction (the manual
        # zone is already cut on that side). Surface it for boundary-FF biasing.
        manual_edge = zone_spec.get("edge")
        if manual_edge not in ("left", "right"):
            manual_edge = None
        return clb, {k: grid[k] for k in required}, strategy, manual_edge

    if strategy == "context":
        raise RuntimeError(
            f"[{tool_name}] boundary_zone strategy='context' is not yet implemented (spec §7)"
        )

    if strategy != "auto":
        raise RuntimeError(
            f"[{tool_name}] unknown boundary_zone strategy '{strategy}' for partition "
            f"'{partition_id}' in {floorplan_path}; expected 'manual' | 'auto' | 'context'"
        )

    # ── auto strategy: heuristic edge + width ──────────────────────────────
    edge = zone_spec.get("edge", "right")
    width_cols = zone_spec.get("width_cols", 2)

    # Full CLB range of this gen (from its region definition).
    my_clb = gen_region.get("vivado_clb", {})
    my_x0 = my_clb["x0"]
    my_x1 = my_clb["x1"]
    my_y0 = my_clb["y0"]
    my_y1 = my_clb["y1"]

    # Full grid range of this gen.
    my_grid = gen_region.get("nextpnr_grid", {})
    gx0 = my_grid["x0"]
    gx1 = my_grid["x1"]
    gy1 = my_grid["y1"]  # grid y1 = top = CLB y0

    # Find nearest neighbour by CLB gap in each direction.
    best_gap = None
    best_edge = edge  # fall back to the user hint
    for pid, rblk in gen_regions.items():
        if pid == partition_id:
            continue
        other_clb = rblk.get("vivado_clb", {})
        if not other_clb:
            continue
        ox0 = other_clb["x0"]
        ox1 = other_clb["x1"]
        # Gap to the right: other.x0 - my.x1 - 1
        gap_right = ox0 - my_x1 - 1 if ox0 > my_x1 else None
        # Gap to the left: my.x0 - other.x1 - 1
        gap_left = my_x0 - ox1 - 1 if my_x0 > ox1 else None
        for g, e in [(gap_right, "right"), (gap_left, "left")]:
            if g is not None and (best_gap is None or g < best_gap):
                best_gap = g
                best_edge = e

    # Clamp width to available columns.
    width_cols = max(1, min(width_cols, my_x1 - my_x0 + 1))

    # Map zone CLB columns to grid columns via linear interpolation.
    clb_span = my_x1 - my_x0
    if best_edge == "right":
        zx0_clb = my_x1 - width_cols + 1
        zx1_clb = my_x1
    else:  # left
        zx0_clb = my_x0
        zx1_clb = my_x0 + width_cols - 1

    # Map zone CLB columns to grid columns via linear interpolation.
    clb_span = my_x1 - my_x0
    if clb_span > 0:
        if best_edge == "right":
            zx0 = gx0 + round((zx0_clb - my_x0) / clb_span * (gx1 - gx0))
            zx1 = gx1
        else:  # left
            zx0 = gx0
            zx1 = gx0 + round(width_cols / clb_span * (gx1 - gx0)) - 1
    else:
        zx0 = gx0
        zx1 = gx1

    gy0 = gy1 - (my_y1 - my_y0)  # grid y0 = bottom

    if strategy == "auto":
        # Derive zone CLB from the gen's CLB range.
        clb = {"x0": zx0_clb, "x1": zx1_clb, "y0": my_y0, "y1": my_y1}
    else:
        clb = None

    # best_edge is the neighbour-scan result (or the user hint when no neighbour
    # was found); it is the gen edge facing the consumer.
    consumer_edge = best_edge if best_edge in ("left", "right") else None
    return clb, {"x0": zx0, "x1": zx1, "y0": gy0, "y1": gy1}, strategy, consumer_edge


# edge_band_grid / EDGES live in floorplan_schema (it raises FloorplanSchemaError, a
# RuntimeError subclass).
from floorplan_schema import EDGES, edge_band_grid  # noqa: E402,F401


def carve_gen_region(region_y0, region_y1, boundary_grid_ys):
    """Carve the single boundary strip's tile rows out of a gen's logic region.

    The gen's SLICE logic is region-constrained (createRectangularRegion) so HeAP's
    legaliser doesn't fight the LOCKED boundary FFs. A single boundary band hugs one
    horizontal edge of the region; the logic must fill AWAY from it:

      * TOP strip  (FFs at low grid_y)  -> logic below: (max(rows)+1 .. region_y1)
      * BOTTOM strip (FFs at high grid_y) -> logic above: (region_y0 .. min(rows)-1)

    We pick whichever direction leaves MORE logic rows, so the choice is robust to an
    unreliable authored `edge` label and to FFs sitting just outside the region. For every
    top-strip floorplan carve-top wins and the result is byte-identical to
    `GEN_Y0 = max(boundary_grid_ys)+1` (with GEN_Y1 = region_y1). A left/right band whose FFs span the full height leaves neither
    carve viable and returns the full region (region_y0..region_y1) -- the FFs are locked
    inside and the logic legalises around them, exactly like the multi-interface path.

    Returns (gen_y0, gen_y1). Y is nextpnr grid (low grid_y == top of die).
    """
    if not boundary_grid_ys:
        return region_y0, region_y1
    b_lo, b_hi = min(boundary_grid_ys), max(boundary_grid_ys)
    top_rows = region_y1 - (b_hi + 1) + 1        # rows left if the strip is at the top
    bot_rows = (b_lo - 1) - region_y0 + 1        # rows left if the strip is at the bottom
    if top_rows >= bot_rows and top_rows >= 1:
        return b_hi + 1, region_y1               # top strip
    if bot_rows >= 1:
        return region_y0, b_lo - 1               # bottom strip: logic above the anchors
    return region_y0, region_y1                  # left/right or degenerate: full region


def resolve_partition_regions(
    floorplan,
    floorplan_path,
    partition_ids,
    tool_name,
    fields,
):
    partition_ids = list(partition_ids)
    if not partition_ids:
        return {}, "empty"

    if "gen_regions" in floorplan:
        region_map = floorplan["gen_regions"]
        resolved = {}
        for partition_id in partition_ids:
            try:
                region_block = region_map[partition_id]
            except KeyError:
                known = ", ".join(sorted(region_map)) or "<none>"
                raise RuntimeError(
                    f"[{tool_name}] no gen_regions entry for partition '{partition_id}' in {floorplan_path}; "
                    f"known partitions: {known}"
                )
            resolved[partition_id] = {
                field_name: _extract_region_block(
                    region_block, field_name, partition_id, floorplan_path, tool_name
                )
                for field_name in fields
            }
        return resolved, "gen_regions"

    try:
        legacy_block = floorplan["gen_master_region"]
    except KeyError as e:
        raise RuntimeError(
            f"[{tool_name}] missing required floorplan key: {e} in {floorplan_path}; "
            "expected either legacy 'gen_master_region' or multi-partition 'gen_regions'"
        )

    resolved_legacy = {
        field_name: _extract_region_block(
            legacy_block, field_name, "<legacy>", floorplan_path, tool_name
        )
        for field_name in fields
    }
    return {partition_id: dict(resolved_legacy) for partition_id in partition_ids}, "gen_master_region"


def tile_zone_to_grid(corners, rect):
    """The placement-grid rectangle equivalent of a
    tile-frame boundary zone, derived from the device's own corner-tile scan.

    ``corners`` is an iterable of ``(ty, tx, gx, gy)`` — tile-name Y/X and
    placement-grid x/y for every candidate corner tile (pre_place_gen's scan).
    ``rect`` is the authored tile-frame band (tile-name coords).

    Returns ``(grid_rect, extra, missing)``: the grid bbox of the tile-selected
    set, plus the corner tiles a grid-bbox filter would add/lose vs the tile
    filter. ``extra == missing == []`` ⇔ the conversion is EXACT (the caller
    must refuse to place when it isn't, rather than silently move boundary FFs). Returns ``(None, [], [])`` when the tile
    filter selects nothing (the zone is empty either way).
    """
    sel = [(ty, tx, gx, gy) for (ty, tx, gx, gy) in corners
           if rect["x0"] <= tx <= rect["x1"] and rect["y0"] <= ty <= rect["y1"]]
    if not sel:
        return None, [], []
    grid_rect = {"x0": min(t[2] for t in sel), "x1": max(t[2] for t in sel),
                 "y0": min(t[3] for t in sel), "y1": max(t[3] for t in sel)}
    tile_set = {(ty, tx) for (ty, tx, _, _) in sel}
    grid_set = {(ty, tx) for (ty, tx, gx, gy) in corners
                if grid_rect["x0"] <= gx <= grid_rect["x1"]
                and grid_rect["y0"] <= gy <= grid_rect["y1"]}
    extra = sorted(grid_set - tile_set)
    missing = sorted(tile_set - grid_set)
    return grid_rect, extra, missing
