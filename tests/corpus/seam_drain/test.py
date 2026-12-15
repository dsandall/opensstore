#!/usr/bin/env python3
"""seam_drain self-test — W-bit cross-gen relay through the bind.

The drain-sweep example: genA launches a W-bit a_bus, rest relays it
into genB, genB returns a 32-bit position-sensitive fold; the rest checker
windowed-matches the fold and checks per-lane liveness. A PASS confirms the bind
routed the W-net corridor + its boundary FFs in one pass and every relay lane is
value-correct on silicon (the drain sweep itself gates only on route success).

JC pins expose four status flags from the bound design:

    JC[0] PASS
    JC[1] FAIL
    JC[2] DONE
    JC[3] RUNNING
"""

import time
from mega_tester import PinReader, main

PASS_PIN = 0
FAIL_PIN = 1
DONE_PIN = 2
RUNNING_PIN = 3

POLL_INTERVAL_S = 0.005
TIMEOUT_S = 4.0


def test(reader: PinReader) -> tuple[bool, str]:
    reader.assert_reset()
    time.sleep(0.01)
    pins = reader.read_pins()
    if any(p != 0 for p in pins):
        reader.release_reset()
        return False, f"Expected all zeros during reset, got {pins}"

    reader.release_reset()

    deadline = time.time() + TIMEOUT_S
    while time.time() < deadline:
        pins = reader.read_pins()

        if pins[FAIL_PIN]:
            return False, f"FAIL pin asserted: {pins}"

        if pins[DONE_PIN]:
            if pins[PASS_PIN] and not pins[FAIL_PIN] and not pins[RUNNING_PIN]:
                return True, "seam_drain passed (cross-gen relay bound + verified)"
            return False, (
                f"DONE asserted but status is ambiguous: "
                f"pass={pins[PASS_PIN]} fail={pins[FAIL_PIN]} running={pins[RUNNING_PIN]} "
                f"(pins={pins})"
            )

        time.sleep(POLL_INTERVAL_S)

    return False, f"Timeout after {TIMEOUT_S}s waiting for DONE: last pins={pins}"


if __name__ == "__main__":
    main(test)
