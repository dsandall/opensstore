#!/usr/bin/env python3
"""freeze_gen.py — turn a gen's POST-PACK placed+routed JSON into a frozen ".o"
module for native import by bind.

The gen build `--write`s its packed routed.json (module_gen.mk): every cell is
a placed packed primitive (SLICE_LUTX/SLICE_FFX/CARRY4/RAMB*/DSP48*) with NEXTPNR_BEL
+ BEL_STRENGTH, every net carries ROUTING_LOCS ({tile,index} faithful routing).
That artifact still describes a STANDALONE design: its boundary signals are bonded to
real IOB/PAD pins and its clock runs through a BUFGCTRL. To import it next to a glue
in one nextpnr pass we must, WITHOUT re-deriving any gen logic:

  1. strip the standalone IO + clock buffers (PAD / IOB* / BUFG*) — the bind's top owns
     clocking and the boundary becomes internal nets;
  2. expose the boundary signals (+ clk/rst) as module PORTS so the glue can wire to
     them (a yosys `expose` on the packed netlist, which yosys itself can't read);
  3. DROP routing on the clock net(s): the bind rebuilds the clock tree globally, so a
     frozen gen must freeze its SIGNAL routing + placement only, not its clock routing;
  4. tag every surviving cell X_FROZEN (so the packer's frozen guard leaves it alone) and
     pin BEL_STRENGTH=LOCKED so attributesToArchInfo re-binds the placement immovably.

Usage:
  freeze_gen.py --routed <gen>_wrapper_routed.json --plan split_flow.json \
                --partition genA --out frozen_genA.json
"""
import argparse
import json
import os
import re
import sys

import arch_identity

_SPLIT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _SPLIT_DIR not in sys.path:
    sys.path.insert(0, _SPLIT_DIR)
from split_util import role_wires  # noqa: E402

# Standalone IO / clock-buffer primitive types to strip (the top owns these in the bind).
IO_TYPES = {"PAD", "IOB33", "IOB33_INBUF_EN", "IOB33_OUTBUF", "IOB18", "IOB18_INBUF_EN",
            "IOB18_OUTBUF", "OBUF", "IBUF", "OBUFT", "INBUF_EN", "OUTBUF"}
CLKBUF_TYPES = {"BUFGCTRL", "BUFG", "BUFH", "BUFHCE", "BUFGCE", "BUFGCTRL_BUFGCTRL"}
LOCKED = 4  # PlaceStrength::STRENGTH_LOCKED


def b32(v):
    """yosys/nextpnr serialise small int attrs as 32-bit binary strings."""
    return format(v & 0xFFFFFFFF, "032b")


