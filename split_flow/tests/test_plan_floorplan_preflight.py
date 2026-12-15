#!/usr/bin/env python3
"""Preflight contract: a plan whose partitions exceed the floorplan's
gen_regions must refuse INSTANTLY at plan load — before any spec/arch work, and
therefore before any gen pays P&R. Legacy single-region floorplans cover any
partition and must not trigger it. Hermetic: the mismatch fires before the arch
key needs nextpnr/chipdb, so no tools are required."""
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

SPLIT = pathlib.Path(__file__).resolve().parents[1]
REPO = pathlib.Path(__file__).resolve().parents[2]
SSTORE = os.environ.get("SSTORE_BIN", str(SPLIT.parent / "target" / "release" / "sstore"))

RUNTIME_TOML = str(pathlib.Path(tempfile.gettempdir()) / f"preflight-rt-{os.getpid()}.toml")
open(RUNTIME_TOML, "w").write(f"""[execution]
workspace = "{REPO}"
[tools.yosys]
backend = "container"
image = "opensstore:debian-trixie"
[tools.fasm2frames]
backend = "container"
[tools.xc7frames2bit]
backend = "container"
[tools.nextpnr]
backend = "native"
binary = "{REPO}/nextpnr-xilinx/build/nextpnr-xilinx"
[data]
chipdb = "{REPO}/build/chipdb"
prjxray_db = "{REPO}/nextpnr-xilinx/xilinx/external/prjxray-db"
""")

PLAN = {"partitions": [
    {"partition_id": "core0", "module": "core0", "source": "src.v"},
    {"partition_id": "core1", "module": "core1", "source": "src.v"},
]}
REGION = {"nextpnr_grid": {"x0": 10, "x1": 20, "y0": 10, "y1": 20},
          "boundary_zone": {"strategy": "manual", "edge": "left",
                            "nextpnr_grid": {"x0": 10, "x1": 12, "y0": 10, "y1": 20}}}


def _spec(d):
    return subprocess.run(
        [SSTORE, "--runtime-config", RUNTIME_TOML, "spec", "--plan", "plan.json",
         "--floorplan", "floorplan.json", "--part", "xc7a50tcpg236-1"],
        cwd=str(d), capture_output=True, text=True)


def _fixture(tag, floorplan):
    d = REPO / "build" / f"preflight-test-{os.getpid()}-{tag}"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    (d / "plan.json").write_text(json.dumps(PLAN))
    (d / "floorplan.json").write_text(json.dumps(floorplan))
    (d / "src.v").write_text("module core0(); endmodule\nmodule core1(); endmodule\n")
    return d


def test_uncovered_partition_refuses_instantly_naming_both_sides():
    d = _fixture("mismatch", {"version": 1, "gen_regions": {"core0": REGION}})
    r = _spec(d)
    assert r.returncode != 0, "a plan partition without a floorplan region must refuse"
    msg = r.stdout + r.stderr
    assert "plan/floorplan mismatch" in msg and "core1" in msg and "core0" in msg, msg
    shutil.rmtree(d)


def test_covered_and_legacy_floorplans_do_not_trigger():
    covered = _fixture("covered", {"version": 1, "gen_regions": {"core0": REGION, "core1": REGION}})
    legacy = _fixture("legacy", {"version": 1, "gen_master_region": REGION})
    for d in (covered, legacy):
        msg = "".join(filter(None, [(_r := _spec(d)).stdout, _r.stderr]))
        # spec may still fail later for env reasons (chipdb/nextpnr absent) — the
        # contract here is only that the PREFLIGHT does not fire.
        assert "plan/floorplan mismatch" not in msg, msg
        shutil.rmtree(d)


def main():
    if not os.path.exists(SSTORE):
        print(f"SKIP test_plan_floorplan_preflight: sstore not built ({SSTORE})")
        return 0
    for fn in (test_uncovered_partition_refuses_instantly_naming_both_sides,
               test_covered_and_legacy_floorplans_do_not_trigger):
        fn()
        print(f"  ok  {fn.__name__}")
    print("PASS test_plan_floorplan_preflight")
    return 0


if __name__ == "__main__":
    sys.exit(main())
