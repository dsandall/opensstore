import json
import subprocess
import sys
from pathlib import Path


HERE = Path(__file__).resolve().parents[1]
FREEZE = HERE / "bind" / "freeze_gen.py"


def test_fresh_capture_bits_do_not_reuse_stripped_io_net_ids(tmp_path):
    """Placement-only constant folding must not lower the fresh-bit watermark.

    The stripped reset IBUF output intentionally owns the largest source bit while no
    surviving cell consumes it.  A cell-only scan would allocate the capture port onto
    that bit, causing native import to alias reset to an outside-design signal.
    """
    routed = {
        "modules": {
            "top": {
                "ports": {"rst": {"direction": "input", "bits": [1]}},
                "cells": {
                    "$iopadmap$top.rst$intcell$IBUF": {
                        "type": "IBUF",
                        "port_directions": {"I": "input", "O": "output"},
                        "connections": {"I": [1], "O": [1000]},
                        "attributes": {},
                    },
                    "logic": {
                        "type": "SLICE_LUTX",
                        "port_directions": {"A1": "input", "O": "output"},
                        "connections": {"A1": [10], "O": [20]},
                        "attributes": {"NEXTPNR_BEL": "SLICE_X0Y0/A6LUT"},
                    },
                },
                "netnames": {
                    "data_in": {"bits": [10], "attributes": {}},
                    "data_out": {"bits": [20], "attributes": {}},
                    "unused_rst": {"bits": [1000], "attributes": {}},
                },
            }
        }
    }
    plan = {
        "partitions": [{
            "partition_id": "core",
            "expected_ports": [
                {"name": "data_in", "role": "capture"},
                {"name": "data_out", "role": "launch"},
            ],
        }]
    }
    routed_path = tmp_path / "routed.json"
    plan_path = tmp_path / "plan.json"
    out_path = tmp_path / "frozen.json"
    routed_path.write_text(json.dumps(routed))
    plan_path.write_text(json.dumps(plan))

    subprocess.run(
        [sys.executable, str(FREEZE), "--routed", str(routed_path), "--plan",
         str(plan_path), "--partition", "core", "--out", str(out_path)],
        check=True,
    )

    module = next(iter(json.loads(out_path.read_text())["modules"].values()))
    assert module["ports"]["rst"]["bits"] == [1000]
    assert module["ports"]["data_in_i"]["bits"] == [1001]