def net_bits_by_name(module, names):
    """Map each logical wire name to the set of net bits carrying it, expanding buses
    (a_bus -> a_bus[0..n]). Returns {portname: [bits...]} preserving index order."""
    out = {}
    for nm in names:
        bits = []
        # exact scalar net, or bus members nm[0], nm[1], ...
        members = []
        for net, nv in module["netnames"].items():
            if net == nm:
                members.append((-1, nv["bits"]))
            else:
                m = re.fullmatch(re.escape(nm) + r"\[(\d+)\]", net)
                if m:
                    members.append((int(m.group(1)), nv["bits"]))
        for _, bb in sorted(members):
            bits.extend(bb)
        if bits:
            out[nm] = bits
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--routed", required=True)
    ap.add_argument("--plan", required=True)
    ap.add_argument("--partition", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--gen-state", default=None,
                    help="gen_state.json with INT-only routing (dump_routing.py); default "
                         "<dir-of-routed>/gen_state.json. Used only with --reuse-routing.")
    ap.add_argument("--reuse-routing", action="store_true",
                    help="EXPERIMENTAL (Job A): keep the gen's signal routing "
                         "(rewritten INT-only). Default OFF -> placement-frozen, route fresh: "
                         "pinned gen routing conflicts with the glue's optimal routing and "
                         "yielding does not always converge on multi-gen designs. Placement "
                         "freeze alone binds 0-overuse and is the robust default.")
    ap.add_argument("--const-freeze", action="store_true",
                    help="Keep the gen's constant network ($PACKER_GND/VCC + feed-throughs) "
                         "FROZEN with faithful (site-inclusive) routing, instead of folding it "
                         "to literals for the bind to re-tie. Needed for dense gens where the "
                         "bind can't fresh-route VCC/GND to frozen site-input ties (CPU cores). "
                         "Safe only for SINGLE-gen binds (multi-gen collides on the PSEUDO "
                         "singleton BEL); bind_build sets it when len(partitions)==1.")
    ap.add_argument("--fuzzy-hops", type=int, default=None,
                    help="FUZZY BOUNDARIES: ripup depth in PACKED-NETLIST hops "
                         "from the boundary edge — 1 = only the boundary regs themselves, "
                         "2 = one level deeper, etc. "
                         "BFS from the boundary nets (launch + capture; never THROUGH "
                         "clk/rst/const) and mark SLICE_LUTX/SLICE_FFX cells within N "
                         "hops: their cached BEL becomes a WEAK placement HINT (placer "
                         "may move them) instead of LOCKED, and their nets' cached "
                         "routing is DEFERRED — the bind's fuzzy_rebind pre-route hook "
                         "reapplies it only if every hinted cell stayed put. Unset = "
                         "off (all cells LOCKED, exactly the pre-behavior).")
    ap.add_argument("--faithful-reuse", action="store_true",
                    help="Reuse the gen's COMPLETE faithful routing (every wire incl. site "
                         "hops + constants), route fresh only the boundary launch + clock. "
                         "Implies --const-freeze. Seeds signals+constants on the SAME (gen) "
                         "LUT-input pins so they agree; the router deviates under the tunable "
                         "SPLIT_REUSE_PENALTY. Contrast INT-only reuse, which re-picks signal "
                         "pins and clashes with frozen const pins.")
    args = ap.parse_args()
    if args.faithful_reuse:
        args.reuse_routing = True
        args.const_freeze = True

    def is_const_net(name):
        return "$PACKER_GND_NET" in name or "$PACKER_VCC_NET" in name

    plan = json.load(open(args.plan))
    part = next(p for p in plan["partitions"] if p["partition_id"] == args.partition)
    clk = (role_wires(part, "clock") or ["clk"])[0]
    rst = (role_wires(part, "reset") or ["rst"])[0]
    launch = role_wires(part, "launch")    # gen drives these out -> output ports
    capture = role_wires(part, "capture")  # gen reads these in  -> input ports

    j = json.load(open(args.routed))
    mname, m = next(iter(j["modules"].items()))
    cells, nets, ports = m["cells"], m["netnames"], m.setdefault("ports", {})

    def maxbit():
        """Highest numeric bit in the complete source module.

        Fresh capture-port bits must be disjoint from *all* source identities, including
        nets which become ports after their standalone I/O driver is stripped.  Looking
        only at surviving cells could reuse a reset/clock bit once constant folding removed
        the previous maximum, and native import would then unify the colliding ports.
        """
        mx = 0
        for c in cells.values():
            for bb in c.get("connections", {}).values():
                for b in bb:
                    if isinstance(b, int) and b > mx:
                        mx = b
        for nv in nets.values():
            for b in nv.get("bits", []):
                if isinstance(b, int) and b > mx:
                    mx = b
        for pv in ports.values():
            for b in pv.get("bits", []):
                if isinstance(b, int) and b > mx:
                    mx = b
        return mx

    # Take the watermark before stripping I/O/clock/constant cells or pruning netnames.
    # Deleted identities remain reserved for this transformation.
    fresh_bit = maxbit() + 1

    def drivers_of(bit):
        """cells whose OUTPUT port drives this bit (uses port_directions)."""
        out = []
        for cn, c in cells.items():
            pd = c.get("port_directions", {})
            for p, bb in c.get("connections", {}).items():
                if pd.get(p) == "output" and bit in bb:
                    out.append((cn, p))
        return out

    # 1. EXTERNAL clock = the net(s) driven by the standalone clock buffer(s) (BUFGCTRL...).
    #    Only this is exposed as the clk PORT and has its routing dropped (the bind rebuilds
    #    the clock tree). A gen may also have INTERNAL generated clocks (e.g. otter's divided
    #    sclk, driven by a gen FF) -- those are NOT ports; they stay frozen with their routing
    #    so the bind doesn't have to (and can't) re-derive them.
    clk_bits = set()
    for c in cells.values():
        if c["type"] in CLKBUF_TYPES:
            for p, bits in c.get("connections", {}).items():
                if c.get("port_directions", {}).get(p) == "output":
                    clk_bits.update(b for b in bits if isinstance(b, int))

    # 2. strip standalone IO + clock-buffer cells. For INPUT buffers (IBUF/IOB_INBUF), the
    # gen LOGIC consumes the buffer's OUTPUT net, not the bonded PAD net -- e.g. the otter's
    # reset is rst PAD -> IBUF -> `unused_rst` (IBUF out) -> CPU FF resets. So record each
    # stripped input buffer's output net, keyed by the role keyword in its $iopadmap name,
    # so §3 can expose the role PORT on that internal net (mirrors clk = BUFG output).
    # Without it `unused_rst` is undriven and every gen FF has a floating reset.
    inbuf_out = {}   # role keyword (e.g. "rst") -> [internal output bits]
    stripped = [cn for cn, c in cells.items() if c["type"] in IO_TYPES or c["type"] in CLKBUF_TYPES]
    for cn in stripped:
        c = cells[cn]
        out_bits = [b for p, bb in c.get("connections", {}).items()
                    if c.get("port_directions", {}).get(p) == "output"
                    for b in bb if isinstance(b, int)]
        if out_bits:
            inbuf_out[cn] = out_bits   # keyed by full name; matched by substring in §3
        del cells[cn]

    def role_inbuf_bits(role):
        """Internal net driven by the stripped input buffer for `role` (by $iopadmap name)."""
        for cn, bits in inbuf_out.items():
            if ("$iopadmap" in cn or "IBUF" in cn) and (role + "$") in cn:
                return bits
        return None

    # 2b. fold the gen's constant network to literal "0"/"1": the PSEUDO_GND/VCC sources
    # (global singleton BELs -> would collide between gens) and the $PACKER_*_NET feed-
    # through LUTs that distribute them. The bind's pack_constants then builds ONE global
    # GND/VCC and ties these pins. Open: this is correct for LUT-logic gens but DROPS the
    # A6=VCC site-tie a LUT5-at-6LUT needs, so designs with such ties (aes_gen) fail
    # "No wire for A6" unless --const-freeze keeps the constant network.
    const_of = {"PSEUDO_GND": "0", "GND": "0", "PSEUDO_VCC": "1", "VCC": "1"}

    const_bits_map = {}
    for cn in ([] if args.const_freeze else
               [c for c, v in cells.items() if v["type"] in const_of]):
        c = cells[cn]
        lit = const_of[c["type"]]
        for p, bits in c.get("connections", {}).items():
            if c.get("port_directions", {}).get(p) == "output":
                for b in bits:
                    const_bits_map[b] = lit
        del cells[cn]
    if const_bits_map:
        for c in cells.values():
            for p, bits in c.get("connections", {}).items():
                c["connections"][p] = [const_bits_map.get(b, b) for b in bits]
        for net in [n for n, nv in nets.items() if any(b in const_bits_map for b in nv["bits"])]:
            del nets[net]

    # 3. ports. Launch wires (gen drives them) -> output ports on their existing nets.
    #    Capture wires are CUT (= yosys `expose -cut`): the standalone wrapper drives them
    #    with stimulus logic that the gen consumes; we rewire the gen's CONSUMER pins onto a
    #    fresh `<wire>_i` input port and leave the stimulus driving dead nets (pruned in §5).
    launch_bits = net_bits_by_name(m, launch)
    capture_bits = net_bits_by_name(m, capture)
    ports.clear()  # drop the standalone PAD-bonded ports; rebuild from roles
    for nm, bits in launch_bits.items():
        ports[nm] = {"direction": "output", "bits": bits}
    nb = fresh_bit
    for nm, bits in capture_bits.items():
        fresh = list(range(nb, nb + len(bits)))
        nb += len(bits)
        for old, new in zip(bits, fresh):
            for c in cells.values():               # rewire only the LOADS (input pins)
                pd = c.get("port_directions", {})
                for p, bb in c.get("connections", {}).items():
                    if pd.get(p) == "input":
                        c["connections"][p] = [new if x == old else x for x in bb]
        ports[nm + "_i"] = {"direction": "input", "bits": fresh}
    if clk_bits:
        ports[clk] = {"direction": "input", "bits": sorted(clk_bits)}
    # rst PORT must drive the net the gen logic actually resets on -- the stripped rst
    # IBUF's OUTPUT (e.g. `unused_rst`), not the bonded PAD net. Fall back to the named net.
    rb = role_inbuf_bits(rst) or net_bits_by_name(m, [rst]).get(rst)
    if rb:
        ports[rst] = {"direction": "input", "bits": rb}

    # 4. routing: KEEP ROUTING_LOCS on signal nets; DROP it on clock nets (bind reroutes).
    dropped_clk_routing = 0
    for net, nv in nets.items():
        if any(b in clk_bits for b in nv["bits"]):
            for k in ("ROUTING_LOCS", "ROUTING"):
                if nv.get("attributes", {}).pop(k, None) is not None and k == "ROUTING_LOCS":
                    dropped_clk_routing += 1

    # 5. prune ONLY genuinely-dead cells — those whose every output net is consumed by
    #    nothing — iteratively (the standalone stimulus cone that exclusively fed the now-cut
    #    capture inputs collapses; opt_clean already ran in the gen build, so nothing else is
    #    dead). Do NOT prune to the backward cone of the output ports: that drops internal
    #    STATE (e.g. register-file distributed RAM) that doesn't feed the exposed outputs.
    def consumed_bits():
        cons = {b for pv in ports.values() if pv["direction"] == "output"
                for b in pv["bits"] if isinstance(b, int)}
        for c in cells.values():
            pd = c.get("port_directions", {})
            for p, bb in c.get("connections", {}).items():
                if pd.get(p) == "input":
                    cons.update(x for x in bb if isinstance(x, int))
        return cons

    pruned = []
    while True:
        cons = consumed_bits()
        dead = []
        for cn, c in cells.items():
            pd = c.get("port_directions", {})
            outs = [x for p, bb in c.get("connections", {}).items() if pd.get(p) == "output"
                    for x in bb if isinstance(x, int)]
            if outs and not any(b in cons for b in outs):  # has outputs, none consumed
                dead.append(cn)
        if not dead:
            break
        for cn in dead:
            del cells[cn]
        pruned += dead
    # drop netnames now dangling (no surviving cell connects their bits).
    used = {x for c in cells.values() for bb in c.get("connections", {}).values()
            for x in bb if isinstance(x, int)} | {b for pv in ports.values() for b in pv["bits"] if isinstance(b, int)}
    for net in [n for n, nv in nets.items() if not any(b in used for b in nv["bits"])]:
        del nets[net]

    # 5b. routing reuse: rewrite ROUTING_LOCS to the gen's INT-ONLY routing (gen_state.json,
    # from getNetRoutingLocs/dump_routing.py). The faithful all-wires form (archInfoToAttributes)
    # includes permutable LUT-input SITE hops; reusing those makes two independently-routed
    # frozen gens collide on one site wire -> unresolvable overuse. The INT-only
    # dump drops them (the bind re-routes the short site hop into the right pin). gen_state is
    # keyed by driver cell|port in the gen's OWN namespace (same run -> stable match). Records
    # are 4-field "wt,wi,pt,pi;"; append STRONG(2) for the 5-field ROUTING_LOCS reload format.
    gs_path = args.gen_state or os.path.join(os.path.dirname(args.routed), "gen_state.json")
    int_routing = {}
    if args.reuse_routing:
        if not os.path.exists(gs_path):
            raise SystemExit(f"[freeze_gen] --reuse-routing requested but gen_state is missing: {gs_path}")
        gs = json.load(open(gs_path))
        arch_identity.assert_matches(gs.get("arch"), who="freeze_gen")
        int_routing = gs.get("routing", {})
        if not int_routing:
            raise SystemExit(f"[freeze_gen] --reuse-routing requested but gen_state has no routing: {gs_path}")
    rewired = dropped = 0
    if args.faithful_reuse:
        # Keep every net's faithful ROUTING_LOCS (all wires incl. site hops + constants);
        # drop only the boundary LAUNCH nets (their gen routing ended at the stripped OBUF/
        # PAD -> dangling). Clock routing was dropped in step 4; capture nets are fresh `_i`
        # ports. Signals + constants keep the gen's coherent LUT-input pin assignment, so
        # they don't clash the way INT-only-signal-vs-faithful-const reuse does.
        launch_set = {b for bits in launch_bits.values() for b in bits}
        for nv in nets.values():
            if any(b in launch_set for b in nv["bits"]):
                for k in ("ROUTING_LOCS", "ROUTING"):
                    nv.get("attributes", {}).pop(k, None)
            elif "ROUTING_LOCS" in nv.get("attributes", {}):
                rewired += 1
    elif not args.reuse_routing:
        # placement-frozen default: drop reused routing -> the bind routes fresh
        # (placement is locked via NEXTPNR_BEL; binds 0-overuse). With --const-freeze the
        # constant nets keep their faithful routing so VCC/GND site-ties aren't re-routed.
        for nm, nv in nets.items():
            if args.const_freeze and is_const_net(nm):
                continue
            for k in ("ROUTING_LOCS", "ROUTING"):
                nv.get("attributes", {}).pop(k, None)
    elif int_routing:
        # bit -> (driver_cell_name, driver_port)
        drv = {}
        for cn, c in cells.items():
            pd = c.get("port_directions", {})
            for p, bb in c.get("connections", {}).items():
                if pd.get(p) == "output":
                    for b in bb:
                        if isinstance(b, int):
                            drv[b] = (cn, p)
        for nm, nv in nets.items():
            a = nv.get("attributes", {})
            if "ROUTING_LOCS" not in a:
                continue
            # CONST nets get INT+sink too (not faithful): the constants' full faithful mux
            # path over-claims LUT-input site wires and clashes with the sink-pinned signals.
            d = next((drv.get(b) for b in nv["bits"] if drv.get(b)), None)
            locs = int_routing.get("%s|%s" % d) if d else None
            if locs:
                a["ROUTING_LOCS"] = ";".join(r + ",2" for r in locs.split(";") if r) + ";"
                rewired += 1
            else:
                del a["ROUTING_LOCS"]   # no INT dump (boundary) -> route fresh
                dropped += 1

    # Always drop the name-based ROUTING attr from frozen nets: the bind reloads routing via
    # ROUTING_LOCS ({tile,index}); if a net kept only the name form (e.g. clock, or a reuse
    # no-match), attributesToArchInfo would fall to the getPipByName path which aborts on this
    # fork (-- e.g. "GCLK_B3->..." has no '.'). render uses the gen's own routed.json.
    for nv in nets.values():
        nv.get("attributes", {}).pop("ROUTING", None)

    # 5c. A LUT placed at a *5LUT bel cannot carry an A6 port -- a 5LUT bel has no A6
    # pin (getBelPinWire returns nothing -> "No wire found for port A6"). The gen's pack
    # left A6=VCC on such LUT5s as a slice-config artifact (the O6-passes-O5 tie); it is
    # not a routable connection. Strip A6 (+ its X_ORIG_PORT) from 5LUT-bel cells so the
    # bind doesn't try to route a constant to a non-existent pin.
    a6strip = 0
    for c in cells.values():
        bel = c.get("attributes", {}).get("NEXTPNR_BEL", "")
        if bel.endswith("5LUT") and "A6" in c.get("connections", {}):
            del c["connections"]["A6"]
            c.get("port_directions", {}).pop("A6", None)
            c.get("attributes", {}).pop("X_ORIG_PORT_A6", None)
            a6strip += 1

    # 6. freeze every surviving cell: X_FROZEN + LOCKED placement. FROZEN_ORIG_BEL is
    # the IMMUTABLE load-time bel for EVERY frozen cell: Arch::place()
    # rewrites NEXTPNR_BEL to the final bel, and fixupPlacement re-legalises even
    # LOCKED cells a fuzzy mover displaces (slice-legality conflicts) — without this
    # reference, fuzzy_rebind cannot see such a move and the cell's bound-at-load
    # routing goes stale (the class-E "src bound to net: 0" failure).
    frozen = 0
    for c in cells.values():
        a = c.setdefault("attributes", {})
        a["X_FROZEN"] = b32(1)
        if "NEXTPNR_BEL" in a:
            a["BEL_STRENGTH"] = b32(LOCKED)
            a["FROZEN_ORIG_BEL"] = a["NEXTPNR_BEL"]
            frozen += 1

    # 7. FUZZY BOUNDARIES: netlist-hop placement softening. Categorize cells
    # by BFS hop depth from the boundary EDGE (launch + capture nets) through the packed
    # netlist — never THROUGH clk (global), rst (fans to every FF) or const nets
    # (PSEUDO_GND/VCC connect everywhere; each would flatten the metric to depth 1).
    # Cells within --fuzzy-hops: keep X_FROZEN (pack contract intact — the packer and
    # fixupPlacement guards key on the attr) but downgrade BEL_STRENGTH LOCKED -> WEAK,
    # so the cached BEL is a placement HINT the bind's placer may override. Their nets'
    # cached routing moves to ROUTING_LOCS_DEFER: the load path ignores it, and the
    # fuzzy_rebind --pre-route hook rebinds it ONLY if every hinted cell stayed at its
    # cached BEL (a moved cell forfeits its nets' reuse; fixupPlacement re-legalises it).
    # Const nets are NEVER deferred (the combine-merged VCC/GND net spans all gens — one
    # moved cell anywhere would drop ALL const routing, unroutable class); a
    # moved cell's stale const branch stays bound and yields under contention (REUSE_NET).
    fuzzy_hinted = fuzzy_skip_type = fuzzy_skip_chain = fuzzy_deferred = 0
    if args.fuzzy_hops is not None and args.fuzzy_hops >= 0:
        no_traverse = set(clk_bits)
        if rb:
            no_traverse |= {b for b in rb if isinstance(b, int)}
        for nm, nv in nets.items():
            if is_const_net(nm):
                no_traverse |= {b for b in nv["bits"] if isinstance(b, int)}
        # seed = the boundary edge: launch bits (gen drives out) + the fresh capture
        # `_i` port bits created in §3 (glue drives in)
        seed = {b for bits in launch_bits.values() for b in bits}
        for nm in capture_bits:
            seed |= {b for b in ports.get(nm + "_i", {}).get("bits", [])
                     if isinstance(b, int)}
        seed -= no_traverse
        bit2cells = {}
        for cn, c in cells.items():
            for bb in c.get("connections", {}).values():
                for b in bb:
                    if isinstance(b, int) and b not in no_traverse:
                        bit2cells.setdefault(b, []).append(cn)
        depth = {}  # cell name -> hop depth (1 = touches a boundary net directly)
        visited_bits = set(seed)
        frontier = set(seed)
        d = 0
        while frontier and d < args.fuzzy_hops:
            d += 1
            nf = set()
            for b in frontier:
                for cn in bit2cells.get(b, ()):
                    if cn in depth:
                        continue
                    depth[cn] = d
                    for bb in cells[cn].get("connections", {}).values():
                        for x in bb:
                            if isinstance(x, int) and x not in no_traverse \
                                    and x not in visited_bits:
                                nf.add(x)
            visited_bits |= nf
            frontier = nf
        # Hint FFs ("N registers deep") AND the LUTs COUPLED to them. FF pins
        # (D/Q/CE/SR/CLK) exist on every FF bel so FF relocation is always pin-legal; the
        # placer's isValidBelForCell keeps a moved LUT on a half-class-legal bel. Hinting
        # LUTs BLANKET across the reach is too mobile: it strands moved FFs from pinned
        # LUTs (FF-Q→LUT arcs stretch). So a LUT is hinted
        # ONLY when it shares a net with a hinted FF — the coupled fanin (drives the FF's
        # D) or fanout (reads the FF's Q) — so HeAP co-locates the FF+LUT unit and the
        # inter-cell arc stays local instead of stretching across the frozen sea.
        # CARRY4/SELMUX/RAMB/DSP + chain members stay LOCKED (site legality). Moved cells'
        # dangling frozen CONST site ties are severed by fuzzy_rebind (severNetSiteBranches
        # + pruneNetDeadBranches), which is what makes moves routable at all.
        def _hint_cell(c, dth):
            a = c.get("attributes", {})
            if "CONSTR_PARENT" in a or "CONSTR_CHILDREN" in a:
                return "chain"
            if "NEXTPNR_BEL" not in a:
                return "nobel"
            if a.get("BEL_STRENGTH") == b32(1):
                return "already"
            a["BEL_STRENGTH"] = b32(1)   # STRENGTH_WEAK: cached BEL = hint, not law
            a["FUZZY_HINT"] = b32(dth)   # hop depth, for diagnostics
            # The move-reference must be IMMUTABLE: Arch::place() ends with
            # archInfoToAttributes(), which rewrites NEXTPNR_BEL to the FINAL bel — a
            # post-place hook comparing against NEXTPNR_BEL would see moved=0 always.
            a["FUZZY_ORIG_BEL"] = a["NEXTPNR_BEL"]
            return "ok"

        def _conn_bits(c):
            return {x for bb in c.get("connections", {}).values()
                    for x in bb if isinstance(x, int)}

        # Pass 1: FFs are the mobility anchors — hint every in-reach FF.
        hint_bits = set()
        fuzzy_lut_hinted = fuzzy_skip_uncoupled = 0
        for cn, dth in depth.items():
            c = cells[cn]
            if c.get("type") != "SLICE_FFX":
                continue
            r = _hint_cell(c, dth)
            if r == "chain":
                fuzzy_skip_chain += 1
                continue
            if r != "ok":
                continue
            fuzzy_hinted += 1
            hint_bits |= _conn_bits(c)
        # Pass 2: LUTs in-reach COUPLED to a hinted FF (share a net) move as the FF's unit.
        # Couple against the FF-only bit set (frozen here) so this is strictly ONE hop from
        # an FF — testing against the growing set would chain LUT→LUT→LUT and re-inflate the
        # movable blob.
        #
        # A fractured 5LUT (output O5) can't move ALONE — its O5 half-wire dies at a new bel
        # ("No wire found for port O5"). When a 5LUT+6LUT share one eighth + input
        # pins as an INDEPENDENT pair (no existing CONSTR), bind them into a RIGID cluster:
        # 6LUT = root (WEAK hint), 5LUT = child pinned to the same eighth's 5LUT slot
        # (CONSTR_Z = BEL_5LUT(1) - BEL_6LUT(0) = 1, relative). The placer's fuzzy breakaway
        # (extended to cluster roots) then relocates the PAIR together, preserving the
        # fracture. A lone O6 moves on its own; a lone O5 (no 6-partner) stays pinned.
        def _lut_loc(c):   # (site, letter, class '5'|'6') from NEXTPNR_BEL, else None
            bel = c.get("attributes", {}).get("NEXTPNR_BEL")
            if not isinstance(bel, str) or "/" not in bel:
                return None
            site, b = bel.split("/", 1)
            if not b.endswith("LUT") or len(b) < 2 or b[1] not in ("5", "6"):
                return None
            return (site, b[0], b[1])
        frac = {}   # (site,letter) -> {'5':name,'6':name} for INDEPENDENT lut cells
        for cn, c in cells.items():
            if c.get("type") != "SLICE_LUTX":
                continue
            a = c.get("attributes", {})
            if "CONSTR_PARENT" in a or "CONSTR_CHILDREN" in a:
                continue   # already clustered (carry/mux/dram) — pinned, leave alone
            loc = _lut_loc(c)
            if loc:
                frac.setdefault(loc[:2], {})[loc[2]] = cn
        pair_of = {}   # lut name -> (root6, child5) when it's half an independent pair
        for v in frac.values():
            if "5" in v and "6" in v:
                pair_of[v["5"]] = pair_of[v["6"]] = (v["6"], v["5"])

        def _cluster_pair(root6, child5):
            rc, cc = cells[root6], cells[child5]
            if _hint_cell(rc, depth.get(root6, 1)) != "ok":   # root WEAK-hinted
                return False
            ca = cc["attributes"]
            rc["attributes"]["CONSTR_CHILDREN"] = child5
            ca["CONSTR_PARENT"] = root6
            ca["CONSTR_Z"] = b32(1)        # BEL_5LUT - BEL_6LUT, relative to root
            ca["CONSTR_ABS_Z"] = b32(0)
            ca["CONSTR_X"] = b32(0)
            ca["CONSTR_Y"] = b32(0)
            ca["FUZZY_ORIG_BEL"] = ca.get("NEXTPNR_BEL")  # child re-legalised if it moves
            clustered.update((root6, child5))
            hint_bits.update(_conn_bits(rc) | _conn_bits(cc))
            return True

        ff_hint_bits = frozenset(hint_bits)
        fuzzy_skip_o5 = fuzzy_paired = 0
        clustered = set()
        for cn, dth in depth.items():
            c = cells[cn]
            if c.get("type") != "SLICE_LUTX" or cn in clustered:
                continue
            cb = _conn_bits(c)
            if not (ff_hint_bits & cb):
                fuzzy_skip_uncoupled += 1   # a LUT with no hinted-FF neighbour stays put
                continue
            if cn in pair_of:
                root6, child5 = pair_of[cn]
                if root6 not in clustered and child5 not in clustered and _cluster_pair(root6, child5):
                    fuzzy_paired += 1
                continue
            if "O5" in c.get("connections", {}):
                fuzzy_skip_o5 += 1   # lone O5 (no 6-partner) — pinned
                continue
            if _hint_cell(c, dth) == "ok":          # lone O6 — moves on its own
                fuzzy_lut_hinted += 1
                hint_bits |= cb
        fuzzy_lut_hinted += fuzzy_paired            # paired roots count as coupled LUTs moved
        # Count non-FF/non-coupled-LUT cells as type-skips for the report.
        fuzzy_skip_type = sum(1 for cn in depth
                              if cells[cn].get("type") not in ("SLICE_FFX", "SLICE_LUTX"))
        for nm, nv in nets.items():
            a = nv.get("attributes", {})
            if "ROUTING_LOCS" not in a or is_const_net(nm):
                continue
            if any(isinstance(b, int) and b in hint_bits for b in nv["bits"]):
                a["ROUTING_LOCS_DEFER"] = a.pop("ROUTING_LOCS")
                fuzzy_deferred += 1
        print("[freeze_gen] fuzzy: hops=%d reached=%d hinted=%d (ff=%d lut_coupled=%d of which "
              "paired=%d; skip: type=%d chain=%d lut_uncoupled=%d lone_o5=%d) nets_deferred=%d "
              "(const never deferred)"
              % (args.fuzzy_hops, len(depth), fuzzy_hinted + fuzzy_lut_hinted, fuzzy_hinted,
                 fuzzy_lut_hinted, fuzzy_paired, fuzzy_skip_type, fuzzy_skip_chain,
                 fuzzy_skip_uncoupled, fuzzy_skip_o5, fuzzy_deferred))

    json.dump(j, open(args.out, "w"))
    print("[freeze_gen] %s: cells=%d frozen=%d stripped_io=%d pruned_stim=%d ports=%d "
          "(launch=%d capture=%d) clk_nets_unrouted=%d int_routing_nets=%d -> %s"
          % (mname, len(cells), frozen, len(stripped), len(pruned), len(ports),
             len(launch_bits), len(capture_bits), dropped_clk_routing, rewired, args.out))


if __name__ == "__main__":
    main()
