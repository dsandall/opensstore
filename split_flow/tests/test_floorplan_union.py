#!/usr/bin/env python3
"""Contract: a floorplan region is a SET of possibly-overlapping rectangles; the
canonical form is its UNION (maximal-horizontal-slab decomposition).
Twin of the rust union_slabs test — the fixtures are identical by construction."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "gen"))
import floorplan_schema as fs


def r(x0, x1, y0, y1):
    return {"x0": x0, "x1": x1, "y0": y0, "y1": y1}


def main():
    # overlapping decompositions of one L-shape canonicalize identically
    a = fs._union_slabs([r(0, 9, 0, 4), r(0, 4, 3, 9)])
    b = fs._union_slabs([r(0, 4, 0, 9), r(2, 9, 0, 4)])
    assert a == b == [r(0, 9, 0, 4), r(0, 4, 5, 9)], (a, b)
    # single rect round-trips byte-identically (simple regions keep content keys)
    assert fs._union_slabs([r(3, 7, 1, 5)]) == [r(3, 7, 1, 5)]
    # edge-adjacency merges; disjoint arms stay separate
    assert fs._union_slabs([r(0, 4, 0, 9), r(5, 9, 0, 9)]) == [r(0, 9, 0, 9)]
    assert fs._union_slabs([r(0, 2, 0, 2), r(8, 9, 8, 9)]) == [r(0, 2, 0, 2), r(8, 9, 8, 9)]
    # normalize_floorplan accepts overlapping authored rects (formerly a hard error)
    fp = {"version": 1, "gen_regions": {"g": {
        "nextpnr_grid": {"rects": [r(0, 9, 0, 4), r(0, 4, 3, 9)]},
        "boundary_zone": {"strategy": "manual", "edge": "right",
                          "nextpnr_grid": r(8, 9, 0, 4)}}}}
    n = fs.normalize_floorplan(fp)
    assert n["regions"]["g"]["region"]["rects"] == [r(0, 9, 0, 4), r(0, 4, 5, 9)]
    print("PASS 1 test (rect-set union canonicalization)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
