# monofp_common.py — shared pure helpers for the mono-fp flow (constrained monolithic
# build). Imported by mono_fp_synth.py (script emitter), pre_place_mono.py
# (nextpnr --pre-place hook), and the unit tests.
import json
import os
import re

# The synthetic module a gen's instance cell is submod'd into. The final post-ABC
# `flatten` prefixes every inlined cell with this instance name, which is how the
# pre-place hook recovers gen membership from the flat netlist.
GEN_MODULE_PREFIX = "shortshift_gen_"
UNION_MODULE = "shortshift_gen_union"

_PID_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")


def load_plan(path):
    """Load + validate the split_flow plan for mono-fp use. Returns the parsed dict.

    mono-fp consumes the same plan as the split flow but only needs top +
    partitions[].{partition_id, instance_path}. ``select`` is accepted as the legacy
    spelling and normalized at this boundary; conflicting dual spellings are refused."""
    with open(path) as f:
        plan = json.load(f)
    if plan.get("version") != 1:
        raise RuntimeError(f"[mono-fp] unsupported plan version {plan.get('version')!r} in {path}")
    parts = plan.get("partitions") or []
    if not parts:
        raise RuntimeError(f"[mono-fp] plan {path} has no partitions — mono-fp needs gens")
    seen = set()
    for p in parts:
        pid = p.get("partition_id")
        instance_path = p.get("instance_path")
        legacy_select = p.get("select")
        if not pid or not _PID_RE.match(pid):
            raise RuntimeError(
                f"[mono-fp] partition_id {pid!r} in {path}: mono-fp derives yosys module "
                f"names from pids and requires [A-Za-z_][A-Za-z0-9_]*")
        if pid in seen:
            raise RuntimeError(f"[mono-fp] duplicate partition_id {pid!r} in {path}")
        seen.add(pid)
        if instance_path and legacy_select and instance_path != legacy_select:
            raise RuntimeError(
                f"[mono-fp] partition {pid}: instance_path {instance_path!r} disagrees "
                f"with legacy select {legacy_select!r}")
        instance_path = instance_path or legacy_select
        if (not isinstance(instance_path, str) or not instance_path
                or any(c in instance_path for c in "*?\"' \t")):
            raise RuntimeError(
                f"[mono-fp] partition {pid}: instance_path {instance_path!r} must be one exact elaborated "
                f"instance path (no wildcards/quotes/whitespace)")
        p["instance_path"] = instance_path
    return plan


def resolve_floorplan_path(plan_path, plan, env=os.environ):
    """The floorplan file for this build: SPLIT_FLOORPLAN_JSON wins, else the plan's
    floorplan_json (plan-dir-relative, same rule as module_gen.mk). Hard error if neither."""
    explicit = env.get("SPLIT_FLOORPLAN_JSON")
    if explicit:
        return explicit
    default = plan.get("floorplan_json")
    if not default:
        raise RuntimeError(
            f"[mono-fp] no floorplan: SPLIT_FLOORPLAN_JSON is unset and the plan "
            f"{plan_path} declares no floorplan_json")
    return os.path.join(os.path.dirname(os.path.abspath(plan_path)), default)


def group_prefixes(plan, scope):
    """The flat-netlist name prefixes per constrained group.

    per-gen: {pid: 'shortshift_gen_<pid>'}   union: {'union': UNION_MODULE}."""
    if scope == "per-gen":
        return {p["partition_id"]: GEN_MODULE_PREFIX + p["partition_id"]
                for p in plan["partitions"]}
    if scope == "union":
        return {"union": UNION_MODULE}
    raise RuntimeError(f"[mono-fp] unknown scope {scope!r} (union | per-gen)")


def classify_cell(name, prefixes):
    """Which group a flat cell name belongs to, or None (= glue).

    yosys's final `flatten` names inlined cells `<inst>.<sub>` (public) or
    `$flatten\\<inst>.<sub>` (private); both spellings carry the submod instance
    name first. Nested `$flatten\\` prefixes only ever ADD depth under the same
    outermost instance, so matching the outermost prefix is total."""
    stripped = name[len("$flatten\\"):] if name.startswith("$flatten\\") else name
    for group, prefix in prefixes.items():
        if stripped.startswith(prefix + "."):
            return group
    return None


def region_rects(norm_floorplan, pids, floorplan_source):
    """{pid: [rect,...]} from a floorplan_schema.normalize_floorplan result — the full
    authored rect union per gen (no boundary carving: mono-fp has no seam contract)."""
    regions = norm_floorplan.get("regions", {})
    out = {}
    for pid in pids:
        if pid not in regions:
            raise RuntimeError(
                f"[mono-fp] partition {pid!r} has no region in {floorplan_source} "
                f"(has: {sorted(regions)})")
        block = regions[pid]["region"]
        out[pid] = [dict(r) for r in block.get("rects", [block["grid"]])]
    return out
