#!/usr/bin/env python3
"""Every git-tracked floorplan JSON must normalize.

The cheap no-nextpnr gate over the real corpus: any authored floorplan the repo
ships must be accepted by floorplan_schema.normalize_floorplan_file. A file this
test skips is listed in SKIP_SUFFIXES with the reason — never silently.
"""
import subprocess
import sys
from pathlib import Path

SPLIT = Path(__file__).resolve().parents[1]
ROOT = SPLIT.parent
sys.path.insert(0, str(SPLIT / "gen"))
import floorplan_schema as fs  # noqa: E402

# Not authored floorplans: sweep OUTPUT records live next to the variants.
SKIP_SUFFIXES = ("sweep_results.json",)


def test_every_tracked_floorplan_normalizes():
    tracked = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files",
         "examples/*floorplan*.json", "examples/*/floorplans/*.json",
         "tests/corpus/*/floorplans/*.json"],
        check=True, capture_output=True, text=True).stdout.splitlines()
    files = [f for f in tracked if not f.endswith(SKIP_SUFFIXES)]
    assert files, "found no tracked floorplans — the ls-files globs are broken"
    failures = []
    for f in files:
        try:
            fs.normalize_floorplan_file(ROOT / f)
        except Exception as e:  # noqa: BLE001 — report every offender, not the first
            failures.append((f, f"{type(e).__name__}: {e}"))
    print(f"  checked {len(files)} floorplans ({len(tracked) - len(files)} skipped as sweep output)")
    assert not failures, "floorplans failed to normalize:\n" + "\n".join(
        f"  {f}: {err}" for f, err in failures)


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")
