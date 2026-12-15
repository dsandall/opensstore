#!/usr/bin/env python3
"""Unit tests for floorplan_schema normalization and cache-slot semantics."""
import json
import os
import sys
import tempfile
from pathlib import Path

SPLIT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SPLIT / "gen"))
import floorplan_schema as fs  # noqa: E402


def test_auto_region_derives_grid_y0_and_tile_boundary():
    fp = {
        "gen_regions": {"gen": {
            "nextpnr_grid": {"x0": 10, "x1": 24, "y1": 155},
            "vivado_clb": {"x0": 0, "x1": 8, "y0": 0, "y1": 12},
            "vivado_int": {"x0": 0, "x1": 8, "y0": 0, "y1": 12},
            "boundary_zone": {"strategy": "auto"},
        }}
    }
    norm = fs.normalize_floorplan(fp)
    spec = fs.cache_slot_spec(norm, "gen")
    assert spec["region"]["grid"] == {"x0": 10, "x1": 24, "y0": 143, "y1": 155}
    assert spec["boundary"]["strategy"] == "auto"
    assert spec["boundary"]["default"]["frame"] == "tile"
    assert spec["boundary"]["default"]["rect"] == {"x0": 7, "x1": 8, "y0": 0, "y1": 12}
    assert "vivado_int" not in spec["region"]


def test_manual_legacy_records_actual_tile_frame_and_grid_hint():
    fp = {"gen_regions": {"genA": {
        "nextpnr_grid": {"x0": 70, "x1": 84, "y1": 155},
        "vivado_clb": {"x0": 27, "x1": 33, "y0": 0, "y1": 12},
        "boundary_zone": {
            "strategy": "manual", "edge": "right", "width_cols": 2,
            "nextpnr_grid": {"x0": 70, "x1": 84, "y0": 143, "y1": 143},
            "vivado_clb": {"x0": 27, "x1": 33, "y0": 12, "y1": 12},
        },
    }}}
    z = fs.cache_slot_spec(fs.normalize_floorplan(fp), "genA")["boundary"]["default"]
    assert z["frame"] == "tile"
    assert z["rect"] == {"x0": 27, "x1": 33, "y0": 12, "y1": 12}
    assert z["grid_hint"] == {"x0": 70, "x1": 84, "y0": 143, "y1": 143}
    assert z["width"] == 2


def test_interfaces_can_get_signal_membership_from_expected_ports():
    fp = {"gen_regions": {"coreA": {
        "nextpnr_grid": {"x0": 10, "x1": 52, "y1": 155},
        "vivado_clb": {"x0": 2, "x1": 20, "y0": 0, "y1": 99},
        "boundary_zone": {
            "interfaces": {
                "leds": {"edge": "right", "width": 2},
                "ctrl": {"edge": "top", "width": 2},
            },
            "default": {"edge": "right", "width": 2},
        },
    }}}
    expected = {"coreA": [
        {"name": "led_data", "role": "launch", "direction": "output", "width": 16, "iface": "leds"},
        {"name": "led_we", "role": "launch", "direction": "output", "width": 1, "iface": "ctrl"},
    ]}
    b = fs.normalize_floorplan(fp, expected)["regions"]["coreA"]["boundary"]
    assert b["mode"] == "interfaces"
    assert b["interfaces"]["leds"]["signals"] == ["led_data"]
    assert b["interfaces"]["leds"]["rect"] == {"x0": 51, "x1": 52, "y0": 56, "y1": 155}
    assert b["interfaces"]["ctrl"]["rect"] == {"x0": 10, "x1": 52, "y0": 56, "y1": 57}


def test_cosmetic_and_display_metadata_do_not_affect_cache_slot_when_not_placement_inputs():
    base = {"_note": "a", "gen_regions": {"gen": {
        "nextpnr_grid": {"x0": 10, "x1": 20, "y0": 50, "y1": 60},
        "vivado_int": {"x0": 1, "x1": 2, "y0": 3, "y1": 4},
        "boundary_zone": {
            "strategy": "manual",
            "nextpnr_grid": {"x0": 10, "x1": 11, "y0": 50, "y1": 60},
        },
    }}}
    changed = json.loads(json.dumps(base))
    changed["_note"] = "b"
    changed["gen_regions"]["gen"]["vivado_int"] = {"x0": 9, "x1": 9, "y0": 9, "y1": 9}
    a = fs.cache_slot_spec(fs.normalize_floorplan(base), "gen")
    b = fs.cache_slot_spec(fs.normalize_floorplan(changed), "gen")
    assert a == b


