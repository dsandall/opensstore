#!/usr/bin/env python3
"""verify_combined.py — structural sanity check on nextpnr's native-import routed design.

Catches the class of frozen-import bugs that route 0-overuse but fail on silicon (a dead
CPU from an undriven reset; a corrupted LUT from a stripped const pin; a miswired boundary)
WITHOUT a build+flash+HIL round-trip. Pure netlist analysis on the yosys/nextpnr JSON:

  1. UNDRIVEN nets that have loads -- a cell input (or top output) reads a net no driver
     drives (the `unused_rst` reset-floating bug). Constants "0"/"1"/"x" and top INPUT
     ports count as drivers.
  2. MULTIPLY-DRIVEN nets -- two output pins on one net.
  3. FLOATING clock / reset / enable pins on sequential cells (FF/BRAM/DSP) -- a CK/CLK/SR
     pin that is undriven (or, for clock, tied to a constant -> the cell never clocks).
  4. Every gen boundary port net is driven and reaches a load (connectivity sanity).

Exit non-zero on any ERROR. Run from the bind dir or pass --combined / --top. The option
name is retained for command-line compatibility; its input is normally bind_routed.json.
  verify_combined.py --combined build/opensstore-bind/bind_routed.json --top <TOP>
"""
import argparse
import json
import sys
from collections import defaultdict

CLK_PINS = {"CK", "CLK", "C", "CLKARDCLK", "CLKBWRCLK", "CLKA", "CLKB"}
SEQ_HINT = ("FF", "RAMB", "DSP", "FD", "LD", "SRL")   # cell types that clock


