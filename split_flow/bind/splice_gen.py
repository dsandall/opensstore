#!/usr/bin/env python3
"""splice_gen.py — the himbaechel bind netlist.

The legacy fork imports each gen PACKED, placed and routed (--import-frozen, freeze_gen.py).
openXC7/nextpnr himbaechel has no frozen import: instead the bind re-packs every gen from its
own pre-pack synth netlist, and pins the gen build's placement and routing by name
(-o preplaced / -o prerouted, written by replay_gen.py). So the names must survive: this
script splices each gen's mapped netlist (the gen build's <wrapper>.json, yosys output)
into the glue design in place of the glue's blackbox instance of the wrapper, with every
gen cell and internal net renamed "<instance>." + its gen-build name. Nothing is
re-synthesised.

The wrapper becomes a port-level gen the same way freeze_gen.py does it on the packed
netlist:
  1. strip the standalone IO and global clock buffers (the bind's top owns them);
  2. launch wires (the gen drives them) become outputs on their own nets; capture wires are
     CUT: the gen's loads move to a fresh "<wire>_i" input, the wrapper's stimulus is left
     driving nothing; clk is the stripped BUFG's output, rst the stripped IBUF's output;
  3. cells whose outputs nothing consumes are pruned, iteratively (the stimulus cone).
Then each port bit is joined to the glue net the instance connects it to.

Usage:
  splice_gen.py --glue glue_mapped.json --plan split_flow.json --top <top>
                --gen <pid>:<instance>:<wrapper>:<wrapper json> [--gen ...] --out bind_in.json
"""
import argparse
import json
import os
import re
import sys

_SPLIT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _SPLIT_DIR not in sys.path:
    sys.path.insert(0, _SPLIT_DIR)
from split_util import role_wires  # noqa: E402

# yosys' xilinx IO and global clock primitives (iopadmap, clkbufmap)
IO_TYPES = {"IBUF", "IBUFG", "OBUF", "OBUFT", "IOBUF", "IBUFDS", "OBUFDS"}
CLKBUF_TYPES = {"BUFG", "BUFGCTRL", "BUFGCE", "BUFH", "BUFHCE"}


def top_module(netlist, name=None):
    mods = netlist["modules"]
    if name is not None:
        return name, mods[name]
    for n, m in mods.items():
        if str(m.get("attributes", {}).get("top", "0")).strip("0") != "":
            return n, m
    raise SystemExit("[splice_gen] netlist has no top module")


def net_bits_by_name(module, names):
    """{wire: [bits]} for each logical wire name, buses expanded in index order."""
    out = {}
    for nm in names:
        members = []
        for net, nv in module["netnames"].items():
            if net == nm:
                members.append((-1, nv["bits"]))
            else:
                m = re.fullmatch(re.escape(nm) + r"\[(\d+)\]", net)
                if m:
                    members.append((int(m.group(1)), nv["bits"]))
        bits = [b for _, bb in sorted(members) for b in bb]
        if bits:
            out[nm] = bits
    return out


def outputs(cell):
    pd = cell.get("port_directions", {})
    return [b for p, bb in cell.get("connections", {}).items() if pd.get(p) == "output"
            for b in bb if isinstance(b, int)]


def gen_ports(m, part):
    """Turn the wrapper module `m` (in place) into the port-level gen; returns its ports
    {name: {"direction", "bits"}} and the number of cells pruned."""
    cells = m["cells"]
    clk = (role_wires(part, "clock") or ["clk"])[0]
    rst = (role_wires(part, "reset") or ["rst"])[0]
    launch = role_wires(part, "launch")
    capture = role_wires(part, "capture")
    pad_bits = {nm: pv["bits"] for nm, pv in m.get("ports", {}).items()}

    fresh = 1 + max([b for c in cells.values() for bb in c.get("connections", {}).values()
                     for b in bb if isinstance(b, int)] +
                    [b for nv in m["netnames"].values() for b in nv["bits"] if isinstance(b, int)] +
                    [b for bb in pad_bits.values() for b in bb if isinstance(b, int)] + [0])

    clk_bits, rst_bits = [], []
    for cn in [cn for cn, c in cells.items() if c["type"] in IO_TYPES | CLKBUF_TYPES]:
        c = cells.pop(cn)
        ins = [b for p, bb in c["connections"].items()
               if c.get("port_directions", {}).get(p) == "input" for b in bb]
        if c["type"] in CLKBUF_TYPES:
            clk_bits += outputs(c)
        elif any(b in pad_bits.get(rst, []) for b in ins):
            rst_bits += outputs(c)

    ports = {}
    for nm, bits in net_bits_by_name(m, launch).items():
        ports[nm] = {"direction": "output", "bits": bits}
    for nm, bits in net_bits_by_name(m, capture).items():
        new = list(range(fresh, fresh + len(bits)))
        fresh += len(bits)
        remap = dict(zip(bits, new))
        for c in cells.values():
            pd = c.get("port_directions", {})
            for p, bb in c["connections"].items():
                if pd.get(p) == "input":
                    c["connections"][p] = [remap.get(x, x) for x in bb]
        ports[nm + "_i"] = {"direction": "input", "bits": new}
    if clk_bits:
        ports[clk] = {"direction": "input", "bits": sorted(set(clk_bits))}
    if rst_bits:
        ports[rst] = {"direction": "input", "bits": rst_bits}

    pruned = 0
    while True:
        cons = {b for pv in ports.values() if pv["direction"] == "output" for b in pv["bits"]}
        for c in cells.values():
            pd = c.get("port_directions", {})
            for p, bb in c["connections"].items():
                if pd.get(p) == "input":
                    cons.update(x for x in bb if isinstance(x, int))
        dead = [cn for cn, c in cells.items() if outputs(c) and not any(b in cons for b in outputs(c))]
        if not dead:
            break
        for cn in dead:
            del cells[cn]
        pruned += len(dead)
    return ports, pruned


