#!/usr/bin/env python3
"""Unit tests for floorplan_regions — the coordinate/zone/edge resolution that the bind's
placement depends on. Pure functions (no nextpnr ctx), so they run in milliseconds:

    python3 split_flow/tests/test_floorplan_regions.py    # or: pytest

The per-interface edge math and the three coordinate frames are otherwise only
exercised by full 5–15 min binds.
"""
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "gen"))
import floorplan_regions as fr  # noqa: E402


# ── edge_band_grid: bands are in the nextpnr-GRID frame (the placement source of truth).
#    right=high x, left=low x, top=LOW y, bottom=high y (render flips y); width clamps. ──
def test_edge_band_right():
    b = fr.edge_band_grid(10, 56, 52, 155, "right", 2)
    assert b == {"x0": 51, "x1": 52, "y0": 56, "y1": 155}, b


def test_edge_band_left():
    b = fr.edge_band_grid(10, 56, 52, 155, "left", 2)
    assert b == {"x0": 10, "x1": 11, "y0": 56, "y1": 155}, b


def test_edge_band_top_is_low_y():
    # top == low grid_y (the render-top), NOT high y.
    b = fr.edge_band_grid(10, 56, 52, 155, "top", 2)
    assert b == {"x0": 10, "x1": 52, "y0": 56, "y1": 57}, b


def test_edge_band_bottom_is_high_y():
    b = fr.edge_band_grid(10, 56, 52, 155, "bottom", 2)
    assert b == {"x0": 10, "x1": 52, "y0": 154, "y1": 155}, b


def test_edge_band_width_clamps_to_region():
    # width wider than the region must not invert/escape the rectangle.
    b = fr.edge_band_grid(10, 56, 12, 155, "right", 9)
    assert b["x0"] >= 10 and b["x0"] <= b["x1"] == 12, b


def test_edge_band_unknown_edge_raises():
    try:
        fr.edge_band_grid(10, 56, 52, 155, "sideways", 2)
    except RuntimeError:
        return
    assert False, "unknown edge should raise"


def test_tile_zone_to_grid_exact_and_empty():
    from floorplan_regions import tile_zone_to_grid
    corners = [(0, 27, 54, 155), (0, 28, 55, 155), (12, 27, 54, 143), (12, 28, 55, 143)]
    gr, extra, missing = tile_zone_to_grid(corners, {"x0": 27, "x1": 28, "y0": 0, "y1": 12})
    assert gr == {"x0": 54, "x1": 55, "y0": 143, "y1": 155} and not extra and not missing
    gr, extra, missing = tile_zone_to_grid(corners, {"x0": 99, "x1": 99, "y0": 0, "y1": 0})
    assert gr is None and not extra and not missing


def test_tile_zone_to_grid_reports_inexact():
    from floorplan_regions import tile_zone_to_grid
    # A corner whose grid loc sits INSIDE the selected bbox but whose tile coords sit
    # OUTSIDE the tile rect (non-monotone tile<->grid mapping) must surface as `extra` --
    # the caller refuses to place rather than silently widening the zone.
    corners = [(0, 27, 54, 155), (12, 27, 54, 143),
               (6, 99, 54, 149)]  # interloper: tile X99, grid inside the bbox
    gr, extra, missing = tile_zone_to_grid(corners, {"x0": 27, "x1": 27, "y0": 0, "y1": 12})
    assert extra == [(6, 99)] and not missing


# ── carve_gen_region: derive the gen logic region from a single boundary strip.
#    Pick the carve direction that leaves more rows; top strips stay byte-identical to
#    `max(rows)+1`, bottom strips don't collapse. Y is grid (low y == top). ──
def test_carve_top_strip_matches_historical():
    # boundary FFs hug the top of the region -> logic fills downward, exactly max(rows)+1.
    y0, y1 = fr.carve_gen_region(83, 133, {83, 84, 85})     # six_otter coreB shape
    assert (y0, y1) == (86, 133), (y0, y1)                  # == max(ys)+1 .. region_y1


def test_carve_top_strip_ffs_above_region():
    # baseline layouts locked FFs a few rows ABOVE the region top; still a top strip.
    y0, y1 = fr.carve_gen_region(57, 102, {49, 50, 51, 52, 53})
    assert (y0, y1) == (54, 102), (y0, y1)


def test_carve_bottom_strip_no_collapse():
    # six_otter coreA: region y1..61, edge:"bottom" band FFs at 58-60. max+1 would give
    # y[61..61] (1 row); carve-bottom gives the whole region above the anchors.
    y0, y1 = fr.carve_gen_region(1, 61, {58, 59, 60})
    assert (y0, y1) == (1, 57), (y0, y1)


def test_carve_bottom_strip_coreC():
    y0, y1 = fr.carve_gen_region(0, 58, {55, 56, 57})       # six_otter coreC shape
    assert (y0, y1) == (0, 54), (y0, y1)


def test_carve_full_height_band_falls_back_to_full_region():
    # A left/right band's FFs span the whole height -> neither carve is viable -> full region
    # (FFs are locked inside; logic legalises around them, like the interface path).
    y0, y1 = fr.carve_gen_region(20, 60, set(range(20, 61)))
    assert (y0, y1) == (20, 60), (y0, y1)


def test_carve_empty_boundary_is_full_region():
    assert fr.carve_gen_region(10, 40, set()) == (10, 40)


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")
