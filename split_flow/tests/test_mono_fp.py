#!/usr/bin/env python3
"""Unit tests for the mono-fp flow's pure logic: the synthesis-script emitter
(mono_fp_synth.compose_script) and the membership/floorplan helpers
(monofp_common). No yosys/nextpnr needed."""
import os
import sys
import unittest

SPLIT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(SPLIT, "mono"))

import monofp_common as mc  # noqa: E402
from mono_fp_synth import compose_script  # noqa: E402

PLAN = {
    "version": 1,
    "top": "t",
    "partitions": [
        {"partition_id": "core0", "instance_path": "cores[0].u_core"},
        {"partition_id": "core1", "instance_path": "cores[1].u_core"},
    ],
}


class TestComposeScript(unittest.TestCase):
    def test_union_groups_all_selects_into_one_submod(self):
        s = compose_script(PLAN, "union", "t", "/share", ["a.sv"], "bdir")
        self.assertIn(
            "submod -name shortshift_gen_union c:cores[0].u_core c:cores[1].u_core", s)
        self.assertIn("setattr -mod -set keep_hierarchy 1 shortshift_gen_union\n", s)
        # exactly one submod: one union island
        self.assertEqual(s.count("submod -name"), 1)

    def test_per_gen_emits_one_submod_per_partition(self):
        s = compose_script(PLAN, "per-gen", "t", "/share", ["a.sv"], "bdir")
        self.assertIn("submod -name shortshift_gen_core0 c:cores[0].u_core", s)
        self.assertIn("submod -name shortshift_gen_core1 c:cores[1].u_core", s)
        self.assertIn(
            "setattr -mod -set keep_hierarchy 1 shortshift_gen_core0 shortshift_gen_core1", s)

    def test_script_orders_the_load_bearing_passes(self):
        s = compose_script(PLAN, "union", "t", "/share", ["a.sv"], "bdir")
        order = [s.index("--keep-hierarchy"), s.index("\nproc"),
                 s.index("memory_collect"), s.index("submod"),
                 s.index("synth_xilinx -flatten"),
                 s.index("setattr -mod -unset keep_hierarchy"),
                 s.rindex("\nflatten"), s.index("write_json")]
        self.assertEqual(order, sorted(order))
        # every select is pinned to exactly one top cell before submod
        self.assertEqual(s.count("select -assert-count 1 c:"), 2)

    def test_top_mismatch_and_bad_scope_are_hard_errors(self):
        with self.assertRaisesRegex(RuntimeError, "top mismatch"):
            compose_script(PLAN, "union", "other_top", "/share", ["a.sv"], "b")
        with self.assertRaisesRegex(RuntimeError, "unknown scope"):
            compose_script(PLAN, "everywhere", "t", "/share", ["a.sv"], "b")
        with self.assertRaisesRegex(RuntimeError, "no design sources"):
            compose_script(PLAN, "union", "t", "/share", [], "b")


class TestPlanValidation(unittest.TestCase):
    def _plan(self, tmp, obj):
        import json
        import tempfile
        p = os.path.join(tmp, "plan.json")
        with open(p, "w") as f:
            json.dump(obj, f)
        return p

    def test_bad_pid_instance_path_and_duplicates_are_refused(self):
        import copy
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            bad_pid = copy.deepcopy(PLAN)
            bad_pid["partitions"][0]["partition_id"] = "core-0"
            with self.assertRaisesRegex(RuntimeError, "partition_id"):
                mc.load_plan(self._plan(tmp, bad_pid))
            wild = copy.deepcopy(PLAN)
            wild["partitions"][0]["instance_path"] = "cores[*].u_core"
            with self.assertRaisesRegex(RuntimeError, "exact elaborated"):
                mc.load_plan(self._plan(tmp, wild))
            dup = copy.deepcopy(PLAN)
            dup["partitions"][1]["partition_id"] = "core0"
            with self.assertRaisesRegex(RuntimeError, "duplicate"):
                mc.load_plan(self._plan(tmp, dup))
            empty = {"version": 1, "partitions": []}
            with self.assertRaisesRegex(RuntimeError, "no partitions"):
                mc.load_plan(self._plan(tmp, empty))

    def test_legacy_select_is_normalized_and_conflicts_are_refused(self):
        import copy
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            legacy = copy.deepcopy(PLAN)
            path = legacy["partitions"][0].pop("instance_path")
            legacy["partitions"][0]["select"] = path
            loaded = mc.load_plan(self._plan(tmp, legacy))
            self.assertEqual(loaded["partitions"][0]["instance_path"], path)

            conflict = copy.deepcopy(PLAN)
            conflict["partitions"][0]["select"] = "some_other_instance"
            with self.assertRaisesRegex(RuntimeError, "disagrees with legacy select"):
                mc.load_plan(self._plan(tmp, conflict))


class TestMembership(unittest.TestCase):
    PREFIXES = {"core0": "shortshift_gen_core0", "core1": "shortshift_gen_core1"}

    def test_public_and_private_flatten_spellings_classify(self):
        # the two spellings yosys's final flatten produces (probed on aes_farm, 0.67)
        self.assertEqual(
            mc.classify_cell("shortshift_gen_core0.some.ff", self.PREFIXES), "core0")
        self.assertEqual(
            mc.classify_cell("$flatten\\shortshift_gen_core1.$abc$1$x", self.PREFIXES),
            "core1")

    def test_glue_and_near_misses_stay_glue(self):
        for name in ("$abc$1$auto$blif", "bufgctrl", "shortshift_gen_core0",
                     "shortshift_gen_core00.x", "$flatten\\other.x"):
            self.assertIsNone(mc.classify_cell(name, self.PREFIXES), name)

    def test_group_prefixes_mirror_the_emitter(self):
        self.assertEqual(mc.group_prefixes(PLAN, "union"), {"union": "shortshift_gen_union"})
        self.assertEqual(mc.group_prefixes(PLAN, "per-gen"), self.PREFIXES)


class TestFloorplanResolution(unittest.TestCase):
    def test_env_wins_then_plan_default_then_hard_error(self):
        env = {"SPLIT_FLOORPLAN_JSON": "/x/fp.json"}
        self.assertEqual(
            mc.resolve_floorplan_path("/p/plan.json", {}, env), "/x/fp.json")
        got = mc.resolve_floorplan_path(
            "/p/plan.json", {"floorplan_json": "baseline.json"}, {})
        self.assertEqual(got, "/p/baseline.json")
        with self.assertRaisesRegex(RuntimeError, "no floorplan"):
            mc.resolve_floorplan_path("/p/plan.json", {}, {})

    def test_region_rects_uses_rect_unions_and_names_missing_pids(self):
        norm = {"regions": {
            "core0": {"region": {"grid": {"x0": 0, "x1": 9, "y0": 0, "y1": 9},
                                 "rects": [{"x0": 0, "x1": 4, "y0": 0, "y1": 9},
                                           {"x0": 5, "x1": 9, "y0": 0, "y1": 4}]}},
            "core1": {"region": {"grid": {"x0": 20, "x1": 29, "y0": 0, "y1": 9}}},
        }}
        rects = mc.region_rects(norm, ["core0", "core1"], "fp.json")
        self.assertEqual(len(rects["core0"]), 2)          # the union, not the bbox
        self.assertEqual(rects["core1"], [{"x0": 20, "x1": 29, "y0": 0, "y1": 9}])
        with self.assertRaisesRegex(RuntimeError, "core2.*has no region"):
            mc.region_rects(norm, ["core2"], "fp.json")


if __name__ == "__main__":
    unittest.main()
