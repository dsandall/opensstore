# opensstore toolchain — Debian port (forked from openxc7), trixie base
#
# Reproducibility:
#
#   PINNED:
#     base image        debian:trixie-slim
#     yosys             git tag v0.69 (9f75ca1f9) + yosys-patches/ (xilinx_dsp shared-reg fix);
#                       bundles sv-elab/read_slang (frontends/slang/lib @ b4fd362f,
#                       libs/slang @ e222e7dc — matches spec.rs SVELAB_COMMIT/SLANG_SUBMODULE)
#     nextpnr-xilinx    opensstore FORK (COPYed from the in-repo submodule, not cloned;
#                       the bind pass needs the fork's placer/router/serialise commits)
#     prjxray, python-fasm, prjxray-db
#                       from shortshift-base (ARG BASE; shortshift's images/base/Dockerfile)
#
#   Dependencies versions (Debian trixie):
#     gcc 14.2, cmake 3.31, boost 1.83, python 3.13
#     tcl-dev 8.6, libreadline-dev 8.2
#
# Key paths (from shortshift-base):
#   Chipdb:     none; shortshift mounts its chipdb packages at /opt/chipdb
#   prjxray-db: /usr/share/nextpnr-xilinx/external/prjxray-db/<family>/ (every 7-series family)
#
# Build (from this repo's root, nextpnr-xilinx submodule checked out):
#   docker build --build-arg BASE=shortshift-base:dev \
#     --build-arg OPENSSTORE_REV=$(git rev-parse HEAD) \
#     --build-arg NEXTPNR_VERSION=$(git -C nextpnr-xilinx describe --tags --always) \
#     -t opensstore:dev .
#
# Run:
#   docker run --rm --entrypoint /bin/sh \
#     -v $(CURDIR):/work -w /work \
#     -v $(BUILD)/opensstore:/work/build/opensstore \
#     opensstore:debian-trixie-yosys069 \
#     -c 'yosys ... && nextpnr-xilinx ... && fasm2frames ... && xc7frames2bit ...'

ARG BASE=ghcr.io/dsandall/shortshift-base:2
# An image holding shortshift's crates at /crates (svelab, shortshift-contract), which the
# engine depends on. `shortshift install opensstore --build-image` builds it from the home
# and passes its tag; by hand: docker build -t shortshift-crates <shortshift>/crates.
ARG SHORTSHIFT_CRATES