def splice(glue, top, gens, plan):
    """gens: [(pid, instance, wrapper_top, wrapper netlist)] (the instance and wrapper as the
    bind resolved them: a selector plan names neither). Returns the glue netlist with each
    gen spliced in."""
    tname, t = top_module(glue, top)
    parts = {p["partition_id"]: p for p in plan["partitions"]}
    nb = 1 + max([b for c in t["cells"].values() for bb in c.get("connections", {}).values()
                  for b in bb if isinstance(b, int)] +
                 [b for nv in t["netnames"].values() for b in nv["bits"] if isinstance(b, int)] + [0])
    report = []
    for pid, inst, wt, wnet in gens:
        part = parts[pid]
        if inst not in t["cells"] or t["cells"][inst]["type"] != wt:
            raise SystemExit(f"[splice_gen] {pid}: the glue has no instance '{inst}' of {wt}")
        _, m = top_module(wnet, wt)
        ports, pruned = gen_ports(m, part)
        conn = t["cells"].pop(inst)["connections"]
        bitmap = {}
        for pn, pv in ports.items():
            if pn not in conn:
                if pv["direction"] == "input":
                    raise SystemExit(f"[splice_gen] {pid}: input port '{pn}' is not connected in the glue")
                continue          # an output the glue does not read
            outer = conn[pn]
            if len(outer) != len(pv["bits"]):
                raise SystemExit(f"[splice_gen] {pid}: port '{pn}' is {len(pv['bits'])} bits in the "
                                 f"gen, {len(outer)} in the glue")
            for inner, o in zip(pv["bits"], outer):
                if inner in bitmap and bitmap[inner] != o:
                    raise SystemExit(f"[splice_gen] {pid}: gen bit {inner} joins two glue nets")
                bitmap[inner] = o

        def mapbit(b):
            nonlocal nb
            if not isinstance(b, int):
                return b
            if b not in bitmap:
                bitmap[b] = nb
                nb += 1
            return bitmap[b]

        port_bits = set(bitmap)       # before internal bits are added
        pre = inst + "."
        for cn, c in m["cells"].items():
            c = dict(c)
            c["connections"] = {p: [mapbit(b) for b in bb] for p, bb in c["connections"].items()}
            t["cells"][pre + cn] = c
        # internal nets keep their gen-build names (prefixed), so -o prerouted finds them; a
        # name on a port bit is not carried: that net is the glue's, under the glue's name
        for nn, nv in m["netnames"].items():
            if any(b in port_bits for b in nv["bits"] if isinstance(b, int)):
                continue
            bits = [mapbit(b) if isinstance(b, int) else b for b in nv["bits"]]
            t["netnames"][pre + nn] = dict(nv, bits=bits)
        report.append({"partition_id": pid, "instance": inst, "cells": len(m["cells"]),
                       "pruned": pruned, "ports": sorted(ports)})
    # the wrapper blackboxes are no longer instantiated
    for _pid, _inst, wt, _ in gens:
        glue["modules"].pop(wt, None)
    return glue, report


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--glue", required=True)
    ap.add_argument("--plan", required=True)
    ap.add_argument("--top", required=True)
    ap.add_argument("--gen", action="append", default=[],
                    help="<partition_id>:<instance>:<wrapper top>:<wrapper json>")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    glue = json.load(open(a.glue))
    plan = json.load(open(a.plan))
    gens = []
    for g in a.gen:
        pid, inst, wt, path = g.split(":", 3)
        gens.append((pid, inst, wt, json.load(open(path))))
    out, report = splice(glue, a.top, gens, plan)
    with open(a.out, "w") as f:
        json.dump(out, f)
    for r in report:
        print(f"[splice_gen] {r['partition_id']} -> '{r['instance']}.': {r['cells']} cells "
              f"({r['pruned']} stimulus cells pruned), ports {','.join(r['ports'])}")


if __name__ == "__main__":
    main()
