#!/usr/bin/env python3
"""Shared JC verdict test for self-checking stress examples."""
import time
from mega_tester import PinReader


def test(reader: PinReader) -> tuple[bool, str]:
    reader.assert_reset(); time.sleep(0.02)
    if any(reader.read_pins()):
        reader.release_reset(); return False, "status was nonzero during reset"
    reader.release_reset()
    deadline = time.time() + 5
    while time.time() < deadline:
        pins = reader.read_pins()
        if pins[2]:
            return (pins[0] and not pins[1], f"stress verdict pins={pins}")
        time.sleep(0.01)
    return False, "timeout waiting for stress verdict"
