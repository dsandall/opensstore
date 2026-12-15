#!/usr/bin/env python3
"""replay_gen.py — a himbaechel gen build's placement and routing, for its bind.

Reads the gen build's routed JSON (nextpnr-himbaechel --write) and writes, with every name
prefixed "<instance>." the way splice_gen.py renames the gen inside the bind netlist:
  --preplaced: "<cell>\\t<site>/<bel>" for every fabric cell (logic, block RAM, DSP), as
               -o preplaced reads it (NEXTPNR_BEL is already in the site form);
  --prerouted: "<net>\\t<ROUTING>" for every net whose driver and loads are all fabric
               cells, as -o prerouted reads it (nextpnr's own ROUTING attribute).
A net with a pin on an IO, clock-buffer or constant-source cell is left out: the bind owns
those (the clock tree, the pads, one global GND/VCC). So are the boundary nets: in the bind
they are the glue's nets under the glue's names. Without --prerouted the bind places the
gen where it was and routes it fresh (placement-only).

"""
import argparse
import json

FABRIC_PREFIXES = ("SLICE_", "RAMB", "FIFO", "DSP48")
FABRIC_TYPES = {"CARRY4", "SELMUX2_1"}


def is_fabric(cell_type):
    return cell_type in FABRIC_TYPES or cell_type.startswith(FABRIC_PREFIXES)


def top_module(netlist):
    for n, m in netlist["modules"].items():
        if str(m.get("attributes", {}).get("top", "0")).strip("0") != "":
            return m
    return next(iter(netlist["modules"].values()))


def replay(routed, prefix, netlist=None):
    """(placed, routes, skipped, unaddressed). A cell or net the packer made (a feed-through
    or constant LUT, named after a net) is addressed "@<cell>/<port>" through a netlist cell
    it connects to, because the bind re-packs it under another name (the boundary nets and
    the constant nets carry the bind's names there)."""
    m = top_module(routed)
    cells, nets = m["cells"], m["netnames"]
    if netlist is not None:
        src = top_module(netlist)
        known_cells, known_nets = set(src["cells"]), set(src["netnames"])
    else:
        known_cells, known_nets = set(cells), set(nets)
    def keeps_its_name(cn):
        # a netlist cell, or one the packer named after one ("<cell>$PACKED_CARRY4$"): the
        # bind's copy has the same name under the prefix. A name built from a net's does not.
        if cn in known_cells:
            return True
        i = cn.find("$", 1)
        while i != -1:
            if cn[:i] in known_cells:
                return True
            i = cn.find("$", i + 1)
        return False

    drivers, users, fabric_pins = {}, {}, {}
    for cn, c in cells.items():
        fab = is_fabric(c["type"])
        pd = c.get("port_directions", {})
        for p, bb in c.get("connections", {}).items():
            for b in bb:
                if not isinstance(b, int):
                    continue
                fabric_pins.setdefault(b, []).append(fab)
                (drivers if pd.get(p) == "output" else users).setdefault(b, []).append((cn, p))

    def address_via_users(bits):
        for b in bits:
            for cn, p in users.get(b, []):
                if keeps_its_name(cn):
                    return f"@{prefix}{cn}/{p}"
        return None

    placed, unaddressed = [], 0
    for cn, c in cells.items():
        bel = c.get("attributes", {}).get("NEXTPNR_BEL")
        if not (is_fabric(c["type"]) and bel):
            continue
        if keeps_its_name(cn):
            placed.append((prefix + cn, bel))
            continue
        pd = c.get("port_directions", {})
        outs = [b for p, bb in c.get("connections", {}).items() if pd.get(p) == "output"
                for b in bb if isinstance(b, int)]
        addr = address_via_users(outs)
        if addr is None:
            unaddressed += 1
        else:
            placed.append((addr, bel))
    routes, skipped = [], 0
    for nn, nv in nets.items():
        r = nv.get("attributes", {}).get("ROUTING")
        if not r or len(nv["bits"]) != 1 or not isinstance(nv["bits"][0], int):
            continue
        b = nv["bits"][0]
        pins = fabric_pins.get(b, [])
        if len(pins) < 2 or not all(pins):
            skipped += 1
            continue
        if nn in known_nets:
            routes.append((prefix + nn, r))
            continue
        drv = [(cn, p) for cn, p in drivers.get(b, []) if keeps_its_name(cn)]
        addr = f"@{prefix}{drv[0][0]}/{drv[0][1]}" if drv else address_via_users([b])
        if addr is None:
            unaddressed += 1
        else:
            routes.append((addr, r))
    return placed, routes, skipped, unaddressed


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gen", action="append", required=True,
                    help="<instance>:<routed json>:<synth netlist json> (the gen build's "
                         "--write output and its <wrapper>.json; names not in the netlist "
                         "are the packer's)")
    ap.add_argument("--preplaced", required=True)
    ap.add_argument("--prerouted", default=None)
    a = ap.parse_args()
    placed_all, routes_all = [], []
    for g in a.gen:
        inst, routed, netlist = g.split(":", 2)
        placed, routes, skipped, unaddressed = replay(
            json.load(open(routed)), inst + ".", json.load(open(netlist)))
        placed_all += placed
        routes_all += routes
        msg = f"[replay_gen] {inst}: {len(placed)} cells"
        if a.prerouted:
            msg += f", {len(routes)} routed nets ({skipped} left to the bind: IO, clock or constant pins)"
        if unaddressed:
            msg += f"; {unaddressed} packer-made cell(s)/net(s) with no netlist cell to address them by"
        print(msg)
    with open(a.preplaced, "w") as f:
        f.writelines(f"{c}\t{b}\n" for c, b in sorted(placed_all))
    if a.prerouted:
        with open(a.prerouted, "w") as f:
            f.writelines(f"{n}\t{r}\n" for n, r in sorted(routes_all))


if __name__ == "__main__":
    main()
