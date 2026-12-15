#!/usr/bin/env python3
"""Emit plans and deliberately simple authored floorplans for stress examples."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

CLOCK = {"name": "clk", "role": "clock", "direction": "input", "width": 1}
RESET = {"name": "rst", "role": "reset", "direction": "input", "width": 1}


def port(name: str, role: str, direction: str, width: int, iface: str | None = None) -> dict:
    value = {"name": name, "role": role, "direction": direction, "width": width}
    if iface:
        value["iface"] = iface
    return value


def grid_floorplan(
    ids: list[str], columns: int, positions: list[tuple[int, int]] | None = None
) -> dict:
    positions = positions or [(i % columns, i // columns) for i in range(len(ids))]
    if len(positions) != len(ids):
        raise ValueError("grid positions must match partition count")
    rows = max(row for _, row in positions) + 1
    width = 94 // columns
    height = 140 // rows
    regions = {}
    for partition_id, (column, row) in zip(ids, positions):
        x0 = 10 + column * width
        x1 = 103 if column == columns - 1 else x0 + width - 2
        y0 = 8 + row * height
        y1 = 154 if row == rows - 1 else y0 + height - 3
        regions[partition_id] = {
            "nextpnr_grid": {"x0": x0, "x1": x1, "y0": y0, "y1": y1},
            # The narrowest fanout regions still need room for 64-72 boundary
            # FFs. Keep the zone local to one edge, but make anchor capacity a
            # property of the stress case rather than an accidental bottleneck.
            "boundary_zone": {"strategy": "manual", "edge": "top",
                              "nextpnr_grid": {"x0": x0, "x1": x1, "y0": y0, "y1": min(y0 + 40, y1)}},
        }
    return {"version": 1, "_expect": "stress", "gen_regions": regions}


def multi_edge_floorplan() -> dict:
    regions = {}
    for i in range(4):
        column, row = i % 2, i // 2
        x0, x1 = (10, 52) if column == 0 else (58, 103)
        y0, y1 = (8, 78) if row == 0 else (85, 154)
        interfaces = {
            "north": {"rects": [{"x0": x0 + 6, "x1": x1 - 6, "y0": y0, "y1": y0 + 5}]},
            "south": {"rects": [{"x0": x0 + 6, "x1": x1 - 6, "y0": y1 - 5, "y1": y1}]},
            "west": {"rects": [{"x0": x0, "x1": x0 + 5, "y0": y0 + 6, "y1": y1 - 6}]},
            "east": {"rects": [{"x0": x1 - 5, "x1": x1, "y0": y0 + 6, "y1": y1 - 6}]},
        }
        regions[f"node{i}"] = {
            "nextpnr_grid": {"x0": x0, "x1": x1, "y0": y0, "y1": y1},
            "boundary_zone": {"interfaces": interfaces, "default": interfaces["north"]},
        }
    return {"version": 1, "_expect": "stress", "gen_regions": regions}


def base(top: str, sources: list[str], partitions: list[dict]) -> dict:
    return {"version": 1, "top": top, "design_sources": sources,
            "rest_sources": [sources[0]], "xdc": "../basys3.gen_hub.xdc",
            "floorplan_json": "floorplan.json", "part": "xc7a50tcpg236-1",
            "clock_ports": ["clk", "clock"], "reset_ports": ["rst", "reset"],
            "partitions": partitions}


def fanout() -> tuple[dict, dict]:
    partitions = [{"partition_id": "source", "select": "u_source", "module": "fanout_source",
                   "source": "fanout_source.sv", "wrapper_top": "source_wrapper",
                   "expected_ports": [CLOCK, port("data_out", "launch", "output", 64)]}]
    partitions += [{"partition_id": f"sink{i}", "select": f"sinks[{i}].u_sink",
                    "module": "fanout_sink", "source": "fanout_sink.sv",
                    "wrapper_top": f"sink{i}_wrapper",
                    "expected_ports": [CLOCK, port("data_in", "capture", "input", 64),
                                       port("echo", "launch", "output", 8)]}
                   for i in range(12)]
    plan = base("stress_fanout_top", ["stress_fanout_top.sv", "fanout_source.sv", "fanout_sink.sv"], partitions)
    # The lower half of column 2 is a hard-resource band with no SLICE sites on
    # xc7a50t. Use the otherwise empty final cell in the partial second row.
    positions = [(i, 0) for i in range(7)] + [
        (0, 1), (1, 1), (6, 1), (3, 1), (4, 1), (5, 1)
    ]
    return plan, grid_floorplan(
        [p["partition_id"] for p in partitions], 7, positions=positions
    )


def ring() -> tuple[dict, dict]:
    ports = [CLOCK, port("data_in", "capture", "input", 16), port("data_out", "launch", "output", 16)]
    partitions = [{"partition_id": f"node{i}", "select": f"nodes[{i}].u_node", "module": "ring_node",
                   "source": "ring_node.sv", "wrapper_top": f"node{i}_wrapper", "expected_ports": ports,
                   "params": {"ID": i}}
                  for i in range(8)]
    return base("stress_feedback_top", ["stress_feedback_top.sv", "ring_node.sv"], partitions), \
        grid_floorplan([p["partition_id"] for p in partitions], 4)


def multiclock() -> tuple[dict, dict]:
    partitions = []
    for i, seed in enumerate((1, 3, 7)):  # stress_multiclock_top.sv's SEED per source
        partitions.append({"partition_id": f"source{i}", "select": f"u_source{i}",
                           "module": "clock_source", "source": "clock_source.sv",
                           "params": {"SEED": seed},
                           "wrapper_top": f"source{i}_wrapper",
                           "expected_ports": [CLOCK, RESET,
                                              port("data_out", "launch", "output", 16)]})
        partitions.append({"partition_id": f"sink{i}", "select": f"u_sink{i}",
                           "module": "cdc_sink", "source": "cdc_sink.sv",
                           "wrapper_top": f"sink{i}_wrapper",
                           "expected_ports": [CLOCK, RESET,
                                              port("data_in", "capture", "input", 16),
                                              port("data_out", "launch", "output", 16)]})
    plan = base("stress_multiclock_top",
                ["stress_multiclock_top.sv", "clock_source.sv", "cdc_sink.sv"], partitions)
    return plan, grid_floorplan([p["partition_id"] for p in partitions], 3)


def multi_edge() -> tuple[dict, dict]:
    ports = [CLOCK]
    for iface in ("north", "east", "south", "west"):
        ports += [port(f"{iface}_in", "capture", "input", 8, iface),
                  port(f"{iface}_out", "launch", "output", 8, iface)]
    partitions = [{"partition_id": f"node{i}", "select": f"nodes[{i}].u_node", "module": "mesh_node",
                   "source": "mesh_node.sv", "wrapper_top": f"node{i}_wrapper", "expected_ports": ports,
                   "params": {"ID": i}}
                  for i in range(4)]
    return base("stress_multi_edge_top", ["stress_multi_edge_top.sv", "mesh_node.sv"], partitions), \
        multi_edge_floorplan()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("kind", choices=("fanout", "feedback", "multiclock", "multi-edge"))
    args = parser.parse_args()
    plan, floorplan = {"fanout": fanout, "feedback": ring, "multiclock": multiclock,
                       "multi-edge": multi_edge}[args.kind]()
    Path("floorplans").mkdir(exist_ok=True)
    plan["floorplan_json"] = "floorplans/auto.json"
    Path("split_flow.json").write_text(json.dumps(plan, indent=2) + "\n")
    Path("floorplans/auto.json").write_text(json.dumps(floorplan, indent=2) + "\n")
    print(f"[stress-plan] materialized {args.kind}: {len(plan['partitions'])} partitions")


if __name__ == "__main__":
    main()
