#!/usr/bin/env bash
# Mandatory gate for Dockerfile.int; nonzero for failed tests, missing tests, or
# a failed log write. Keep this separate so the pipeline can be tested without Docker.
set -euo pipefail
BUILD=${1:?CMake build directory}
LOG=${2:?test log path}
JOBS=${3:-8}
ctest --test-dir "$BUILD" --no-tests=error --output-on-failure -j "$JOBS" 2>&1 | tee "$LOG"
