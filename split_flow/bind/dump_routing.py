# dump_routing.py — nextpnr-xilinx --post-route hook (thin-bind spike).
#
# Dumps a completed build's placement (cell->BEL) and routing (net->[pip names])
# to JSON, so a later "bind" run can lock them and route only the boundary.
#
# Run as nextpnr's --post-route hook with SPLIT_DUMP_OUT=<path>.
import json, os, sys

# Stamp the dump with the arch identity it is valid for, so a later
# bind can REFUSE a stale {tile,index} dump rather than rebind it to the wrong wires.
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
if _THIS_DIR not in sys.path:
    sys.path.insert(0, _THIS_DIR)
import arch_identity  # noqa: E402

out_path = os.environ.get("SPLIT_DUMP_OUT", "/tmp/spike_state.json")
state = {"cells": {}, "nets": {}, "routing": {}, "arch": arch_identity.stamp()}
for name, cell in ctx.cells:
    try:
        b = str(cell.bel)
    except Exception:
        b = ""
    if b and b not in ("", "BelId()"):
        state["cells"][name] = b

# Routing serialised by globally-stable {tile,index}: per net the
# source/root wire + every driving pip. Re-bound via bindWireByLoc/bindPipByLoc in a
# later pass so the router preserves the GEN's signal routing and routes only the
# boundary + clock. The pip-string dump in state["nets"] is kept for compat.
# himbaechel has no {tile,index} serialiser (getNetRoutingLocs): its --write JSON carries
# every net's ROUTING by name, which replay_gen.py turns into the bind's -o prerouted file.
# gen_state keeps the placement (site form) and the arch stamp there.
_HB = not hasattr(ctx, "getNetRoutingLocs")
if _HB:
    _SPLIT_DIR = os.path.dirname(_THIS_DIR)
    if _SPLIT_DIR not in sys.path:
        sys.path.insert(0, _SPLIT_DIR)
    from bel_names import Bels  # noqa: E402
    _BELS = Bels(ctx)
    state["cells"] = {n: _BELS.site_form(b) for n, b in state["cells"].items() if "/" in b}
    state["engine"] = "himbaechel"
npips = 0
for nname, net in ([] if _HB else ctx.nets):
    # Full routing tree serialised by {tile,index} (incl. site/root wires) via the
    # C++ helper -- the only form that round-trips and satisfies router1.
    locs = ctx.getNetRoutingLocs(net)
    if not locs:
        continue
    # Key by the DRIVER cell+port, NOT the net name: net names are unstable
    # across the standalone dump (post-route $legal$ suffixes) and the bind (pre-route;
    # flatten names nets u_genA.* but cells $flatten\u_genA.*). Cell names map 1:1,
    # so the bind recovers this routing by stripping the gen prefix off the net's driver
    # cell -- catching the named nets (din/state/..) that net-name keying misses.
    drv = net.driver
    dcell = drv.cell
    if dcell is None:
        continue
    state["routing"][dcell.name + "|" + drv.port] = locs
    npips += locs.count(";")
with open(out_path, "w") as f:
    json.dump(state, f)
print("[dump_routing] cells=%d nets=%d pips=%d -> %s"
      % (len(state["cells"]), len(state["nets"]), npips, out_path))
