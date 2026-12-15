#!/usr/bin/env python3
"""Materialize only the N-specific plan, floorplan, and RTL config header."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
PORTS = [
    {"name": "clk", "role": "clock", "direction": "input", "width": 1},
    {"name": "in_word", "role": "capture", "direction": "input", "width": 32},
    {"name": "in_we", "role": "capture", "direction": "input", "width": 1},
    {"name": "out_word", "role": "launch", "direction": "output", "width": 32},
    {"name": "out_we", "role": "launch", "direction": "output", "width": 1},
]


def gy(clb_y: int) -> int:
    return 155 - clb_y


def region(cx0: int, cx1: int, cy0: int, cy1: int, edge: str) -> dict:
    def gx(cx: int) -> int:
        return round(10 + (cx - 2) * 94 / 39)
    return {
        "nextpnr_grid": {"x0": gx(cx0), "x1": gx(cx1), "y1": gy(cy0)},
        "vivado_clb": {"x0": cx0, "x1": cx1, "y0": cy0, "y1": cy1},
        "vivado_int": {"x0": cx0, "x1": cx1, "y0": cy0, "y1": cy1},
        "boundary_zone": {
            "strategy": "manual", "edge": edge, "width_cols": 6,
            "nextpnr_grid": {"x0": gx(cx0), "x1": gx(cx1), "y0": gy(cy1), "y1": gy(cy0)},
            "vivado_clb": {"x0": cx0, "x1": cx1, "y0": cy0, "y1": cy1},
        },
    }


def floorplan_blocks(n: int) -> dict:
    columns = ((2, 11), (19, 41))
    band_height, gap = 70, 3
    rows = (150 + gap) // (band_height + gap)
    if n < 1 or n > rows * len(columns):
        raise SystemExit(f"[aes_farm] N must be in 1..{rows * len(columns)}")
    blocks = {}
    for i in range(n):
        column, row = i % len(columns), i // len(columns)
        cx0, cx1 = columns[column]
        cy0 = row * (band_height + gap)
        blocks[f"core{i}"] = region(
            cx0, cx1, cy0, cy0 + band_height - 1,
            "right" if column == 0 else "left",
        )
    return blocks


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--n", type=int, default=2)
    n = parser.parse_args().n
    blocks = floorplan_blocks(n)
    config = f"n{n}"
    plan_name = f"split_flow.{config}.json"
    plan = {
        "version": 1, "top": "aes_farm_top",
        "design_sources": ["aes_farm_top.sv", "aes_core_gen.v"],
        "rest_sources": ["aes_farm_top.sv"], "xdc": "basys3.xdc",
        "floorplan_json": f"floorplans/auto-{config}.json", "part": "xc7a50tcpg236-1",
        "clock_ports": ["clk", "clock"], "reset_ports": ["rst", "reset"],
        "partitions": [
            {"partition_id": f"core{i}", "select": f"cores[{i}].u_core",
             "module": "aes_core_gen", "source": "aes_core_gen.v",
             "wrapper_top": f"core{i}_wrapper", "expected_ports": PORTS}
            for i in range(n)
        ],
    }
    floorplan = {"version": 1, "_expect": "pass",
                 "_note": f"aes_farm N={n} parameterized generate-loop profile",
                 "gen_regions": blocks}
    (HERE / "aes_farm_config.svh").write_text(f"`define AES_FARM_N {n}\n")
    (HERE / plan_name).write_text(json.dumps(plan, indent=2) + "\n")
    (HERE / "floorplans").mkdir(exist_ok=True)
    (HERE / "floorplans" / f"auto-{config}.json").write_text(json.dumps(floorplan, indent=2) + "\n")
    (HERE / "aes_farm_config.json").write_text(
        json.dumps({"config": config, "n": n, "plan": plan_name, "test": "jc-aes-kat"}, indent=2) + "\n"
    )
    print(f"[aes_farm] materialized N={n}")


if __name__ == "__main__":
    main()
