#!/usr/bin/env python3
"""drain_sweep.py — the seam-drain experiment driver.

Sweep the seam_drain relay corridor width W on fixed floorplans until
routing-reuse mode drains at the region seam (the seam-drain failure class,
reproduced small). Per (variant, W):

  1. `make opensstore-bind WIDTH=W FLOORPLAN_JSON=<variant>` with
     SPLIT_BIND_REUSE_ROUTING=1 — cold: gens P&R fresh for this W, reuse bind.
  2. re-run with SPLIT_BIND_REUSE_ROUTING=0 on the SAME cached gens
     (placement-lock diagnostic baseline).

Both modes bind identical frozen gen artifacts, so a reuse-FAIL row next to a
placement-PASS row is the drain signature, not artifact noise. Gen-stage
failures (corner-tile shortfall etc.) are recorded and EXCLUDED from the route
denominators — printed, never silently dropped. bind stats recorded per run: route iters / peak overuse
(bind_route.out), int_routing_nets (freeze_gen's reuse volume), cells_locked,
nextpnr-estimate fmax (optimistic — NOT the Vivado oracle), bind.bit sha256.

Results append/update floorplans/drain_sweep_results.json keyed
(variant, W, mode); logs land in floorplans/drain/.

Usage (from the seam_drain dir; export OPENSSTORE_NEXTPNR_BIN + OPENSSTORE_PRJXRAY_DB
first):
  python3 drain_sweep.py                              # every variant's ladder
  python3 drain_sweep.py --variant v_gap6_short
  python3 drain_sweep.py --variant v_gap6_short --widths 96,112,128
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "tools"))
from floorplan_sweep import parse_route_congestion, gen_artifacts, reuse_mode  # noqa: E402

BIND = os.path.join(HERE, "build", "opensstore-bind")
RESULTS = os.path.join(HERE, "floorplans", "drain_sweep_results.json")
LOGD = os.path.join(HERE, "floorplans", "drain")

# Per-variant width ladders, capped by each floorplan's corner-tile capacity
# (see the floorplan comments). Steps of 16 keep W even (ring mix) and give the
# onset at fold-agnostic granularity (the fold covers any W >= 32).
LADDERS = {
    "baseline":     [64, 128, 192, 256],
    "v_gap6_short": [32, 64, 96, 112, 128, 144],
    "v_gap5_short": [32, 48, 64],
    # Gap drill-down: at legal gaps NO width drains reuse on tiny
    # gens — the contention that drains seam-class designs comes from replayed
    # interior routing in the gap, so the onset variable here is the GAP, swept
    # below the >=5-unit gap rule at two fixed widths.
    "v_gap4_short": [64, 96],
    "v_gap3_short": [64, 96],
    "v_gap2_short": [64, 96],
    # Physically-adjacent seam (CLB cols 70|71): the gap variants above share one
    # physical seam (fabric hole x75..78) — this one is truly zero-gap.
    "v_gap0_adj":   [32, 64, 96],
}


def sha256(path):
    h = hashlib.sha256()
    try:
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
        return h.hexdigest()
    except OSError:
        return None


def classify_failure(log_text):
    """Failure taxonomy — the same regex ladder floorplan_sweep.sweep_one applies
    (kept local: this is a one-off experiment driver and must not edit tools/)."""
    m = re.search(r"partition=(\S+): need (\d+) corner tiles for boundary FFs, found (\d+)",
                  log_text)
    if m:
        return ("gen-boundary-undersized",
                f"{m.group(1)}: {m.group(2)} boundary FFs vs {m.group(3)} corner tiles")
    mb = re.search(r"bindBel FAIL \S+ -> (SLICE_X\d+Y\d+\S*).*boundcells", log_text)
    if mb or "tileStatus[bel.tile].boundcells" in log_text:
        return ("bind-bel-collision", f"first at {mb.group(1)}" if mb else "")
    if re.search(r"no legal placement for cell|HeAP legalise|over-utilised|Failed to place"
                 r"|unable to place|overfull|Unable to find legal placement", log_text, re.I):
        return ("gen-place-overflow", "")
    if re.search(r"assertion_failure.*placer_heap|Assertion failure.*placer_heap", log_text):
        return ("gen-place-crash", "placer_heap assertion (fork bug class, not a route verdict)")
    if re.search(r"Failed to route|routing failed|ERROR: Route", log_text, re.I):
        return ("bind-route-fail", "")
    return ("build-fail", "")


MAKE_TIMEOUT_S = 1500  # wall cap per build — a drain that livelocks must not hang the sweep


def run_make(width, pressure, variant_path, reuse, logp):
    env = dict(os.environ, SPLIT_BIND_REUSE_ROUTING="1" if reuse else "0")
    t0 = time.time()
    with open(logp, "w") as log:
        r = subprocess.run(["timeout", "-k", "30", str(MAKE_TIMEOUT_S),
                            "make", "opensstore-bind", f"WIDTH={width}",
                            f"PRESSURE={pressure}",
                            f"FLOORPLAN_JSON={os.path.abspath(variant_path)}"],
                           cwd=HERE, env=env, stdout=log, stderr=subprocess.STDOUT)
    if r.returncode == 124:  # timeout fired; reap any stray router (collect_axis pattern)
        subprocess.run(["pkill", "-f", "nextpnr-xilinx"], check=False)
    return r.returncode, round(time.time() - t0, 1)


def collect(rec, logp):
    """Fold the bind artifacts of the run that JUST finished into rec — the bind
    dir is overwritten by whichever run came last, so read it immediately."""
    full = open(logp).read()
    rp = os.path.join(BIND, "bind_route.out")
    if os.path.exists(rp):
        full_route = open(rp).read()
        rec["route_iters"], rec["route_peak_overuse"] = parse_route_congestion(rp)
    else:
        full_route = ""
    # freeze_gen's reuse-volume line, one per gen: "... int_routing_nets=N -> ..."
    nets = [int(n) for n in re.findall(r"int_routing_nets=(\d+)", full)]
    if nets:
        rec["int_routing_nets"] = sum(nets)
    try:
        bs = json.load(open(os.path.join(BIND, "bind_stats.json")))
        rec["bind_total_s"] = bs.get("total_s")
        rec["cells_locked"] = bs.get("cells_locked")
        rec["nextpnr_fmax_mhz_estimate"] = bs.get("fmax_mhz")  # optimistic, not the oracle
    except (OSError, ValueError):
        pass
    if rec["rc"] == 124:
        rec["status"], rec["fail_detail"] = "timeout", f"wall cap {MAKE_TIMEOUT_S}s"
    elif rec["rc"] != 0:
        rec["status"], rec["fail_detail"] = classify_failure(full + "\n" + full_route)
    else:
        rec["status"] = "routed"
        rec["bind_bit_sha256"] = sha256(os.path.join(BIND, "bind.bit"))
    return rec


def sweep_width(variant_path, width, pressure=0):
    """One rung: regen at (W, P), cold gens + reuse bind, then placement bind on the
    same cached gens. Returns the two mode records (placement one may be skipped
    when the gen stage itself failed — nothing to compare against)."""
    name = os.path.splitext(os.path.basename(variant_path))[0]
    os.makedirs(LOGD, exist_ok=True)

    # Force a fresh gen P&R for this W even when re-running a rung: stale gen
    # artifacts would poison the comparison.
    plan_path = os.path.join(HERE, "split_flow.json")
    if os.path.exists(plan_path):
        for artifacts in gen_artifacts(json.load(open(plan_path))):
            for f in artifacts:
                p = os.path.join(HERE, f)
                if os.path.isdir(p):
                    shutil.rmtree(p, ignore_errors=True)
                else:
                    try:
                        os.remove(p)
                    except FileNotFoundError:
                        pass

    # corridor reservation rides the environment (SPLIT_GEN_RESERVE_CORRIDOR);
    # record it so reserved rows never overwrite the unreserved baseline.
    reserve = int(os.environ.get("SPLIT_GEN_RESERVE_CORRIDOR", "0") or 0)
    out = []
    for reuse in (True, False):
        mode = reuse_mode(reuse)
        tag = f"{name}.w{width}p{pressure}" + (f"r{reserve}" if reserve else "")
        logp = os.path.join(LOGD, f"{tag}.{'reuse' if reuse else 'place'}.log")
        rec = {"variant": name, "width": width, "pressure": pressure,
               "reserve": reserve, "mode": mode}
        rec["rc"], rec["wall_s"] = run_make(width, pressure, variant_path, reuse, logp)
        collect(rec, logp)
        print(f"[drain_sweep] {name} W={width} {mode}: {rec['status']} "
              f"(wall {rec['wall_s']}s, overuse peak {rec.get('route_peak_overuse')}, "
              f"reused nets {rec.get('int_routing_nets')})")
        out.append(rec)
        if rec["status"].startswith("gen-"):
            print(f"[drain_sweep]   gen stage failed — skipping the {reuse_mode(False)} run")
            break
    return out


def summarize(rows):
    """Full denominators: attempted AND routed width lists per mode + excluded rows, then the
    drain onset (min W where reuse fails route while placement passes)."""
    print("\n=== drain sweep summary (full denominators) ===")
    for variant, pressure, reserve in sorted({(r["variant"], r.get("pressure", 0),
                                               r.get("reserve", 0)) for r in rows}):
        vr = [r for r in rows if r["variant"] == variant
              and r.get("pressure", 0) == pressure and r.get("reserve", 0) == reserve]
        attempted = sorted({r["width"] for r in vr})
        # Route-eligible = the row reached the bind router; a gen-stage failure
        # (capacity/crash) never produced a route verdict and must not sit in the
        # routed-fraction denominator looking like a router loss.
        ROUTE_VERDICTS = ("routed", "bind-route-fail", "timeout", "bind-bel-collision")
        excluded = sorted({r["width"] for r in vr
                           if r["status"] not in ROUTE_VERDICTS})
        by = {(r["width"], r["mode"]): r for r in vr}
        routed = {m: sorted(w for w in attempted
                            if by.get((w, m), {}).get("status") == "routed")
                  for m in ("reuse", "from-scratch")}
        print(f"\n{variant} (P={pressure}"
              + (f", reserve D={reserve}" if reserve else "")
              + f"): attempted W {attempted}"
              + (f" | excluded (gen-stage fail, no route verdict): {excluded}" if excluded else ""))
        for m in ("reuse", "from-scratch"):
            pool = [w for w in attempted if w not in excluded]
            print(f"  {m:12s}: routed {routed[m]}  ({len(routed[m])}/{len(pool)} of the "
                  f"route-eligible widths; {len(excluded)} width(s) excluded)")
        drain_states = ("bind-route-fail", "timeout")   # both are "the router lost"
        onset = [w for w in attempted if w not in excluded
                 and by.get((w, "reuse"), {}).get("status") in drain_states
                 and by.get((w, "from-scratch"), {}).get("status") == "routed"]
        saturated = [w for w in attempted if w not in excluded
                     and by.get((w, "reuse"), {}).get("status") in drain_states
                     and by.get((w, "from-scratch"), {}).get("status") in drain_states]
        if onset:
            print(f"  DRAIN ONSET: W={min(onset)} (reuse route-fails, placement routes)")
        else:
            print("  no drain observed (no width where reuse fails while placement passes)")
        if saturated:
            print(f"  seam saturated (BOTH modes fail — the sweep ceiling): W {saturated}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--variant", help="floorplans/<variant>.json (default: all in LADDERS)")
    ap.add_argument("--widths", help="comma list overriding the variant's ladder")
    ap.add_argument("--pressure", type=int, default=0,
                    help="interior mix stages per gen (gen_relay --pressure), one value per run")
    args = ap.parse_args()

    # Worktree guard: a bind with an unset
    # OPENSSTORE_PRJXRAY_DB in a worktree whose submodule is empty makes Docker
    # create a root-owned dir at the submodule path.
    subdb = os.path.join(ROOT, "modules/opensstore/nextpnr-xilinx/xilinx/external/prjxray-db")
    if not os.environ.get("OPENSSTORE_PRJXRAY_DB") and not os.path.isdir(subdb):
        sys.exit("drain_sweep: OPENSSTORE_PRJXRAY_DB is unset and the nextpnr-xilinx "
                 "submodule is empty — export the bootstrap-worktree.sh env first.")

    variants = [args.variant] if args.variant else list(LADDERS)
    rows = []
    if os.path.exists(RESULTS):
        rows = json.load(open(RESULTS))

    for variant in variants:
        vp = os.path.join(HERE, "floorplans", f"{variant}.json")
        if not os.path.exists(vp):
            sys.exit(f"drain_sweep: no such variant {vp}")
        widths = ([int(w) for w in args.widths.split(",")] if args.widths
                  else LADDERS.get(variant))
        if not widths:
            sys.exit(f"drain_sweep: no width ladder for {variant} (use --widths)")
        reserve_now = int(os.environ.get("SPLIT_GEN_RESERVE_CORRIDOR", "0") or 0)
        for w in widths:
            new = sweep_width(vp, w, args.pressure)
            rows = [r for r in rows
                    if not (r["variant"] == variant and r["width"] == w
                            and r.get("pressure", 0) == args.pressure
                            and r.get("reserve", 0) == reserve_now
                            and r["mode"] in {n["mode"] for n in new})] + new
            with open(RESULTS, "w") as f:      # persist after every rung
                json.dump(rows, f, indent=2)
                f.write("\n")

    summarize(rows)
    print(f"\n[drain_sweep] results -> {RESULTS}")


if __name__ == "__main__":
    main()
