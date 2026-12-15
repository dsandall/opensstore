#!/usr/bin/env python3
"""Millisecond tests for module_gen_frontend's generated Make/wrapper contracts."""
import json
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import module_gen_frontend as mgf  # noqa: E402


def _plan_file(td, extra=None):
    plan = {
        "version": 1,
        "top": "top",
        "design_sources": ["top.v", "gen.v"],
        "xdc": "basys3.xdc",
        "part": "xc7a50tcpg236-1",
        "floorplan_json": "floorplan.json",
        "build": {"gen_build_dir_template": "build/opensstore-{partition_id}"},
        "partitions": [{
            "partition_id": "genA",
            "module": "gen_mod",
            "source": "gen.v helper.v",
            "instance_path": "u_gen",
            "wrapper_top": "genA_wrapper",
            "expected_ports": [],
        }],
    }
    if extra:
        plan.update(extra)
    p = Path(td) / "split_flow.json"
    p.write_text(json.dumps(plan))
    return p


def test_render_gen_wrapper_marks_boundary_regs_and_roles():
    part = {
        "partition_id": "genA",
        "module": "gen_mod",
        "wrapper_top": "genA_wrapper",
        "ports": [
            {"name": "clk", "direction": "input", "role": "clock", "width": 1},
            {"name": "rst", "direction": "input", "role": "reset", "width": 1},
            {"name": "din", "direction": "input", "role": "capture", "width": 2, "iface": "inbus"},
            {"name": "dout", "direction": "output", "role": "launch", "width": 1},
        ],
    }
    text = mgf.render_gen_wrapper(part)
    assert "module genA_wrapper" in text
    assert 'BOUNDARY_ROLE = "capture", BOUNDARY_IFACE = "inbus"' in text
    assert 'BOUNDARY_ROLE = "launch"' in text
    assert "gen_mod u_gen" in text
    assert ".din (din)" in text
    assert ".dout(dout)" in text


def test_single_capture_bit_does_not_index_a_scalar():
    part = {
        "partition_id": "onebit",
        "module": "leaf",
        "wrapper_top": "onebit_wrapper",
        "ports": [
            {"name": "clk", "direction": "input", "role": "clock", "width": 1},
            {"name": "ready", "direction": "input", "role": "capture", "width": 1},
            {"name": "valid", "direction": "output", "role": "launch", "width": 1},
        ],
    }
    text = mgf.render_gen_wrapper(part)
    assert "reg capture_stim;" in text
    assert "assign ready = ~capture_stim;" in text
    assert "capture_stim[0]" not in text


def test_slang_generate_selector_preserves_specialized_module_and_builds_glue():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        plan = {
            "version": 1,
            "top": "top",
            "design_sources": ["design.sv"],
            "floorplan": {"gen_regions": {"core0": {"slr": 0}}},
            "partitions": [{
                "partition_id": "core0",
                "select": "cores[0].core_instance",
                "module": "core",
                "wrapper_top": "core0_wrapper",
                "expected_ports": [
                    {"name": "clk", "direction": "input", "role": "clock", "width": 1},
                    {"name": "din", "direction": "input", "role": "capture", "width": 2},
                    {"name": "dout", "direction": "output", "role": "launch", "width": 1},
                ],
            }],
        }
        plan_path = td / "split_flow.json"
        plan_path.write_text(json.dumps(plan))
        netlist = {
            "creator": "slang probe",
            "modules": {
                "core$top.cores[0].core_instance": {
                    "attributes": {},
                    "ports": {
                        "clk": {"direction": "input", "bits": [2]},
                        "din": {"direction": "input", "bits": [3, 4]},
                        "dout": {"direction": "output", "bits": [5]},
                    },
                    "cells": {},
                    "netnames": {
                        "clk": {"bits": [2], "attributes": {}},
                        "din": {"bits": [3, 4], "attributes": {}},
                        "dout": {"bits": [5], "attributes": {}},
                    },
                },
                "top": {
                    "attributes": {"top": "1"},
                    "ports": {},
                    "cells": {
                        "cores[0].core_instance": {
                            "type": "core$top.cores[0].core_instance",
                            "parameters": {"INDEX": "0"},
                            "attributes": {"hdlname": "cores[0] core_instance"},
                            "port_directions": {
                                "clk": "input", "din": "input", "dout": "output"
                            },
                            "connections": {"clk": [2], "din": [3, 4], "dout": [5]},
                        }
                    },
                    "netnames": {},
                },
            },
        }
        netlist_path = td / "slang.json"
        netlist_path.write_text(json.dumps(netlist))
        resolved_path = td / "module_gen_frontend.resolved.json"

        resolved = mgf.validate_plan(plan_path, netlist_path, resolved_path)
        part = resolved["partitions"][0]
        assert resolved["frontend"] == "slang"
        assert part["module"] == "core$top.cores[0].core_instance"
        assert part["owner_module"] == "top"
        assert part["cell_name"] == "cores[0].core_instance"

        impl = json.loads((td / "module_gen_frontend.impl.core0.json").read_text())
        assert list(impl["modules"]) == ["core$top.cores[0].core_instance"]

        glue = json.loads((td / "module_gen_frontend.glue.json").read_text())
        cell = glue["modules"]["top"]["cells"]["cores[0].core_instance"]
        assert cell["type"] == "core0_wrapper"
        assert cell["connections"] == {
            "clk": [2], "din_i": [3, 4], "dout": [5], "rst": ["0"]
        }
        assert "core0_wrapper" in glue["modules"]
        assert "core$top.cores[0].core_instance" not in glue["modules"]
        assert glue["modules"]["core0_wrapper"]["attributes"]["blackbox"]


_FENCE = Path(__file__).parent / "fixtures" / "param_fence"


def _fence_modules(name):
    return json.loads((_FENCE / f"{name}.json").read_text())["modules"]


def _fence_fails(pid, instance, standalone, declared):
    try:
        mgf._parameter_fence(pid, _fence_modules("top_two"), instance, "g",
                             _FENCE / f"{standalone}.json", declared)
    except SystemExit:
        return True
    return False


def test_parameter_fence_passes_default_instance():
    assert not _fence_fails("gB", "g$top_two.u1", "g", {})


def test_parameter_fence_rejects_undeclared_override():
    assert _fence_fails("gA", "g$top_two.u0", "g", {})


def test_parameter_fence_passes_declared_override():
    assert not _fence_fails("gA", "g$top_two.u0", "g3", {"SEED": 3})
    assert _fence_fails("gB", "g$top_two.u1", "g3", {"SEED": 3})


def test_netlist_signature_ignores_names_and_auto_counters():
    def design(counter, net):
        return {
            "m": {"ports": {"a": {"direction": "input", "bits": [net]}},
                  "cells": {f"$auto$opt.cc:1:x${counter}": {
                      "type": "$not",
                      "parameters": {"MEMID": f"$auto$proc_rom.cc:155:do_switch${counter}"},
                      "attributes": {"src": f"x.v:{counter}"},
                      "connections": {"A": [net], "Y": [net + 1]}}}},
        }
    assert mgf._netlist_signature(design(1, 2), "m") == mgf._netlist_signature(design(9, 40), "m")


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")
