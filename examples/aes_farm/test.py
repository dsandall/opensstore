#!/usr/bin/env python3
"""AES-128 single-gen bind self-test — verify the on-FPGA AES core + checker pass.

The FPGA streams the FIPS-197 C.1 known-answer plaintext into the AES-128 GEN,
captures the ciphertext, and compares it to the expected constant. Results are
exposed on Pmod JC as four flags read by the Arduino mega-tester:

    pins[0]  JC[0]  PASS    HIGH = all 256 bytes matched
    pins[1]  JC[1]  FAIL    HIGH = mismatch latched
    pins[2]  JC[2]  DONE    HIGH = test completed (pass OR fail)
    pins[3]  JC[3]  RUNNING HIGH = test in progress

The test completes in under a microsecond at 100 MHz; the delay here is serial
round-trip latency through the Arduino, not FPGA execution time.
"""

import time
from mega_tester import PinReader, main

PASS_PIN    = 0
FAIL_PIN    = 1
DONE_PIN    = 2
RUNNING_PIN = 3

POLL_INTERVAL_S = 0.005   # 5 ms between Arduino reads
TIMEOUT_S       = 2.0     # generous: the FPGA finishes in <1 µs


def test(reader: PinReader) -> tuple[bool, str]:
    # ── Reset check ────────────────────────────────────────────────────────────
    # While reset is asserted every output should be LOW.
    # A HIGH pin here means something is wrong (stuck output or bad wiring).
    reader.assert_reset()
    time.sleep(0.01)
    pins = reader.read_pins()
    if any(p != 0 for p in pins):
        reader.release_reset()
        return False, f"Expected all zeros during reset, got {pins}"

    # ── Run the test ───────────────────────────────────────────────────────────
    reader.release_reset()

    deadline = time.time() + TIMEOUT_S
    while time.time() < deadline:
        pins = reader.read_pins()

        if pins[FAIL_PIN]:
            # Failure latched on the FPGA before DONE was set
            return False, f"FAIL pin asserted: {pins}"

        if pins[DONE_PIN]:
            # Test completed — PASS must be HIGH, FAIL must be LOW
            if pins[PASS_PIN] and not pins[FAIL_PIN]:
                return True, "AES-128 x2 KAT self-test passed: ciphertext matched (69c4e0d8..)"
            else:
                return False, (
                    f"DONE asserted but result is ambiguous: "
                    f"pass={pins[PASS_PIN]} fail={pins[FAIL_PIN]} (pins={pins})"
                )

        time.sleep(POLL_INTERVAL_S)

    return False, f"Timeout after {TIMEOUT_S}s waiting for DONE: last pins={pins}"


if __name__ == "__main__":
    main(test)
