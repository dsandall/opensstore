# confine_frozen.py — nextpnr --pre-place hook for the bind (legacy: frozen
# import; himbaechel: the gens re-packed and pinned by -o preplaced).
#
# The frozen gens arrive already placed+routed (attributesToArchInfo binds their BELs at
# STRENGTH_LOCKED before this hook runs) and are spliced next to a fresh glue. With no
# confinement the placer scatters glue cells THROUGH the locked gen regions, and the
# router then deadlocks fighting the gen's (reused) routing for the same wires. This
# hook confines the glue; it needs no dump and no name-matching — a frozen gen cell is simply one already bound to a BEL; its gen identity
# is the cell-name prefix the native importer stamps (`<inst>.`).
import json
import os
import sys

_SPLIT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _SPLIT_DIR not in sys.path:
    sys.path.insert(0, _SPLIT_DIR)
from split_util import point_in_boxes  # noqa: E402
from bel_names import Bels, fabric_cell_type  # noqa: E402

_BELS = Bels(ctx)


def _hb_gen_prefixes():
    """The gens' instance prefixes, from the -o preplaced file the bind passes (himbaechel)."""
    path = os.environ.get("SPLIT_BIND_PREPLACED")
    if not path or not os.path.exists(path):
        return set()
    with open(path) as f:
        return {ln.split("\t", 1)[0].lstrip("@").split(".", 1)[0] for ln in f if "\t" in ln}


_HB_GENS = _hb_gen_prefixes() if _BELS.hb else set()


def placed_bel(cell):
    """The bel a gen cell is on, or None for a glue cell. Legacy: frozen import has bound it
    (STRENGTH_LOCKED) before this hook. Himbaechel: -o preplaced has given it a BEL
    attribute, which the placer binds after this hook."""
    if _BELS.hb and (not fabric_cell_type(str(cell.type)) or
                     gen_prefix(str(cell.name)) not in _HB_GENS):
        return None   # only the gens' fabric cells: the IO cells are bound already, by the XDC
    b = str(cell.bel)
    if "/" in b:
        return b
    if _BELS.hb:
        try:
            a = cell.attrs["BEL"]
        except Exception:
            return None
        a = str(a)
        return a if "/" in a else None
    return None

MARGIN = int(os.environ.get("SPLIT_BIND_REST_MARGIN", "2"))

# The confine_rest knob (contract RestConfinement); this is the bind's implementation.
# The BIND's unset case is "outside": an interspersed default route-stalls on
# glue-vs-replay contention (axi_stream_test). mono-fp defaults to interspersed in
# its own layer (opensstore.mk / the mono-fp point); this file is bind-only.
CONFINE_REST = os.environ.get("SPLIT_BIND_CONFINE_REST") or "outside"
if CONFINE_REST not in ("outside", "interspersed", "heatmap"):
    raise RuntimeError(
        f"[confine_frozen] SPLIT_BIND_CONFINE_REST={CONFINE_REST!r} "
        f"(want outside | interspersed | heatmap)")


