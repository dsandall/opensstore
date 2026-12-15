#!/usr/bin/env python3
"""pack_bind_obit.py — package a BIND RESULT as a super-gen obit (probe).

A bound design (`bind_routed.json`) is the same species as a routed gen: a packed
placed+routed nextpnr JSON with NEXTPNR_BEL + ROUTING_LOCS. freeze_gen.py can therefore
freeze it for a higher-level ("outer") bind — with ONE structural difference this tool
adapts: a gen's boundary wires are INTERNAL nets (the gen wrapper has no data ports, so
`net_bits_by_name` finds boundary FF outputs directly), while a bind result's boundary
is its REAL top-level IO ports. For an output port `jc`, the netname `jc[i]` is the
PAD-side net (OBUF.OUT -> PAD); the logic-side net (OBUF.IN) has an unrelated name
(`pass`, `u_genA.a_bus[0]`, ...). freeze_gen would expose the launch port on the
PAD-side net, whose only driver (the OBUF) it strips -> undriven boundary.

Adaptation (mirrors what a standalone gen build produces naturally):
  1. LAUNCH re-aliasing: for each launch role wire (an inner top output port), repoint
     the `w[i]` netname entries at the OBUF INPUT (logic-side) bits and drop the
     pad-side attributes. freeze_gen then exposes the port on the driven net.
  2. Boundary routing scrub: a gen's launch nets arrive UNROUTED (nothing consumes them
     standalone), so the bind always routes the boundary fresh. The inner bind DID route
     these nets (into the now-stripped OBUFs), so scrub their driver keys from the
     routing sidecar and their faithful ROUTING_LOCS — the outer bind routes the
     super-boundary fresh, exactly like any gen boundary. Counts are reported.
  3. CAPTURE re-aliasing (inner top data inputs, bonded via IBUF): repoint `w[i]` at
     the IBUF OUTPUT bits so freeze_gen's capture-cut rewires the real loads.
     (No capture ports exist in the first probe design — path untested on silicon.)

clk/rst need no adaptation: freeze_gen already derives the clock port from the stripped
BUFG's output and the reset from the stripped `...rst$...IBUF`'s output (same shape in a
bind result as in a standalone gen).

The obit is manifest-compatible with a gen obit (the bind consumes it unchanged). The
blackbox declaration is emitted directly from the adapted port table;
a packed netlist cannot round-trip through yosys. The content_address is derived from the inner bind's
recorded inputs (obit content addresses + glue synth key + arch), NOT from member
bytes. NOT published to the shared gen store (probe scope).

Usage (from the OUTER example dir):
  pack_bind_obit.py --inner-bind-dir ../two_gen_pipeline/build/opensstore-bind \
      --plan split_flow.json --partition super --out build/opensstore-super/super.obit

The inner bind must have been built with SPLIT_BIND_DUMP_STATE=<dir>/bind_state.json
so the routing sidecar pairs with bind_routed.json from ONE run.
"""
import argparse
import copy
import hashlib
import json
import os
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
_SPLIT_DIR = os.path.dirname(HERE)
for _p in (_SPLIT_DIR, os.path.join(_SPLIT_DIR, "gen")):
    if _p not in sys.path:
        sys.path.insert(0, _p)
from split_util import role_wires, sha256_file  # noqa: E402
# v1 obit-packing helpers; byte-identical to the gen obit packer's.
SCHEMA_VERSION = 1


def _rm(path):
    """Remove `path` whether it's a file or a directory (idempotent)."""
    if os.path.isdir(path) and not os.path.islink(path):
        shutil.rmtree(path)
    elif os.path.lexists(path):
        os.remove(path)


def emit_blackbox(ports, wrapper_top):
    """One `(* blackbox *) module <wrapper_top> (...)` from an ordered port table."""
    decls = []
    for name, info in ports.items():
        d = "input" if info["direction"] == "input" else "output"
        w = len(info["bits"])
        rng = f"[{w-1}:0] " if w > 1 else ""
        decls.append(f"    {d} wire {rng}{name}")
    return ("(* blackbox *)\nmodule %s (\n%s\n);\nendmodule\n"
            % (wrapper_top, ",\n".join(decls)))

OUTBUF_TYPES = {"IOB33_OUTBUF", "IOB18_OUTBUF", "OBUF", "OBUFT", "OUTBUF"}
INBUF_TYPES = {"IOB33_INBUF_EN", "IOB18_INBUF_EN", "IBUF", "INBUF_EN"}


