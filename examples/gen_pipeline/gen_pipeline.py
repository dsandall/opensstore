#!/usr/bin/env python3
"""Materialize only the N-specific pipeline plan, floorplan, and config header."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
CLOCK = {"name": "clk", "role": "clock", "direction": "input", "width": 1}


def ports(kind: str) -> list[dict]:
    if kind == "head":
        return [CLOCK,
                {"name": "data_out", "role": "launch", "direction": "output", "width": 8},
                {"name": "gate_out", "role": "launch", "direction": "output", "width": 1}]
    if kind == "tail":
        return [CLOCK,
                {"name": "data_in", "role": "capture", "direction": "input", "width": 8},
                {"name": "gate_in", "role": "capture", "direction": "input", "width": 1},
                {"name": "data_out", "role": "launch", "direction": "output", "width": 8},
                {"name": "beacon", "role": "launch", "direction": "output", "width": 1}]
    return [CLOCK,
            {"name": "data_in", "role": "capture", "direction": "input", "width": 8},
            {"name": "gate_in", "role": "capture", "direction": "input", "width": 1},
            {"name": "data_out", "role": "launch", "direction": "output", "width": 8},
            {"name": "gate_out", "role": "launch", "direction": "output", "width": 1}]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--n", type=int, default=3)
    n = parser.parse_args().n
    if n not in (2, 3):
        raise SystemExit("[gen_pipeline] authored floorplans exist for N=2 or N=3")
    parts = [{"partition_id": "stage0", "select": "u_head", "module": "pipeline_head",
              "source": "pipeline_head.v", "wrapper_top": "stage0_wrapper",
              "expected_ports": ports("head")}]
    for i in range(1, n - 1):
        parts.append({"partition_id": f"stage{i}", "select": f"relays[{i}].u_relay",
                      "module": "pipeline_relay", "source": "pipeline_relay.v",
                      "wrapper_top": f"stage{i}_wrapper", "expected_ports": ports("relay")})
    parts.append({"partition_id": f"stage{n-1}", "select": "u_tail", "module": "pipeline_tail",
                  "source": "pipeline_tail.v", "wrapper_top": f"stage{n-1}_wrapper",
                  "expected_ports": ports("tail")})
    plan = {"version": 1, "top": "gen_pipeline_top",
            "design_sources": ["gen_pipeline_top.sv", "pipeline_head.v", "pipeline_relay.v", "pipeline_tail.v"],
            "rest_sources": ["gen_pipeline_top.sv"], "xdc": "basys3.xdc",
            "floorplan_json": f"floorplans/auto-n{n}.json", "part": "xc7a50tcpg236-1",
            "clock_ports": ["clk", "clock"], "reset_ports": ["rst", "reset"],
            "partitions": parts}
    fp = json.loads((HERE / "floorplans" / f"n{n}.json").read_text())
    fp["gen_regions"] = {f"stage{i}": fp["gen_regions"][f"stage{i}"] for i in range(n)}
    (HERE / "gen_pipeline_config.svh").write_text(f"`define GEN_PIPELINE_N {n}\n")
    (HERE / f"split_flow.n{n}.json").write_text(json.dumps(plan, indent=2) + "\n")
    (HERE / "floorplans" / f"auto-n{n}.json").write_text(json.dumps(fp, indent=2) + "\n")
    (HERE / "gen_pipeline_config.json").write_text(json.dumps({"config": f"n{n}", "n": n}, indent=2) + "\n")
    print(f"[gen_pipeline] materialized N={n}")


if __name__ == "__main__":
    main()
