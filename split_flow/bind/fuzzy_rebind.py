# fuzzy_rebind.py -- nextpnr-xilinx --pre-route hook (fuzzy boundaries).
#
# Runs AFTER placement, BEFORE routing. freeze_gen --fuzzy-hops downgraded boundary-band
# cells (SLICE_LUTX/SLICE_FFX within N netlist hops of the gen boundary) from LOCKED to
# WEAK, so the bind's placer was free to move them; their nets' cached routing was
# parked in ROUTING_LOCS_DEFER (the load path binds only ROUTING_LOCS). This hook makes
# the deferred-routing decision now that placement has settled:
#
#   every FUZZY_HINT cell of the net still at its cached NEXTPNR_BEL
#       -> rebind the cached routing (ctx.bindRoutingLocsChecked: same
#          collision-severing + REUSE_NET stamp as the load-time path)
#   any hinted cell moved
#       -> leave the net fresh (its cached tree ends at stale pins; fixupPlacement
#          already re-legalised the moved cells)
#
# Every count below carries its denominator; the sidecar (SPLIT_BIND_FUZZY_OUT) is
# folded into bind_stats.json.
import json
import os
import time

_t0 = time.time()


def attr(obj, name):
    """AttrMap has no .get(); __getitem__ raises on miss. Return str value or None."""
    try:
        return obj.attrs[name]
    except Exception:
        return None


# 1. placement outcome for EVERY frozen cell: moved vs kept. Hinted cells move by
# design (WEAK). But fixupPlacement also re-legalises LOCKED cells a mover displaces
# (slice-legality conflicts), and such a cell's bound-at-load ROUTING_LOCS tree goes
# stale with its source unbound. Detect BOTH.
# NOTE: compare against FUZZY_ORIG_BEL / FROZEN_ORIG_BEL, never NEXTPNR_BEL —
# Arch::place() ends with archInfoToAttributes(), which rewrites NEXTPNR_BEL to the
# FINAL bel, so it would always "match" here.
hint_total = hint_moved = displaced_locked = 0
moved_cells = set()
moved_sites = set()      # old SITE of every moved HINTED cell
displaced_cells = set()  # LOCKED cells fixupPlacement moved anyway (unexpected)
displaced_sites = set()  # their old sites — every net's branches there are stale
for cname, cell in ctx.cells:
    hinted = attr(cell, "FUZZY_HINT") is not None
    cached = attr(cell, "FUZZY_ORIG_BEL") if hinted else attr(cell, "FROZEN_ORIG_BEL")
    if hinted:
        hint_total += 1
    elif cached is None:
        continue  # glue cell (never frozen) — free placement is its normal life
    now = str(cell.bel)
    if cached is not None and now == cached:
        continue
    if hinted:
        hint_moved += 1
        moved_cells.add(str(cname))
        if cached and "/" in cached:
            moved_sites.add(cached.rsplit("/", 1)[0])
        if hint_moved <= 20:  # first 20 moves verbatim; the summary carries the count
            print("[fuzzy_rebind]   MOVED %s: %s -> %s" % (str(cname)[:60], cached, now))
    else:
        displaced_locked += 1
        displaced_cells.add(str(cname))
        if cached and "/" in cached:
            displaced_sites.add(cached.rsplit("/", 1)[0])
        if displaced_locked <= 20:
            print("[fuzzy_rebind]   DISPLACED-LOCKED %s: %s -> %s"
                  % (str(cname)[:60], cached, now))