FROM debian:trixie-slim AS base

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential cmake ninja-build pkg-config clang lld \
    git curl wget ca-certificates \
    gcc g++ \
    tcl-dev libtommath-dev libreadline-dev libffi-dev zlib1g-dev libfl-dev \
    libboost-system-dev libboost-filesystem-dev libboost-dev \
    libtbb-dev \
    python3 python3-dev python3-pip python3-venv python3-numpy \
    python3-yaml \
    && rm -rf /var/lib/apt/lists/*

# ============================================================
# Build stage: Eigen 3.4.0 (pinned tag; required by nextpnr)
# ============================================================
FROM base AS build-eigen

ARG EIGEN_VERSION=3.4.0
RUN git clone --branch ${EIGEN_VERSION} --depth 1 \
        https://gitlab.com/libeigen/eigen.git /opt/eigen-src && \
    mkdir -p /opt/eigen-src/build && cd /opt/eigen-src/build && \
    cmake -DCMAKE_INSTALL_PREFIX=/usr/local/eigen3 .. && \
    make install && \
    ln -sf /usr/local/eigen3/include/eigen3/Eigen /usr/include/Eigen && \
    ln -sf /usr/local/eigen3/include/eigen3/unsupported /usr/include/unsupported && \
    rm -rf /opt/eigen-src

# ============================================================
# Build stage: Yosys 0.69 (pinned)
# ============================================================
FROM base AS build-yosys

RUN apt-get update && apt-get install -y --no-install-recommends \
    bison flex gawk libreadline-dev libffi-dev zlib1g-dev libfl-dev \
    tcl-dev libtommath-dev python3-dev tcllib \
    && rm -rf /var/lib/apt/lists/*

# Local source patches applied on top of the pinned yosys tag (yosys-patches/).
COPY yosys-patches/ /opt/yosys-patches/

# yosys 0.69 tag (v0.69 = commit 9f75ca1f9) + yosys-patches/. yosys bundles the sv-elab
# (read_slang) frontend as a submodule (since v0.67) — at v0.69 frontends/slang/lib @
# b4fd362f, libs/slang @ e222e7dc, the exact pins the store keys on (spec.rs
# SVELAB_COMMIT/SLANG_SUBMODULE; re-check them on every bump). Slang builds by default
# (YOSYS_WITHOUT_SLANG=OFF). Since v0.69 synth_xilinx maps with ABC9 only (classic ABC,
# -retime and the -abc9 opt-in are gone; -abc9 is accepted as a no-op).
RUN git clone --recursive --depth 1 --branch v0.69 https://github.com/YosysHQ/yosys.git /opt/yosys-src && \
    cd /opt/yosys-src && \
    git remote remove origin && \
    git submodule foreach --recursive 'git remote remove origin || true' && \
    for p in /opt/yosys-patches/*.patch; do echo "applying $p"; git apply "$p"; done && \
    cmake -B build . -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr/local && \
    # gcc has thrown non-deterministic ICEs under parallel load here; the build
    # resumes incrementally, so retry a few times before failing the build.
    { for i in 1 2 3 4 5; do cmake --build build --parallel $(nproc) && break; done; \
      cmake --build build --parallel $(nproc); } && \
    cmake --install build --strip && \
    rm -rf /opt/yosys-src /opt/yosys-patches

# ============================================================
# Build stage: nextpnr-xilinx (pinned commit)
# ============================================================
FROM base AS build-nextpnr

COPY --from=build-eigen /usr/local/eigen3 /usr/local/eigen3
ENV Eigen3_DIR=/usr/local/eigen3/share/eigen3/cmake
ENV CMAKE_PREFIX_PATH=/usr/local/eigen3:${CMAKE_PREFIX_PATH}

RUN apt-get update && apt-get install -y --no-install-recommends \
    libboost-graph-dev libboost-thread-dev libboost-program-options-dev \
    libboost-iostreams-dev libboost-python-dev python3-ply \
    && rm -rf /var/lib/apt/lists/*

# nextpnr-xilinx = the opensstore FORK (dsandall/nextpnr-xilinx, pinned by the submodule), not
# openXC7 upstream. The bind pass needs the fork's commits (placer_heap
# partial-cluster legalise, {tile,index} routing serialise, yielding + INT-only reuse).
# The pinned commit is local-only (unpushed), so COPY the in-repo submodule source
# rather than `git clone` it — built once here, baked into the image (no per-run compile).
COPY nextpnr-xilinx /opt/nextpnr-src
# the context has no .git, so the version (bind records cite it) comes in as an argument:
# `git -C nextpnr-xilinx describe --tags --always`
ARG NEXTPNR_VERSION=unknown
RUN cd /opt/nextpnr-src && \
    rm -rf build && \
    # Disable system eigen (we use our own)
    sed -i 's/ system//' CMakeLists.txt && \
    mkdir build && cd build && \
    cmake -DARCH=xilinx -DCURRENT_GIT_VERSION=${NEXTPNR_VERSION} \
          -DCMAKE_INSTALL_PREFIX=/usr \
          -DCMAKE_CXX_FLAGS="-I/usr/local/eigen3/include/eigen3 -include cmath -include cstdint" \
          -DUSE_OPENMP=ON \
          .. && \
    make -j$(nproc) && \
    make install && \
    # Install bbasm
    cp /opt/nextpnr-src/build/bbasm /usr/bin/ && \
    # Install python scripts and data
    mkdir -p /usr/share/nextpnr-xilinx && \
    cp -r /opt/nextpnr-src/xilinx/python /usr/share/nextpnr-xilinx/python && \
    cp /opt/nextpnr-src/xilinx/constids.inc /usr/share/nextpnr-xilinx/ && \
    rm -rf /opt/nextpnr-src

# ============================================================
# shortshift's crates (ARG SHORTSHIFT_CRATES, above)
# ============================================================
FROM ${SHORTSHIFT_CRATES} AS shortshift

# ============================================================
# Build stage: sstore (the store engine), release profile
# ============================================================
FROM rust:1.98-slim-trixie AS build-sstore
WORKDIR /src
# Cargo.lock is optional (the glob matches nothing when it is absent)
COPY Cargo.toml Cargo.loc[k] ./
COPY split_flow/store split_flow/store
COPY split_flow/opensstore-contract split_flow/opensstore-contract
COPY --from=shortshift /crates /shortshift/crates
# static (musl): the same binary also runs on any Linux host, where `shortshift` uses it
# for the host-side steps (vault collect, the Vivado STA oracle). shortshift's crates
# replace the git pin (path deps; cargo relocks only those).
RUN set -e; \
    apt-get update && apt-get install -y --no-install-recommends musl-tools; \
    rm -rf /var/lib/apt/lists/*; \
    t="$(uname -m)-unknown-linux-musl"; rustup target add "$t"; \
    sed -i -E 's#^(svelab|shortshift-contract) = \{ git = [^}]*\}#\1 = { path = "/shortshift/crates/\1" }#' \
        split_flow/store/Cargo.toml split_flow/opensstore-contract/Cargo.toml; \
    grep -q 'path = "/shortshift/crates/svelab"' split_flow/store/Cargo.toml; \
    cargo build --release -p sstore --target "$t"; \
    install -D "target/$t/release/sstore" /out/sstore

# ============================================================
# Final runtime image
# ============================================================
FROM ${BASE} AS runtime

# shortshift-base supplies prjxray tools, python-fasm, prjxray-db, runtime
# libraries, make, iverilog and openFPGALoader. This image adds the patched yosys, the
# fork nextpnr and the split flow.
COPY --from=build-yosys /usr/local/bin/yosys* /usr/local/bin/
COPY --from=build-yosys /usr/local/share/yosys/ /usr/local/share/yosys/
COPY --from=build-nextpnr /usr/bin/nextpnr-xilinx /usr/bin/
COPY --from=build-nextpnr /usr/share/nextpnr-xilinx/python/ /usr/share/nextpnr-xilinx/python/
COPY --from=build-nextpnr /usr/share/nextpnr-xilinx/constids.inc /usr/share/nextpnr-xilinx/
RUN yosys -V && nextpnr-xilinx --version

# ── The whole flow runs in here (shortshift's image install) ──
# Layout = the workspace sstore expects: /repo/modules/opensstore holds the make layer
# and helpers; the launcher mounts the project's parent at /repo/examples.
COPY --from=build-sstore /out/sstore /usr/local/bin/sstore
COPY split_flow /repo/modules/opensstore/split_flow
RUN rm -rf /repo/modules/opensstore/split_flow/store \
           /repo/modules/opensstore/split_flow/opensstore-contract \
           /repo/modules/opensstore/split_flow/tests && \
    mkdir -p /repo/examples && chmod 1777 /repo/examples
# Content identity of what the image runs, read once by `shortshift install`.
ARG OPENSSTORE_REV=unknown
COPY release/image_identity.py /opt/opensstore/image_identity.py
RUN python3 /opt/opensstore/image_identity.py

# ── Environment ───────────────────────────────────────────────
ENV OPENSSTORE_IMAGE=1
ENV PRJXRAY_DB_DIR=/usr/share/nextpnr-xilinx/external/prjxray-db
ENV PYTHONPATH=/usr/share/nextpnr-xilinx/python:${PYTHONPATH}

WORKDIR /work
ENTRYPOINT ["/bin/bash", "-c"]
CMD ["make"]