def stable_cache_tag(text):
    """Deterministic FNV-1a tag; this is a cache filename, not an identity guard."""
    value = 0xCBF29CE484222325
    for byte in text.encode():
        value ^= byte
        value = (value * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def gen_prefix(name):
    # Native import prefixes every partition cell with "<inst>." (e.g. "u_genA.").
    return name.split(".", 1)[0] if "." in name else None


def confine_rest_outside():
    # 1. per-gen bounding box from the already-bound (frozen) cells.
    boxes = {}
    for name, cell in ctx.cells:
        b = placed_bel(cell)
        if b is None:                      # unplaced -> glue cell
            continue
        pfx = gen_prefix(name)
        if pfx is None:
            continue
        loc = ctx.getBelLocation(b)
        bb = boxes.get(pfx)
        if bb is None:
            boxes[pfx] = [loc.x, loc.y, loc.x, loc.y]
        else:
            bb[0] = min(bb[0], loc.x); bb[1] = min(bb[1], loc.y)
            bb[2] = max(bb[2], loc.x); bb[3] = max(bb[3], loc.y)
    gen_boxes = [(x0 - MARGIN, y0 - MARGIN, x1 + MARGIN, y1 + MARGIN)
                 for (x0, y0, x1, y1) in boxes.values()]
    if _BELS.hb:
        print("[confine_frozen] gen boxes by prefix: %s" % {p: tuple(b) for p, b in sorted(boxes.items())})

    # 2. rest_region = every fabric SLICE (+ non-gen RAMB/DSP) BEL outside the gen boxes.
    #    Pure function of (part, margin, gen_boxes) -> cache it.
    ctx.createRectangularRegion("rest_region", 1, 1, 0, 0)
    cache_key = json.dumps([os.environ.get("SPLIT_BIND_PART", ""), MARGIN,
                            sorted(map(list, gen_boxes))] + (["himbaechel"] if _BELS.hb else []),
                           sort_keys=True)
    cache_dir = os.environ.get("SPLIT_BIND_CONFINE_CACHE", "build/opensstore-bind")
    cache_path = os.path.join(cache_dir, "confine_frozen_"
                              + stable_cache_tag(cache_key) + ".json")
    rest_bels = None
    if os.path.exists(cache_path):
        try:
            blob = json.load(open(cache_path))
            if blob.get("key") == cache_key:
                rest_bels = blob["bels"]
        except Exception:
            rest_bels = None
    cache_hit = rest_bels is not None
    if rest_bels is None:
        rest_bels = []
        for b in ctx.getBels():
            bs = str(b)
            if not _BELS.is_fabric(bs):
                continue
            loc = ctx.getBelLocation(bs)
            if point_in_boxes(loc.x, loc.y, gen_boxes):
                continue
            rest_bels.append(bs)
        try:
            os.makedirs(cache_dir, exist_ok=True)
            json.dump({"key": cache_key, "bels": rest_bels}, open(cache_path, "w"))
        except Exception:
            pass
    for bs in rest_bels:
        ctx.addBelToRegion("rest_region", bs)

    # 3. confine every unplaced, non-IO/global cell (the glue) to the complement region.
    IO_GLOBAL = ("IOB", "BUFG", "PSEUDO", "PAD", "IBUF", "OBUF", "MMCM", "PLL", "BUFH", "BUFR")
    confined = 0
    for name, cell in ctx.cells:
        if placed_bel(cell) is not None:
            continue                       # already placed (a gen cell) -> leave it
        if any(g in cell.type for g in IO_GLOBAL):
            continue
        try:
            ctx.constrainCellToRegion(name, "rest_region")
            confined += 1
        except Exception:
            pass
    print("[confine_frozen] %d rest BELs, %d glue cells confined, gen_boxes=%s cache=%s"
          % (len(rest_bels), confined, gen_boxes, "hit" if cache_hit else "miss"))


# ── confine_rest=heatmap: keep-out = the tiles the gens'
# REPLAYED ROUTING actually occupies, not the placed-cell bbox — glue may enter sparse
# tile pockets INSIDE a gen box without contesting its wires. Data: each native net
# carries its ROUTING_LOCS attr ({tile,index} numerics; tile = y*GRID_W + x). GRID_W is
# SELF-CALIBRATED per build: the width under which nets' first-wire decodes land beside
# their placed driver cells (ground truth from ctx) — no per-part transcription to go
# stale. Calibration failure (no clear winner) is a hard error, never a guessed map.


def _attr(obj, name):
    try:
        return obj.attrs[name]
    except Exception:
        return None


def confine_rest_heatmap():
    if _BELS.hb:
        raise RuntimeError("[confine_frozen] confine_rest=heatmap reads the legacy fork's "
                           "ROUTING_LOCS; on himbaechel use outside or interspersed")
    part = os.environ.get("SPLIT_BIND_PART", "")
    bind_dir = os.environ.get("SPLIT_BIND_CONFINE_CACHE", "build/opensstore-bind")

    # 1. gather (locs, driver grid loc) pairs + all entries from the native nets.
    samples = []           # (first_tile, driver_x, driver_y)
    net_tiles = []         # (net_name, [tile, tile, ...]) for the usage map
    for name, net in ctx.nets:
        locs = _attr(net, "ROUTING_LOCS")
        if not isinstance(locs, str) or not locs:
            continue
        tiles = []
        for entry in locs.split(";"):
            f = entry.split(",")
            if len(f) >= 2:
                try:
                    t = int(f[0])
                except ValueError:
                    continue
                if t >= 0:
                    tiles.append(t)
        if not tiles:
            continue
        net_tiles.append((str(name), tiles))
        drv = net.driver.cell
        if drv is not None and "/" in str(drv.bel):
            loc = ctx.getBelLocation(str(drv.bel))
            samples.append((tiles[0], loc.x, loc.y))

    if len(samples) < 8:
        raise RuntimeError(
            f"[confine_frozen] heatmap: only {len(samples)} calibration samples "
            f"(nets with ROUTING_LOCS + placed driver) — not enough to self-calibrate "
            f"GRID_W; is this a frozen-import bind?")

    # 2. self-calibrate GRID_W: the width under which first wires sit beside drivers.
    def score(w):
        return sum(1 for (t, cx, cy) in samples
                   if abs(t % w - cx) <= 3 and abs(t // w - cy) <= 3)
    scored = sorted(((score(w), w) for w in range(80, 201)), reverse=True)
    (s0, grid_w), (s1, _w1) = scored[0], scored[1]
    if s0 < 0.7 * len(samples) or s0 == s1:
        raise RuntimeError(
            f"[confine_frozen] heatmap: GRID_W self-calibration failed — best width "
            f"{grid_w} matches {s0}/{len(samples)} driver locations (runner-up {s1}); "
            f"refusing a guessed tile map")

    # 3. keep-out = every routed tile (all nets, const included: their frozen site
    # ties are just as contested) + every placed frozen cell's tile.
    usage = {}
    per_gen = {}
    for name, tiles in net_tiles:
        pfx = gen_prefix(name) or "<top>"
        rec = per_gen.setdefault(pfx, set())
        for t in tiles:
            xy = (t % grid_w, t // grid_w)
            usage[xy] = usage.get(xy, 0) + 1
            rec.add(xy)
    boxes = {}
    for name, cell in ctx.cells:
        b = str(cell.bel)
        if "/" not in b:
            continue
        if gen_prefix(name) is None:
            continue
        loc = ctx.getBelLocation(b)
        usage[(loc.x, loc.y)] = usage.get((loc.x, loc.y), 0) + 1
        bb = boxes.setdefault(gen_prefix(name), [loc.x, loc.y, loc.x, loc.y])
        bb[0] = min(bb[0], loc.x); bb[1] = min(bb[1], loc.y)
        bb[2] = max(bb[2], loc.x); bb[3] = max(bb[3], loc.y)

    # 4. rest_region = fabric BELs on tiles carrying no gen routing/cells; cached on
    # (part, mode, the tile set).
    ctx.createRectangularRegion("rest_region", 1, 1, 0, 0)
    keep_out = set(usage)
    cache_key = json.dumps([part, "heatmap-v2", sorted(map(list, keep_out))],
                           sort_keys=True)
    cache_path = os.path.join(bind_dir, "confine_frozen_"
                              + stable_cache_tag(cache_key) + ".json")
    rest_bels = None
    if os.path.exists(cache_path):
        try:
            blob = json.load(open(cache_path))
            if blob.get("key") == cache_key:
                rest_bels = blob["bels"]
        except Exception:
            rest_bels = None
    cache_hit = rest_bels is not None
    if rest_bels is None:
        rest_bels = []
        for b in ctx.getBels():
            bs = str(b)
            if not _BELS.is_fabric(bs):
                continue
            loc = ctx.getBelLocation(bs)
            if (loc.x, loc.y) in keep_out:
                continue
            rest_bels.append(bs)
        try:
            os.makedirs(bind_dir, exist_ok=True)
            json.dump({"key": cache_key, "bels": rest_bels}, open(cache_path, "w"))
        except Exception:
            pass
    for bs in rest_bels:
        ctx.addBelToRegion("rest_region", bs)

    IO_GLOBAL = ("IOB", "BUFG", "PSEUDO", "PAD", "IBUF", "OBUF", "MMCM", "PLL", "BUFH", "BUFR")
    confined = 0
    for name, cell in ctx.cells:
        if "/" in str(cell.bel):
            continue
        if any(g in cell.type for g in IO_GLOBAL):
            continue
        try:
            ctx.constrainCellToRegion(name, "rest_region")
            confined += 1
        except Exception:
            pass
    # report the win vs the bbox baseline, with denominators + the calibration score
    bbox_tiles = sum((b[2] - b[0] + 1 + 2 * MARGIN) * (b[3] - b[1] + 1 + 2 * MARGIN)
                     for b in boxes.values())
    print("[confine_frozen] heatmap: GRID_W=%d (calibrated %d/%d) keep-out=%d tiles "
          "(vs ~%d bbox+margin -> ~%d freed), %d rest BELs, %d glue cells confined, "
          "gens=%s cache=%s"
          % (grid_w, s0, len(samples), len(keep_out), bbox_tiles,
             max(0, bbox_tiles - len(keep_out)), len(rest_bels), confined,
             {p: len(r) for p, r in sorted(per_gen.items())},
             "hit" if cache_hit else "miss"))


if CONFINE_REST == "interspersed":
    print("[confine_frozen] confine_rest=interspersed: glue left unconstrained "
          "(rest_region not built)")
elif CONFINE_REST == "heatmap":
    confine_rest_heatmap()
else:
    confine_rest_outside()
