#!/usr/bin/env python3
"""cpu_farm self-test — dispatches on farm_config.json (written by gen_farm.py).

farm profile (jc-checker): every core (a `*_core_gen` gen in its own region) runs the blink
firmware, writing an incrementing counter to the LEDS MMIO address. The rest runs one
checker per core; the combined flags only assert pass when ALL cores' write sequences
verify. JC pins:
    JC[0]=pass  JC[1]=fail  JC[2]=done  JC[3]=running
A pass means every bound CPU fetched from its own locked BRAM, executed, and drove its
boundary correctly on silicon (two_otter/four_otter contract).

socket profile (uart-isa): the swap-socket SoC (ex-riscv-coreswap) runs the
test_main UART/ISA self-test; the firmware prints P<n>/F<n> per test + DONE over the
Basys3 USB-UART @115200. All tests must pass.
"""
from __future__ import annotations

import glob
import json
import os
import time

from mega_tester import PinReader, log, main

HERE = os.path.dirname(os.path.abspath(__file__))


def load_config() -> dict:
    try:
        return json.load(open(os.path.join(HERE, "build", "farm_config.json")))
    except Exception:
        return {"profile": "farm"}


def pins_to_int(pins: list[int]) -> int:
    return sum(b << i for i, b in enumerate(pins))


def test_farm(reader: PinReader) -> tuple[bool, str]:
    reader.assert_reset()
    time.sleep(0.1)
    p = reader.read_pins()                 # [pass, fail, done, running]
    if pins_to_int(p) != 0:
        reader.release_reset()
        return False, f"flags not zero under reset: {p}"

    reader.release_reset()
    deadline = time.time() + 25.0
    while time.time() < deadline:
        p = reader.read_pins()
        if p[2]:                           # done (all cores done)
            if p[0] and not p[1]:
                return True, "cpu_farm PASS — all bound cores ran; LED-write sequences verified"
            return False, f"done but pass={p[0]} fail={p[1]}"
        time.sleep(0.05)
    return False, "timeout waiting for done (a core never completed its LED sequence)"


def find_basys3_uart() -> str:
    """Find the Basys 3 UART serial port (FTDI channel B)."""
    import serial.tools.list_ports
    digilent_ports = []
    for port_info in serial.tools.list_ports.comports():
        desc: str = (port_info.description or '').lower()
        hwid: str = (port_info.hwid or '').lower()
        if 'digilent' in desc or '0403:6010' in hwid:
            digilent_ports.append(port_info)
    for port_info in digilent_ports:
        loc: str = port_info.location or ''
        if loc.endswith('1.1') or ':1.1' in loc:
            return port_info.device
    if digilent_ports:
        return sorted(digilent_ports, key=lambda p: p.device)[-1].device
    usb_ports = sorted(glob.glob('/dev/ttyUSB*'))
    if len(usb_ports) >= 2:
        return usb_ports[1]
    if usb_ports:
        return usb_ports[0]
    raise FileNotFoundError("No Basys 3 UART port found")


def test_socket(reader: PinReader) -> tuple[bool, str]:
    """Verify the swap-socket RISC-V SoC via UART test output (ex-riscv-coreswap)."""
    import serial
    timeout = 10.0
    uart_port = find_basys3_uart()
    log(f"basys3 uart: {uart_port}")

    reader.assert_reset()
    time.sleep(0.1)

    ser = serial.Serial(uart_port, 115200, timeout=1)
    ser.reset_input_buffer()

    reader.release_reset()

    results: dict[int, str] = {}
    done = False
    start = time.monotonic()

    try:
        while time.monotonic() - start < timeout:
            line = ser.readline().decode('ascii', errors='replace').strip()
            if not line:
                continue
            if line == 'DONE':
                done = True
                break
            elif len(line) >= 2 and line[0] in ('P', 'F'):
                try:
                    test_num = int(line[1:])
                    results[test_num] = line[0]
                    status = "PASS" if line[0] == 'P' else "FAIL"
                    log(f"socket test {test_num:02d}: {status}")
                except ValueError:
                    log(f"unexpected line: {line!r}")
            else:
                print(f"[test] unexpected line: {line!r}")
    finally:
        ser.close()

    if not done:
        return False, f"Timeout after {timeout}s — received {len(results)} results"

    failures = [num for num, result in sorted(results.items()) if result == 'F']
    passes = [num for num, result in sorted(results.items()) if result == 'P']

    if failures:
        return False, (
            f"{len(failures)} test(s) failed: {failures}. "
            f"{len(passes)}/{len(results)} passed."
        )

    return True, f"All {len(passes)} tests passed"


def test(reader: PinReader) -> tuple[bool, str]:
    cfg = load_config()
    log(f"cpu_farm config: {cfg.get('config', '?')} (test={cfg.get('test', 'jc-checker')})")
    if cfg.get("profile") == "socket":
        return test_socket(reader)
    return test_farm(reader)


if __name__ == "__main__":
    main(test)