def test_default_boundary_zone_may_sit_outside_region_grid():
    # the single `default` boundary is the device-true corner band;
    # it legitimately hugs/extends past the region's bottom edge, so it is NOT containment-checked.
    fp = {"gen_regions": {"gen": {
        "nextpnr_grid": {"x0": 10, "x1": 20, "y0": 50, "y1": 60},
        "boundary_zone": {"strategy": "manual", "nextpnr_grid": {"x0": 10, "x1": 20, "y0": 48, "y1": 50}},
    }}}
    norm = fs.normalize_floorplan(fp)  # must not raise
    assert norm["regions"]["gen"]["boundary"]["default"]["rect"]["y0"] == 48


def test_boundary_interface_zone_outside_region_is_rejected():
    # Authored multi-edge interface zones ARE still validated against the region.
    fp = {"gen_regions": {"gen": {
        "nextpnr_grid": {"x0": 10, "x1": 20, "y0": 50, "y1": 60},
        "boundary_zone": {"interfaces": {"bus": {"nextpnr_grid": {"x0": 1, "x1": 2, "y0": 50, "y1": 60}}}},
    }}}
    try:
        fs.normalize_floorplan(fp)
    except fs.FloorplanSchemaError as e:
        assert "outside region" in str(e)
    else:
        raise AssertionError("expected outside-region rejection for interface zone")


def test_compound_region_and_interface_rects_are_canonicalized():
    fp = {"gen_regions": {"gen": {
        "nextpnr_grid": {"rects": [
            {"x0": 30, "x1": 35, "y0": 50, "y1": 60},
            {"x0": 10, "x1": 12, "y0": 20, "y1": 40},
        ]},
        "boundary_zone": {"interfaces": {
            "bus": {"rects": [
                {"x0": 34, "x1": 35, "y0": 50, "y1": 51},
                {"x0": 10, "x1": 11, "y0": 20, "y1": 21},
            ]},
        }},
    }}}
    r = fs.normalize_floorplan(fp)["regions"]["gen"]
    assert r["region"]["rects"] == [
        {"x0": 10, "x1": 12, "y0": 20, "y1": 40},
        {"x0": 30, "x1": 35, "y0": 50, "y1": 60},
    ]
    assert r["region"]["grid"] == {"x0": 10, "x1": 35, "y0": 20, "y1": 60}
    assert len(r["boundary"]["interfaces"]["bus"]["rects"]) == 2


def test_compound_rect_overlap_canonicalizes_to_the_union():
    # a region is a SET of possibly-overlapping rects;
    # the canonical form is the union (maximal-slab decomposition), never an error.
    # Deeper equivalence/identity properties live in test_floorplan_union.py.
    fp = {"gen_regions": {"gen": {
        "nextpnr_grid": {"rects": [
            {"x0": 10, "x1": 12, "y0": 20, "y1": 30},
            {"x0": 12, "x1": 14, "y0": 25, "y1": 35},
        ]},
        # manual zone inside the covered area. Known gap: edge-derived interface zones use
        # the BBOX edge, which can fall outside a NON-CONVEX union — the union-aware
        # containment check refuses (correctly). Edge semantics on non-convex regions are open.
        "boundary_zone": {"strategy": "manual", "edge": "right",
                          "nextpnr_grid": {"x0": 13, "x1": 14, "y0": 25, "y1": 35}},
    }}}
    slabs = fs.normalize_floorplan(fp)["regions"]["gen"]["region"]["rects"]
    covered = {(x, y) for r in slabs
               for x in range(r["x0"], r["x1"] + 1) for y in range(r["y0"], r["y1"] + 1)}
    want = {(x, y) for x in range(10, 13) for y in range(20, 31)} |            {(x, y) for x in range(12, 15) for y in range(25, 36)}
    assert covered == want
    # slabs are disjoint (each cell covered exactly once)
    assert sum((r["x1"] - r["x0"] + 1) * (r["y1"] - r["y0"] + 1) for r in slabs) == len(want)


def test_cli_cache_slot_spec_smoke():
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "floorplan.json"
        p.write_text(json.dumps({"gen_regions": {"gen": {
            "nextpnr_grid": {"x0": 10, "x1": 20, "y0": 50, "y1": 60},
            "boundary_zone": {"strategy": "manual", "nextpnr_grid": {"x0": 10, "x1": 11, "y0": 50, "y1": 60}},
        }}}))
        out = os.popen(f"{sys.executable} {SPLIT/'gen'/'floorplan_schema.py'} {p} --partition gen --cache-slot-spec").read()
        assert '"semantics": "pre_place_gen_v1"' in out


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")