def _dir_bits(cell, direction):
    pd = cell.get("port_directions", {})
    return [b for p, bb in cell.get("connections", {}).items()
            if pd.get(p) == direction for b in bb if isinstance(b, int)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--inner-bind-dir", required=True,
                    help="the inner example's build/opensstore-bind (needs bind_routed.json"
                         " + bind_state.json + bind_stats.json)")
    ap.add_argument("--plan", required=True, help="the OUTER split plan")
    ap.add_argument("--partition", required=True, help="outer partition id of the super-gen")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    bd = args.inner_bind_dir
    routed_p = f"{bd}/bind_routed.json"
    state_p = f"{bd}/bind_state.json"
    stats_p = f"{bd}/bind_stats.json"
    for p in (routed_p, state_p, stats_p):
        if not os.path.exists(p):
            raise SystemExit(f"[pack_bind_obit] missing {p}"
                             + (" — rebuild the inner bind with SPLIT_BIND_DUMP_STATE="
                                f"{bd}/bind_state.json" if p == state_p else ""))

    plan = json.load(open(args.plan))
    part = next(p for p in plan["partitions"] if p["partition_id"] == args.partition)
    wt = part["wrapper_top"]
    launch = role_wires(part, "launch")
    capture = role_wires(part, "capture")
    clk = (role_wires(part, "clock") or ["clk"])[0]
    rst = (role_wires(part, "reset") or ["rst"])[0]

    j = json.load(open(routed_p))
    mname, m = next(iter(j["modules"].items()))
    cells, nets, ports = m["cells"], m["netnames"], m["ports"]
    state = json.load(open(state_p))
    stats = json.load(open(stats_p))

    # Same-run pairing guard: every placed cell the sidecar knows must exist
    # in the routed JSON with the same BEL, else the two files are from different runs.
    mismatched = [cn for cn, bel in state["cells"].items()
                  if cells.get(cn, {}).get("attributes", {}).get("NEXTPNR_BEL") != bel]
    if mismatched:
        raise SystemExit(f"[pack_bind_obit] bind_state/bind_routed cell-BEL mismatch "
                         f"({len(mismatched)}/{len(state['cells'])} cells, e.g. "
                         f"{mismatched[0]!r}) — stale pair? Rebuild the inner bind with "
                         f"SPLIT_BIND_DUMP_STATE in ONE run.")

    # Boundary completeness contract: every inner top port must be declared in the
    # outer plan (launch/capture/clock/reset). An undeclared data port would leave its
    # logic net's reused routing pointing into a stripped IO buffer's site — a dangling
    # frozen branch the outer router never asked for.
    undeclared = sorted(set(ports) - set(launch) - set(capture) - {clk, rst})
    if undeclared:
        raise SystemExit(f"[pack_bind_obit] inner top ports not declared in the outer "
                         f"plan partition {args.partition!r}: {undeclared} — declare "
                         f"each as launch/capture (or clock/reset)")

    # driver map: bit -> (cell, port) for scrubbing sidecar keys.
    drv = {}
    for cn, c in cells.items():
        pd = c.get("port_directions", {})
        for p, bb in c.get("connections", {}).items():
            if pd.get(p) == "output":
                for b in bb:
                    if isinstance(b, int):
                        drv[b] = (cn, p)

    def netname_entries(w, width):
        """The netname entries for port wire w: 'w' scalar or 'w[i]' per bit."""
        if width == 1 and w in nets:
            return [(w, 0)]
        return [(f"{w}[{i}]", i) for i in range(width)]

    scrubbed_keys, scrubbed_locs = [], 0
    port_table = {}

    # ── launch: re-alias port netnames onto the OBUF input (logic-side) bits ──────
    for w in launch:
        if w not in ports or ports[w]["direction"] != "output":
            raise SystemExit(f"[pack_bind_obit] launch wire {w!r} is not an output port "
                             f"of the inner top (ports: {list(ports)})")
        pad_bits = ports[w]["bits"]
        logic_bits = []
        for b in pad_bits:
            ob = next((c for c in cells.values()
                       if c["type"] in OUTBUF_TYPES and b in _dir_bits(c, "output")), None)
            if ob is None:
                raise SystemExit(f"[pack_bind_obit] no output buffer drives {w} bit {b} "
                                 "(unexpected inner IO topology)")
            ins = _dir_bits(ob, "input")
            if len(ins) != 1:
                raise SystemExit(f"[pack_bind_obit] output buffer for {w} bit {b} has "
                                 f"{len(ins)} input bits (want 1)")
            logic_bits.append(ins[0])
        for (nn, i) in netname_entries(w, len(pad_bits)):
            nets[nn] = {"bits": [logic_bits[i]], "attributes": {}}
        port_table[w] = {"direction": "output", "bits": logic_bits}
        # scrub the logic net's inner routing (it ended at the stripped OBUF): drop the
        # sidecar key so freeze_gen --reuse-routing routes the super-boundary fresh.
        for lb in logic_bits:
            d = drv.get(lb)
            key = "%s|%s" % d if d else None
            if key and key in state["routing"]:
                del state["routing"][key]
                scrubbed_keys.append(key)
        for nn, nv in nets.items():
            if any(b in logic_bits for b in nv.get("bits", [])):
                if nv.get("attributes", {}).pop("ROUTING_LOCS", None) is not None:
                    scrubbed_locs += 1

    # ── capture: re-alias port netnames onto the IBUF output bits ─────────────────
    for w in capture:
        if w not in ports or ports[w]["direction"] != "input":
            raise SystemExit(f"[pack_bind_obit] capture wire {w!r} is not an input port "
                             f"of the inner top")
        pad_bits = ports[w]["bits"]
        logic_bits = []
        for b in pad_bits:
            ib = next((c for c in cells.values()
                       if c["type"] in INBUF_TYPES and b in _dir_bits(c, "input")), None)
            if ib is None:
                raise SystemExit(f"[pack_bind_obit] no input buffer reads {w} bit {b}")
            outs = _dir_bits(ib, "output")
            if len(outs) != 1:
                raise SystemExit(f"[pack_bind_obit] input buffer for {w} bit {b} has "
                                 f"{len(outs)} output bits (want 1)")
            logic_bits.append(outs[0])
        for (nn, i) in netname_entries(w, len(pad_bits)):
            nets[nn] = {"bits": [logic_bits[i]], "attributes": {}}
        port_table[w] = {"direction": "input", "bits": logic_bits}
        # the IBUF->loads net was routed from the (stripped) IBUF; scrub like launch.
        for lb in logic_bits:
            d = drv.get(lb)
            key = "%s|%s" % d if d else None
            if key and key in state["routing"]:
                del state["routing"][key]
                scrubbed_keys.append(key)
        for nn, nv in nets.items():
            if any(b in logic_bits for b in nv.get("bits", [])):
                if nv.get("attributes", {}).pop("ROUTING_LOCS", None) is not None:
                    scrubbed_locs += 1

    port_table[clk] = {"direction": "input", "bits": [0]}
    port_table[rst] = {"direction": "input", "bits": [0]}

    total_keys = len(state["routing"]) + len(scrubbed_keys)
    print(f"[pack_bind_obit] {args.partition}: boundary scrub — "
          f"{len(scrubbed_keys)}/{total_keys} sidecar routing keys dropped "
          f"({scrubbed_locs} faithful ROUTING_LOCS attrs), {len(state['routing'])} kept; "
          f"launch={launch} capture={capture}")

    # ── write members ──────────────────────────────────────────────────────────────
    tmp = args.out + ".tmp"
    _rm(tmp)
    os.makedirs(tmp)
    routed_out = f"{tmp}/{wt}_routed.json"
    json.dump(j, open(routed_out, "w"))
    json.dump(state, open(f"{tmp}/gen_state.json", "w"))
    bman = {"partition_id": args.partition, "kind": "super_gen_bind_result",
            "inner_top": stats["top"], "ports": {
                w: {"direction": v["direction"], "width": len(v["bits"])}
                for w, v in port_table.items()}}
    json.dump(bman, open(f"{tmp}/boundary_manifest.json", "w"), indent=1, sort_keys=True)
    blackbox = emit_blackbox(port_table, wt)
    open(f"{tmp}/{wt}_blackbox.v", "w").write(blackbox)

    # content address: the inner bind is a pure function of {inner gen obits, glue
    # synth key, xdc/plan (folded into the glue key via bind_top.v), arch}. Hash those
    # recorded identities — the same spirit as gen_content_address (spec, not bytes).
    ca_inputs = {
        "kind": "super_gen_bind_result",
        "inner_obits": {pid: ob["content_address"]
                        for pid, ob in stats.get("obit", {}).items()},
        "glue_key": (open(f"{bd}/glue_mapped.key").read().strip()
                        if os.path.exists(f"{bd}/glue_mapped.key") else ""),
        "arch": state.get("arch"),
        "wrapper_top": wt,
        "boundary": bman["ports"],
    }
    ca = hashlib.sha256(json.dumps(ca_inputs, sort_keys=True).encode()).hexdigest()

    members = {os.path.basename(p): sha256_file(p)
               for p in (routed_out, f"{tmp}/gen_state.json",
                         f"{tmp}/boundary_manifest.json", f"{tmp}/{wt}_blackbox.v")}
    manifest = {
        "version": SCHEMA_VERSION,
        "partition_id": args.partition,
        "wrapper_top": wt,
        "arch": state.get("arch"),
        "members": members,
        "provenance": {**ca_inputs,
                       "inner_bind_fasm_sha256": (sha256_file(f"{bd}/bind.fasm")
                                                  if os.path.exists(f"{bd}/bind.fasm") else ""),
                       "scrubbed_boundary_routing_keys": sorted(scrubbed_keys)},
        "content_address": ca,
    }
    json.dump(manifest, open(f"{tmp}/obit_manifest.json", "w"), indent=2, sort_keys=True)
    _rm(args.out)
    os.makedirs(os.path.dirname(args.out) or ".", exist_ok=True)
    os.replace(tmp, args.out)
    print(f"[pack_bind_obit] {args.partition}: {len(members) + 1} members, "
          f"content_address={ca[:16]}… -> {args.out} (not store-published: probe)")


if __name__ == "__main__":
    main()
