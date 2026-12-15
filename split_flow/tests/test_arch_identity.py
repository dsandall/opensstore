#!/usr/bin/env python3
"""Millisecond tests for arch_identity's stale-routing guard.

Routing dumps store opaque {tile,index} identifiers. If the chipdb changes, accepting an old dump can
rebind routing to the wrong wires. These tests exercise the guard directly with tiny temp chipdb files.
"""
import hashlib
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "bind"))
import arch_identity as ai  # noqa: E402


def _patch_env(tmpdir, data=b"chipdb-a"):
    chipdb = Path(tmpdir) / "xc7a50tcpg236.bin"
    chipdb.write_bytes(data)
    old_dir = ai._CHIPDB_DIR
    old_commit = ai._nextpnr_commit
    ai._CHIPDB_DIR = str(Path(tmpdir))
    ai._nextpnr_commit = lambda: "commit-a"
    return chipdb, old_dir, old_commit


def _restore(old_dir, old_commit):
    ai._CHIPDB_DIR = old_dir
    ai._nextpnr_commit = old_commit


def test_stamp_hashes_single_chipdb():
    with tempfile.TemporaryDirectory() as td:
        chipdb, old_dir, old_commit = _patch_env(td, b"abc")
        try:
            st = ai.stamp()
            assert st["chipdb_name"] == "xc7a50tcpg236.bin"
            assert st["chipdb_sha256"] == hashlib.sha256(b"abc").hexdigest()
            assert st["nextpnr_commit"] == "commit-a"
        finally:
            _restore(old_dir, old_commit)


def test_stamp_uses_typed_runtime_chipdb_outside_source_tree():
    with tempfile.TemporaryDirectory() as td:
        chipdb = Path(td) / "release-chipdb.bin"
        chipdb.write_bytes(b"release")
        old = os.environ.get("SHORTSHIFT_ARCH_CHIPDB")
        os.environ["SHORTSHIFT_ARCH_CHIPDB"] = str(chipdb)
        try:
            st = ai.stamp()
            assert st["chipdb_name"] == "release-chipdb.bin"
            assert st["chipdb_sha256"] == hashlib.sha256(b"release").hexdigest()
        finally:
            if old is None:
                os.environ.pop("SHORTSHIFT_ARCH_CHIPDB", None)
            else:
                os.environ["SHORTSHIFT_ARCH_CHIPDB"] = old


def test_assert_matches_accepts_matching_chipdb():
    with tempfile.TemporaryDirectory() as td:
        _chipdb, old_dir, old_commit = _patch_env(td, b"same")
        try:
            ai.assert_matches(ai.stamp(), who="unit")
        finally:
            _restore(old_dir, old_commit)


def test_assert_matches_refuses_missing_stamp():
    with tempfile.TemporaryDirectory() as td:
        _chipdb, old_dir, old_commit = _patch_env(td, b"same")
        try:
            try:
                ai.assert_matches({}, who="unit")
            except RuntimeError as e:
                assert "no arch-identity stamp" in str(e)
            else:
                assert False, "missing stamp should be refused"
        finally:
            _restore(old_dir, old_commit)


def test_assert_matches_refuses_chipdb_mismatch():
    with tempfile.TemporaryDirectory() as td:
        chipdb, old_dir, old_commit = _patch_env(td, b"old")
        try:
            dumped = ai.stamp()
            chipdb.write_bytes(b"new")
            try:
                ai.assert_matches(dumped, who="unit")
            except RuntimeError as e:
                assert "STALE routing dump" in str(e)
            else:
                assert False, "mismatched chipdb should be refused"
        finally:
            _restore(old_dir, old_commit)


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for fn in fns:
        fn()
        print(f"  ok  {fn.__name__}")
    print(f"PASS {len(fns)} tests")
