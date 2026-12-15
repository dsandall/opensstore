"""split_util.py — tiny helpers shared across the split compiler.

Single home for helpers the hook scripts share. Import pattern — the split_flow/ dir is
sys.path[0] for scripts that live here; files in gen/ and
bind/ (including nextpnr --pre/post hook scripts, which DO have __file__)
insert their parent dir first:

    _SPLIT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    if _SPLIT_DIR not in sys.path:
        sys.path.insert(0, _SPLIT_DIR)
    import split_util
"""
import json
import os


def sha256_file(path, chunk_size=1 << 20):
    # nextpnr embeds Python for placement hooks, but its minimal interpreter does
    # not load CPython's hashing extension modules.  Most hook users only need
    # the JSON/cell helpers below, so keep hashlib out of that import path.
    import hashlib

    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(chunk_size), b""):
            h.update(chunk)
    return h.hexdigest()


def write_json_if_changed(path, obj):
    """Write `obj` as indented JSON only if the on-disk content would change.
    Keeps make happy: an unchanged output file keeps its mtime, so downstream
    rules don't rebuild (the boundary-manifest drift-guard pattern)."""
    new_content = json.dumps(obj, indent=2) + "\n"
    try:
        with open(path) as f:
            old_content = f.read()
    except FileNotFoundError:
        old_content = None

    if old_content == new_content:
        return False

    with open(path, "w") as f:
        f.write(new_content)
    return True


def role_wires(part, role):
    """Names of a plan partition's expected_ports with the given role."""
    return [p["name"] for p in part["expected_ports"] if p.get("role") == role]


def find_cell(cell_by_name, yosys_name):
    """(real_name, cell) for a yosys-named cell in a netlist name map: exact
    match first, else suffix/substring (yosys hierarchy prefixes vary)."""
    if yosys_name in cell_by_name:
        return yosys_name, cell_by_name[yosys_name]
    for n, c in cell_by_name.items():
        if n.endswith(yosys_name) or yosys_name in n:
            return n, c
    return None, None


def point_in_boxes(x, y, boxes):
    """True iff grid point (x, y) falls inside any (x0, y0, x1, y1) box."""
    for (x0, y0, x1, y1) in boxes:
        if x0 <= x <= x1 and y0 <= y <= y1:
            return True
    return False


def env_flag(name, default=""):
    """Boolean env knob, convention: unset / "" / "0" = off, else on."""
    return os.environ.get(name, default) not in ("", "0")
