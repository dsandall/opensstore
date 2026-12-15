#!/usr/bin/env bash
# dev-install.sh — build the opensstore SOURCE/dev toolchain in place.
#
# This is the repo's OWN build script: `shortshift install --source <url>` clones the
# repo and runs this (cwd = the clone), per the toolchain.toml [source] contract.
# It is deliberately NOT part of shortshift — the manager only clones a repo and runs
# a script.
#
# Assumes a current Arch box with git, docker (daemon up, user in the group), rust/cargo,
# and the nextpnr build deps (cmake ninja boost eigen tcl readline clang), plus python +
# uv. It leans on Docker for the PINNED yosys/fasm2frames/bitgen + the sv-elab plugin, and
# builds nextpnr + sstore + the Rust CLIs on the host. A dev build is NOT bit-comparable to
# the measured (binary) dataset — shortshift stamps its provenance on install.
#
# End-to-end this needs a real Arch box + ~30 min of first-time builds; it is not run in CI.
set -euo pipefail

here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"   # scripts/ -> the clone root
echo "$here"
cd "$here"

step() { printf '\n[dev-install] ==== %s ====\n' "$1"; }

step "submodules (the fork nextpnr is mandatory; mega-tester only for HIL)"
git submodule update --init nextpnr-xilinx
# nextpnr-xilinx has its OWN nested submodules; the Dockerfile COPYs the whole tree and
# the chipdb step (bbaexport) reads external/nextpnr-xilinx-meta + external/prjxray-db.
# Init just those two — NOT the large `tests` (nextpnr-tests) submodule.
git -C nextpnr-xilinx submodule update --init \
    xilinx/external/prjxray-db xilinx/external/nextpnr-xilinx-meta

step "toolchain image (pinned yosys 0.69 + patches — read_slang built in, fasm2frames, xc7frames2bit)"
docker build -t opensstore:debian-trixie-yosys069 \
    -f Dockerfile .

step "host nextpnr-xilinx (fork) — configures first so the version string is honest"
# Skip when already built (e.g. a --path in-place reuse); the binary is path-independent,
# so a renamed/moved clone reuses it rather than triggering a full ~10-min rebuild.
if [ -x nextpnr-xilinx/build/nextpnr-xilinx ]; then
    echo "[dev-install] host nextpnr already built — skipping rebuild"
else
    chmod +x scripts/rebuild-nextpnr.sh
    scripts/rebuild-nextpnr.sh
fi

step "host chipdbs — link shortshift's chipdb packages where host nextpnr looks"
# Chipdbs are shortshift packages (`shortshift chipdb install <part>`), one <device>.bin per
# device; the image carries none. Link every installed one; the default part's is required.
pkgs="${SHORTSHIFT_HOME:-$HOME/.shortshift}/.shortshift/chipdb"
mkdir -p build/chipdb
if [ ! -f "$pkgs/xc7a50tcpg236.bin" ]; then
    echo "[dev-install] no xc7a50tcpg236 chipdb package in $pkgs:" >&2
    echo "  shortshift chipdb install xc7a50tcpg236-1   (and any other part you build for)" >&2
    exit 1
fi
for bin in "$pkgs"/*.bin; do
    ln -sf "$bin" "build/chipdb/$(basename "$bin")"
done

step "sstore (the store engine)"
cargo build --release --manifest-path split_flow/store/Cargo.toml

cat <<EOF

[dev-install] DONE. The opensstore-src toolchain is built in this clone.
[dev-install] Build a design:  shortshift build --toolchain opensstore-src   (from a
[dev-install]                  project dir holding shortshift.toml), or the in-repo dev
[dev-install]                  flow, e.g.  ( cd examples/bram_gen_test && make opensstore-bind ).
EOF
