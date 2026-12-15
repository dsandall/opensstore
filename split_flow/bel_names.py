# bel_names.py — bel and tile naming for the nextpnr hooks, legacy fork or himbaechel.
#
# The hooks were written against the legacy nextpnr-xilinx fork, whose bels are named by
# site ("SLICE_X11Y12/DFF", "RAMB18_X0Y0/RAMB18E1") or by tile ("CLBLM_L_X8Y12/PSEUDO_GND",
# one per CLB tile). openXC7/nextpnr himbaechel names a bel by grid location and the site's
# index inside its tile ("X24Y143/SLICE_X1Y0.DFF"): no device-wide site name, no tile name,
# and one global PSEUDO_GND. Both place on the same grid (prjxray's grid_x/grid_y), so
# floorplans carry over; the device-wide names come from prjxray-db's tilegrid.json.
#
# Everything a hook stores or prints keeps the legacy form: site_form() is
# "<site>/<bel>", the same string himbaechel writes as NEXTPNR_BEL and -o preplaced reads.
import json
import os
import re

_XY = re.compile(r"_X(\d+)Y(\d+)$")
_HB_BEL = re.compile(r"^X(\d+)Y(\d+)/([A-Z0-9_]+?)_X(\d+)Y(\d+)\.(.+)$")
_FAMILIES = (("xc7a", "artix7"), ("xc7k", "kintex7"), ("xc7s", "spartan7"),
             ("xc7v", "virtex7"), ("xc7z", "zynq7"))


def _device(ctx):
    for name in (getattr(ctx, "getChipName", lambda: "")(),
                 os.environ.get("SPLIT_BIND_PART", ""), os.environ.get("SHORTSHIFT_PART", "")):
        m = re.match(r"(xc7[a-z]+\d+t?)", str(name).lower())
        if m:
            return m.group(1)
    raise RuntimeError("[bel_names] cannot tell the device (ctx.getChipName, SPLIT_BIND_PART)")


def _tilegrid(device):
    root = os.environ.get("PRJXRAY_DB_DIR", "/usr/share/himbaechel/prjxray-db")
    fam = next((f for p, f in _FAMILIES if device.startswith(p)), None)
    path = os.path.join(root, fam or "", device, "tilegrid.json")
    if not os.path.exists(path):
        raise RuntimeError(f"[bel_names] no tilegrid for {device} at {path} (PRJXRAY_DB_DIR)")
    with open(path) as f:
        return json.load(f)


class Bels:
    """Naming for one nextpnr context. `hb` says which engine the hook runs in."""

    def __init__(self, ctx):
        self.ctx = ctx
        first = next(iter(ctx.getBels()))
        self.hb = _HB_BEL.match(str(first)) is not None or str(first).startswith("X")
        self._tiles = None      # (grid_x, grid_y) -> tile name
        self._sites = None      # (grid_x, grid_y, site prefix) -> [(x, y, site name)] sorted

    # ── himbaechel: prjxray tile and site names by grid location ──
    def _load(self):
        if self._tiles is not None:
            return
        self._tiles, self._sites = {}, {}
        for tname, t in _tilegrid(_device(self.ctx)).items():
            key = (t["grid_x"], t["grid_y"])
            self._tiles[key] = tname
            for site in t.get("sites", {}):
                m = re.match(r"^([A-Z0-9_]+?)_X(\d+)Y(\d+)$", site)
                if m:
                    self._sites.setdefault(key + (m.group(1),), []).append(
                        (int(m.group(2)), int(m.group(3)), site))
        for v in self._sites.values():
            v.sort()

    def _hb_parts(self, bel):
        m = _HB_BEL.match(str(bel))
        if m is None:
            return None
        gx, gy, prefix, lx, ly, kind = m.groups()
        self._load()
        sites = self._sites.get((int(gx), int(gy), prefix))
        if not sites:
            return None
        x0, y0 = min(s[0] for s in sites), min(s[1] for s in sites)
        want = (x0 + int(lx), y0 + int(ly))
        site = next((s[2] for s in sites if (s[0], s[1]) == want), None)
        return site, kind, self._tiles.get((int(gx), int(gy)))

    # ── the hooks' vocabulary ──
    def site_form(self, bel):
        """'<site>/<bel>' (the legacy bel name; himbaechel's NEXTPNR_BEL)."""
        if not self.hb:
            return str(bel)
        p = self._hb_parts(bel)
        return f"{p[0]}/{p[1]}" if p and p[0] else str(bel)

    def site(self, bel):
        return self.site_form(bel).split("/")[0]

    def kind(self, bel):
        """The bel within its site: 'DFF', 'A6LUT', 'RAMB18E1' ..."""
        return self.site_form(bel).split("/", 1)[-1]

    def tile(self, bel):
        """The prjxray tile name, or None (legacy: only tile bels carry one)."""
        if self.hb:
            loc = self.ctx.getBelLocation(str(bel))
            self._load()
            return self._tiles.get((loc.x, loc.y))
        t = str(bel).split("/")[0]
        return t if _XY.search(t) and not t.startswith(("SLICE_", "RAMB", "DSP")) else None

    def is_fabric(self, bel):
        """A logic, block RAM or DSP bel (what a region constrains)."""
        s = self.site(bel)
        return s.startswith(("SLICE_", "RAMB", "DSP"))

    def clb_tiles(self):
        """{(grid_x, grid_y): CLB tile name}, one per CLB tile."""
        out = {}
        if self.hb:
            self._load()
            return {k: n for k, n in self._tiles.items() if n.startswith("CLB")}
        for bel in self.ctx.getBels():
            s = str(bel)
            t = s.split("/")[0]
            if t[:3] == "CLB" and _XY.search(t):
                loc = self.ctx.getBelLocation(s)
                out.setdefault((loc.x, loc.y), t)
        return out

    def ff_bels_by_loc(self):
        """{(grid_x, grid_y): [FF bels AFF..DFF]}, each list in site-X order (SLICEL last
        in a CLBLM)."""
        out = {}
        for bel in self.ctx.getBels():
            s = str(bel)
            if not s.endswith(("AFF", "BFF", "CFF", "DFF")) or s.endswith(("5FF",)):
                continue
            if self.kind(s) not in ("AFF", "BFF", "CFF", "DFF"):
                continue
            if str(self.ctx.getBelType(s)) != "SLICE_FFX":
                continue
            loc = self.ctx.getBelLocation(s)
            out.setdefault((loc.x, loc.y), []).append(s)
        for k in out:
            out[k].sort(key=lambda b: int(self.site(b).split("_X")[1].split("Y")[0]))
        return out


def fabric_cell_type(cell_type):
    """A packed logic, block RAM or DSP cell (both engines): what a region constrains."""
    return cell_type.startswith(("SLICE_", "RAMB", "FIFO", "DSP48")) or cell_type in ("CARRY4", "SELMUX2_1")


def int_tile(clb_tile):
    """CLBLM_L_X8Y12 -> INT_L_X8Y12 (a CLB and its INT tile share X/Y)."""
    parts = clb_tile.split("_")
    return f"INT_{parts[1]}_{parts[2]}"
