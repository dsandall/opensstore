#!/usr/bin/env python3
"""The corridor-reservation knob is part of the gen's cache identity.

Pins two things about the spec address (`sstore spec`):
  1. SPLIT_GEN_RESERVE_CORRIDOR set -> the address moves (a reserved gen must never HIT an
     unreserved cached obit, or vice versa), and the depth is part of the contract;
  2. unset -> the address is identical to the never-set form (existing store entries stay
     valid; the knob is invisible when off).
SKIPs cleanly without sstore or the chipdb (the arch key hard-requires the chipdb)."""
import glob
import json
import os
import subprocess
import sys
import pathlib
from pathlib import Path

SPLIT = Path(__file__).resolve().parents[1]
REPO = Path(__file__).resolve().parents[2]

# --runtime-config is MANDATORY; the tests carry a repo-derived contract. Fake-path
# tolerance: load() validates shape, not existence — only executing tests touch the
# real tools.
def _write_runtime_toml():
    global RUNTIME_TOML
    import tempfile, os as _os
    RUNTIME_TOML = str(pathlib.Path(tempfile.gettempdir()) / f"sstore-test-rt-{_os.getpid()}.toml")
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
_write_runtime_toml()

# opensstore is its own cargo workspace: the engine lands in the WORKSPACE ROOT's target/,
# not split_flow/store/target/. A wrong default here SKIPS silently rather than failing.
SSTORE = os.environ.get("SSTORE_BIN", str(SPLIT.parent / "target" / "release" / "sstore"))
CHIPDB = glob.glob(str(REPO / "build" / "chipdb" / "*.bin"))
AES = REPO / "examples" / "aes_farm"


def _addr(corridor):
    env = dict(os.environ)
    env.pop("SPLIT_GEN_RESERVE_CORRIDOR", None)
    if corridor is not None:
        env["SPLIT_GEN_RESERVE_CORRIDOR"] = corridor
    r = subprocess.run(
        [SSTORE, "--runtime-config", RUNTIME_TOML, "spec", "--plan", "split_flow.n2.json", "--floorplan", "baseline.json",
         "--part", "xc7a50tcpg236-1", "--partition", "core0"],
        cwd=str(AES), capture_output=True, text=True, env=env)
    assert r.returncode == 0, r.stderr
    return json.loads(r.stdout)["partitions"][0]["address"]


def main():
    if not os.path.exists(SSTORE):
        print(f"SKIP test_reserve_corridor_key: sstore not built ({SSTORE})")
        return 0
    if not CHIPDB:
        print("SKIP test_reserve_corridor_key: no chipdb (arch key hard-requires it)")
        return 0
    base = _addr(None)
    assert _addr(None) == base, "unset must be deterministic"
    assert _addr("") == base, "empty = unset (env-flag convention)"
    a2 = _addr("2")
    assert a2 != base, "a reserved gen must never share an address with an unreserved one"
    assert _addr("3") != a2, "the reservation depth is part of the routing contract"
    print("PASS 1 test (corridor reservation moves the spec address; unset is invisible)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
