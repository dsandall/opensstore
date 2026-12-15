#!/usr/bin/env bash
# rebuild-nextpnr.sh — (re)build the host fork nextpnr-xilinx and print the export line.
#
#   scripts/rebuild-nextpnr.sh [src-dir] [build-dir]
#
# Defaults: src = this repo's nextpnr-xilinx submodule,
# build = <src>/build (the canonical host binary make defaults to).
# Pass a DIFFERENT build dir to keep a private binary for engine work (e.g. a feature
# branch's build-fuzzy/) without clobbering the shared one other agents/builds use:
#
#   scripts/rebuild-nextpnr.sh nextpnr-xilinx \
#       nextpnr-xilinx/build-myfeature
#   export OPENSSTORE_NEXTPNR_BIN=$PWD/nextpnr-xilinx/build-myfeature/nextpnr-xilinx
#
# Always configures before building: the embedded version string is baked at CONFIGURE
# time, so a build without `cmake .` reports the previous commit and lies to parity
# checks. Gen content addresses hash the binary — rebuilding invalidates the
# gen store (first bind after = all-MISS gen rebuild; expected).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
src="${1:-$here/nextpnr-xilinx}"
build="${2:-$src/build}"

if [ ! -f "$src/CMakeLists.txt" ]; then
    echo "[rebuild-nextpnr] no source at $src — populate the submodule first:" >&2
    echo "    git submodule update --init nextpnr-xilinx" >&2
    exit 1
fi

# nextpnr's fork `#include <Eigen/Core>` with no find_package(Eigen) — point at the
# SYSTEM eigen (latest); on Arch its headers are under eigen3/ with no /usr/include/Eigen
# symlink. Also add the includes newer compilers require for this old fork (the Dockerfile
# does the same: -include cmath -include cstdint).
eigen_cflags="$(pkg-config --cflags eigen3 2>/dev/null || echo -I/usr/include/eigen3)"
# BUILD_PYTHON links Boost.Python; the fork wants Python 3.11, NOT the host's newer python.
# All python goes through uv — use uv's 3.11 (install is idempotent).
uv python install 3.11 >/dev/null 2>&1 || true
py311="$(uv python find 3.11)" || {
    echo "[rebuild-nextpnr] need uv + Python 3.11 (uv python install 3.11)" >&2
    exit 1
}
# A renamed/moved source tree leaves a stale CMakeCache pointing at the OLD source path;
# cmake then refuses to reconfigure. Wipe the build dir when its cache's source != $src.
if [ -f "$build/CMakeCache.txt" ] && ! grep -qF "CMAKE_HOME_DIRECTORY:INTERNAL=$src" "$build/CMakeCache.txt"; then
    echo "[rebuild-nextpnr] stale CMakeCache (source moved) — wiping $build"
    rm -rf "$build"
fi
cmake -S "$src" -B "$build" -DARCH=xilinx -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_CXX_FLAGS="$eigen_cflags -include cmath -include cstdint" \
    -DPython3_EXECUTABLE="$py311" > /dev/null
cmake --build "$build" -j"$(nproc)" 2>&1 | tail -2
bin="$build/nextpnr-xilinx"
echo "[rebuild-nextpnr] $("$bin" --version 2>&1 | head -1)"
echo "[rebuild-nextpnr] fork HEAD: $(git -C "$src" log --oneline -1)"

# Binary cache: every build is also installed into
# bin_cache/nextpnr-xilinx-<fork-sha12> so switching the fork
# pointer never forces a rebuild — and because gen content addresses key on the
# binary's sha256, restoring a cached binary revives its old gen-store entries too
# (the all-MISS tax is paid once per fork commit, ever).
cache="$here/bin_cache"
mkdir -p "$cache"
forksha="$(git -C "$src" rev-parse HEAD | cut -c1-12)"
cp -f "$bin" "$cache/nextpnr-xilinx-$forksha"
echo "[rebuild-nextpnr] cached -> bin_cache/nextpnr-xilinx-$forksha"
echo
echo "    export OPENSSTORE_NEXTPNR_BIN=$bin"