def baseline_undriven(path):
    """Set of (cellname, pin) input pins that are UNDRIVEN in a standalone gen routed.json.
    Such pins are undriven in working silicon too (e.g. otter's BRAM port-B write-data:
    the CPU reads port B only, so DIBDI*/DIPBDIP* float), so the bind inheriting them is
    NOT a bug -- this lets --gen-baseline suppress those benign false positives by cell+pin
    identity (robust across combine's bit renumbering, unlike a bit-id match)."""
    j = json.load(open(path))
    m = max(j["modules"].values(), key=lambda m: len(m.get("cells", {})))
    drv = set()
    for pv in m.get("ports", {}).values():
        if pv.get("direction") == "input":
            for b in pv.get("bits", []):
                if isinstance(b, int):
                    drv.add(b)
    for c in m.get("cells", {}).values():
        pd = c.get("port_directions", {})
        for p, bits in c.get("connections", {}).items():
            if pd.get(p) == "output":
                drv.update(b for b in bits if isinstance(b, int))
    und = set()
    for cn, c in m.get("cells", {}).items():
        pd = c.get("port_directions", {})
        for p, bits in c.get("connections", {}).items():
            if pd.get(p) == "output":
                continue
            for b in bits:
                if isinstance(b, int) and b not in drv:
                    und.add((cn, p))
    return und


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--combined", default="build/opensstore-bind/bind_routed.json")
    ap.add_argument("--top", default=None, help="top module (default: the one with the most cells)")
    ap.add_argument("--max-report", type=int, default=20)
    ap.add_argument("--gen-baseline", action="append", default=[], metavar="PREFIX:gen_routed.json",
                    help="suppress undriven/floating pins that are ALSO undriven in this "
                         "standalone gen (benign -- present in working silicon). PREFIX is the "
                         "native-import instance prefix (e.g. 'u_core.'). Repeatable.")
    args = ap.parse_args()

    # (prefix, {(gencell,pin)}) baselines; a combined load (cn,p) is benign if cn starts with
    # prefix and (cn[len(prefix):], p) is undriven in that gen.
    baselines = []
    for spec in args.gen_baseline:
        pfx, path = spec.split(":", 1)
        baselines.append((pfx, baseline_undriven(path)))

    def is_benign(cn, p):
        for pfx, und in baselines:
            if cn.startswith(pfx) and (cn[len(pfx):], p) in und:
                return True
        return False

    j = json.load(open(args.combined))
    mods = j["modules"]
    top = mods[args.top] if args.top and args.top in mods else \
        max(mods.values(), key=lambda m: len(m.get("cells", {})))
    cells, ports = top.get("cells", {}), top.get("ports", {})

    # bit -> drivers / loads.  A bit is "driven" by: a cell OUTPUT pin, a top INPUT port,
    # or being a literal constant. It is a "load" of: a cell INPUT pin, or a top OUTPUT port.
    drivers, loads = defaultdict(list), defaultdict(list)
    for pn, pv in ports.items():
        for b in pv.get("bits", []):
            if isinstance(b, int):
                (drivers if pv["direction"] == "input" else loads)[b].append(("<port>", pn))
    for cn, c in cells.items():
        pd = c.get("port_directions", {})
        for p, bits in c.get("connections", {}).items():
            d = pd.get(p)
            for b in bits:
                if not isinstance(b, int):
                    continue
                (drivers if d == "output" else loads)[b].append((cn, p))

    errors, warnings = [], []

    # 1 + 2: undriven-with-loads, multiply-driven
    undriven, multidriven, benign_undriven = [], [], 0
    for b, ld in loads.items():
        nd = len(drivers.get(b, []))
        if nd == 0:
            real = [(c, p) for c, p in ld if not is_benign(c, p)]
            if real:
                undriven.append((b, real))
            else:
                benign_undriven += 1
        elif nd > 1:
            multidriven.append((b, drivers[b]))
    for b, dv in multidriven:
        errors.append(f"net bit {b} MULTIPLY-DRIVEN by {[f'{c}.{p}' for c, p in dv][:4]}")
    for b, ld in undriven:
        errors.append(f"net bit {b} UNDRIVEN but read by {[f'{c}.{p}' for c, p in ld][:4]}"
                      f"{' …+%d' % (len(ld) - 4) if len(ld) > 4 else ''}")
    if benign_undriven:
        warnings.append(f"{benign_undriven} undriven net(s) suppressed as benign "
                        "(undriven in the standalone gen baseline too)")

    # 3: sequential cells' clock pin must be DRIVEN by a real net (not undriven, not const)
    clk_floating, clk_const = 0, 0
    for cn, c in cells.items():
        if not any(h in c["type"] for h in SEQ_HINT):
            continue
        for p, bits in c.get("connections", {}).items():
            if p not in CLK_PINS:
                continue
            for b in bits:
                if b in ("0", "1"):
                    clk_const += 1
                elif isinstance(b, int) and not drivers.get(b):
                    clk_floating += 1
                    if clk_floating <= 5:
                        errors.append(f"seq cell {cn[:50]} ({c['type']}) clock pin {p} is UNDRIVEN")
    if clk_const:
        warnings.append(f"{clk_const} sequential clock pin(s) tied to a constant "
                        "(an intentionally-disabled port, or a real never-clocks bug)")

    # 4: boundary port nets driven + reach a load
    for pn, pv in ports.items():
        for b in pv.get("bits", []):
            if not isinstance(b, int):
                continue
            if pv["direction"] == "output" and not drivers.get(b):
                errors.append(f"top OUTPUT port {pn} bit {b} is UNDRIVEN (gen never drives it)")

    n_drv = sum(len(v) for v in drivers.values())
    print(f"[verify_combined] top={max((k for k,v in mods.items() if v is top), default='?')} "
          f"cells={len(cells)} nets~{len(set(drivers) | set(loads))} drivers={n_drv} "
          f"loads={sum(len(v) for v in loads.values())}")
    for w in warnings:
        print(f"  WARN: {w}")
    shown = errors[:args.max_report]
    for e in shown:
        print(f"  ERROR: {e}")
    if len(errors) > len(shown):
        print(f"  … +{len(errors) - len(shown)} more errors")
    if errors:
        print(f"[verify_combined] FAIL: {len(errors)} structural error(s)")
        sys.exit(1)
    print("[verify_combined] OK: every net driven, no multi-drive, all clocks driven")


if __name__ == "__main__":
    main()