# 1b. free each moved cell's OLD site from the frozen CONST net's stale ties: those
# site branches (CEUSEDMUX, A6-VCC) are bound at >STRONG strength — non-negotiable —
# and block any newcomer's arc into the shared site muxes (unroutable CE).
# Const nets are never deferred, so this is the only stale class;
# every other net touching a hinted cell is deferred and self-handles below.
severed_wires = pruned_wires = 0
if moved_sites:
    sites_joined = ";".join(sorted(moved_sites))  # ONE wire scan per net, not per site
    for name, net in ctx.nets:
        sname = str(name)
        if "$PACKER_GND_NET" not in sname and "$PACKER_VCC_NET" not in sname:
            continue
        severed_wires += ctx.severNetSiteBranches(net, sites_joined)
        # the severed site ties leave dead upstream INT stubs whose final pip still
        # HARD-owns the site entrance (e.g. FAN6 -> CLBLM_L_CE -> CE) -- prune them
        pruned_wires += ctx.pruneNetDeadBranches(net)

# 1c. displaced-LOCKED cells: their nets were NOT deferred (freeze_gen's
# classification rightly saw a locked cell), so their cached trees were bound at load
# — and are now stale at the old site (a moved source leaves "src bound to net: 0";
# a moved sink leaves a dead leaf). Sever every net's branches at the displaced
# cells' OLD sites and prune the headless remnants; the router then routes those
# arcs fresh. Const nets are included — the same stale-tie class as 1b.
stale_severed = stale_pruned = stale_nets = 0
if displaced_sites:
    sites_joined = ";".join(sorted(displaced_sites))
    for name, net in ctx.nets:
        s = ctx.severNetSiteBranches(net, sites_joined)
        if s:
            p = ctx.pruneNetDeadBranches(net)
            stale_severed += s
            stale_pruned += p
            stale_nets += 1

# 2. deferred nets: rebind if every hinted cell on the net stayed put
deferred = rebound = fresh = root_dead = no_cells = 0
for name, net in ctx.nets:
    locs = attr(net, "ROUTING_LOCS_DEFER")
    if locs is None:
        continue
    deferred += 1
    cells = []
    if net.driver.cell is not None:
        cells.append(net.driver.cell)
    for u in net.users:
        if u.cell is not None:
            cells.append(u.cell)
    if not cells:
        no_cells += 1
        continue
    ok = True
    for c in cells:
        # LOCKED cells CAN move (fixupPlacement re-legalisation) — check
        # every frozen cell against its immutable load-time bel, hinted or not.
        cached = attr(c, "FUZZY_ORIG_BEL") or attr(c, "FROZEN_ORIG_BEL")
        if cached is None:
            continue  # glue cell — placed fresh, no cached tree to invalidate
        if str(c.bel) != cached:
            ok = False
            break
    if not ok:
        fresh += 1
        continue
    if ctx.bindRoutingLocsChecked(net, locs) == 1:
        rebound += 1
    else:
        root_dead += 1  # source wire owned by another net -> fresh (severed at load path)

print("[fuzzy_rebind] hint_cells=%d moved=%d kept=%d | const_wires_severed=%d (%d sites) "
      "pruned_stubs=%d | displaced_locked=%d -> stale nets=%d severed=%d pruned=%d "
      "| deferred_nets=%d -> rebound=%d fresh_after_move=%d root_dead=%d no_cells=%d"
      % (hint_total, hint_moved, hint_total - hint_moved, severed_wires,
         len(moved_sites), pruned_wires, displaced_locked, stale_nets, stale_severed,
         stale_pruned, deferred, rebound, fresh, root_dead, no_cells))

out = os.environ.get("SPLIT_BIND_FUZZY_OUT")
if out:
    json.dump({"hint_cells": hint_total, "hint_cells_moved": hint_moved,
               "const_wires_severed": severed_wires, "const_stubs_pruned": pruned_wires,
               "displaced_locked": displaced_locked, "stale_nets_severed": stale_nets,
               "stale_wires_severed": stale_severed, "stale_stubs_pruned": stale_pruned,
               "deferred_nets": deferred, "rebound": rebound,
               "fresh_after_move": fresh, "root_dead": root_dead,
               "no_cells": no_cells,
               "hook_s": round(time.time() - _t0, 2)},
              open(out, "w"), indent=2)
