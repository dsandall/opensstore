#!/usr/bin/env python3
"""Contract: sstore-bind's bind_stats.json keeps the live collector-facing schema.

The collectors (collect_axis_matrix / floorplan_sweep / gen_once_collect / crossflow) and
results_store parse bind_stats.json. Validates the most recent two_gen_pipeline bind_stats;
SKIPs when no build exists."""
import json
import os
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
STATS = REPO / "examples" / "gen_pipeline" / "build" / "opensstore-bind" / "bind_stats.json"

# Always-present live fields; optional mode fields are listed separately.
REQUIRED = {
    "top": str, "partitions": list, "steps": dict, "toolchain": dict, "obit": dict,
    "glue_cached": bool, "frozen_import": bool, "total_s": (int, float),
    # nullable: fmax_mhz / cells_locked / lock_mode may be None on some paths
}
REQUIRED_STEPS = {"dump", "gen_sources", "combine", "nextpnr", "bitgen"}
REQUIRED_TOOLCHAIN = {"chipdb", "chipdb_sha256", "opensstore_image", "opensstore_image_id",
                      "nextpnr"}
NULLABLE = {"fmax_mhz", "cells_locked", "lock_mode"}


def main():
    if not STATS.exists():
        print(f"SKIP test_store_bind_stats_schema: {STATS} absent (no bind built here)")
        return 0
    d = json.load(open(STATS))
    if d.get("engine") != "sstore":
        print("SKIP test_store_bind_stats_schema: live artifact predates the sstore bind engine")
        return 0
    for k, t in REQUIRED.items():
        assert k in d, f"missing required field {k}"
        assert isinstance(d[k], t), f"{k}: {type(d[k])} != {t}"
    for k in NULLABLE:
        assert k in d, f"missing (nullable) field {k}"
    # a FAILED bind is legitimate data and stops mid-pipeline: steps after
    # the failing stage are absent by construction — require completeness only of
    # completed solves (the live slot holds whatever ran last, failures included)
    if d.get("status") == "complete":
        missing_steps = REQUIRED_STEPS - set(d["steps"])
        assert not missing_steps, f"steps missing {missing_steps}"
    missing_tc = REQUIRED_TOOLCHAIN - set(d["toolchain"])
    assert not missing_tc, f"toolchain missing {missing_tc}"
    nx = d["toolchain"]["nextpnr"]
    assert nx.get("mode") in ("host", "image")
    if nx["mode"] == "host":
        assert "bin" in nx and "sha256" in nx
    for pid, ob in d["obit"].items():
        assert "content_address" in ob and "members" in ob, pid
    # per-example export sanity: reuse flag present on the default path
    if d.get("reuse_routing") is not None:
        assert d["reuse_routing"] is True
    print(f"PASS 1 test (bind_stats superset ok; engine={d.get('engine', 'bind_build.py')})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
