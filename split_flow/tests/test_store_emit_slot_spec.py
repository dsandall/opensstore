#!/usr/bin/env python3
"""Contract test: floorplan_schema.py `emit-slot-spec`.

The Rust spec hashes the EXACT bytes this subcommand emits (digest composition rule), so the
output must be (a) byte-stable across invocations and (b) produced by the SAME normalization as
cache_slot_spec_from_file. Pure Python — always runs, no sstore/docker needed."""
import atexit
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

SPLIT = Path(__file__).resolve().parents[1]
REPO = Path(__file__).resolve().parents[2]
SCHEMA = SPLIT / "gen" / "floorplan_schema.py"
sys.path.insert(0, str(SPLIT / "gen"))
import floorplan_schema as fps  # noqa: E402

PLAN = "split_flow.n2.json"
# the plan is a generator output, so build it in a scratch copy of the example
AES = Path(tempfile.mkdtemp(prefix="emit-slot-spec-")) / "aes_farm"
shutil.copytree(REPO / "examples" / "aes_farm", AES,
                ignore=shutil.ignore_patterns("build", ".sstore", "__pycache__"))
atexit.register(shutil.rmtree, AES.parent, ignore_errors=True)
subprocess.run([sys.executable, "aes_farm_gen.py", "--n", "2"], cwd=str(AES),
               capture_output=True, check=True)


def _emit(pid):
    # run from the example dir, as the real key resolves the floorplan
    return subprocess.run(
        [sys.executable, str(SCHEMA), "emit-slot-spec",
         "--floorplan", "baseline.json", "--partition", pid, "--plan", PLAN],
        cwd=str(AES), capture_output=True, text=True, check=True).stdout


def test_emit_slot_spec_is_byte_stable():
    a = _emit("core0")
    b = _emit("core0")
    assert a == b, "emit-slot-spec must be byte-identical across invocations (it is a digest input)"
    # compact + sorted: no spaces after separators, keys sorted
    assert ", " not in a and '": ' not in a, "must be compact (no whitespace separators)"


def test_emit_slot_spec_matches_cache_slot_normalization_path():
    # the CLI must reuse cache_slot_spec_from_file, not a second normalizer.
    emitted = json.loads(_emit("core0"))
    plan = json.load(open(AES / PLAN))
    ep = fps.expected_ports_by_partition_from_plan(plan).get("core0")
    direct = fps.cache_slot_spec_from_file(str(AES / "baseline.json"), "core0", expected_ports=ep)
    assert emitted == direct, "emit-slot-spec must not fork slot normalization from cache_slot_spec_from_file"


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")


def test_batch_all_matches_single_mode_bytes():
    """E: `--all` emits {pid: <single-mode text>} in ONE spawn. The map VALUES must
    byte-equal the single-partition stdout for every plan partition — they are the slot
    digest input, and the batch is only a transport, never a re-serialization."""
    batch = json.loads(subprocess.run(
        [sys.executable, str(SCHEMA), "emit-slot-spec",
         "--floorplan", "baseline.json", "--all", "--plan", PLAN],
        cwd=str(AES), capture_output=True, text=True, check=True).stdout)
    plan_pids = [p["partition_id"]
                 for p in json.loads((AES / PLAN).read_text())["partitions"]]
    assert sorted(batch) == sorted(plan_pids), (sorted(batch), sorted(plan_pids))
    for pid in plan_pids:
        assert batch[pid] == _emit(pid), f"batch text != single-mode bytes for {pid}"
    print(f"PASS batch==single for {len(plan_pids)} partition(s) (aes_farm)")
