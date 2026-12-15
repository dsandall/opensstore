#!/usr/bin/env python3
"""rustfmt gate: the sstore crate must stay fmt-clean after the
one-time baseline commit, so every review diff is churn-free. Runs `cargo fmt --check`;
fails on drift; SKIPs cleanly (exit 0, loudly) when cargo is absent."""
import shutil
import subprocess
import sys
from pathlib import Path

CRATE = Path(__file__).resolve().parents[1] / "store"


def test_crate_is_fmt_clean():
    r = subprocess.run(
        ["cargo", "fmt", "--check", "--manifest-path", str(CRATE / "Cargo.toml")],
        capture_output=True, text=True)
    assert r.returncode == 0, (
        "cargo fmt --check found drift — run `cargo fmt` in split_flow/store "
        f":\n{r.stdout}\n{r.stderr}")
    print("  ok  test_crate_is_fmt_clean")


if __name__ == "__main__":
    if shutil.which("cargo") is None:
        print("SKIP: cargo not on PATH — fmt gate not enforceable here")
        sys.exit(0)
    test_crate_is_fmt_clean()
    print("PASS test_store_fmt")
