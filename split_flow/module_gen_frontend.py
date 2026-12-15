#!/usr/bin/env python3
"""Validate and resolve module-as-GEN frontend plans.

The frontend layer for the module-as-GEN authoring model.  It validates a
checked-in split_flow.json-style plan against the RTLIL JSON emitted
by the pinned slang frontend and writes deterministic resolved-plan, glue-design,
and per-partition implementation artifacts.  User RTL is parsed and elaborated
once, by slang; the Python side only walks and transforms the elaborated netlist.
"""

import argparse
import copy
import json
import re
from collections import Counter, OrderedDict
from pathlib import Path

GEN_MODULE_ATTR = "SHORTSHIFT_GEN_MODULE"
GEN_INSTANCE_ATTR = "SHORTSHIFT_GEN"
PORT_ROLE_ATTR = "SHORTSHIFT_PORT"

DEFAULT_CLOCK_PORTS = ("clk", "clock")
DEFAULT_RESET_PORTS = ("rst", "reset")

VALID_ROLES = {"clock", "reset", "ignore", "capture", "launch"}


def _fail(msg: str) -> None:
    raise SystemExit(f"[module_gen_frontend] ERROR: {msg}")


def _attr(attrs: dict, key: str):
    if key in attrs:
        return attrs[key]
    # Be forgiving about escaped/lower-case forms produced by different frontends.
    escaped = "\\" + key
    if escaped in attrs:
        return attrs[escaped]
    lower = key.lower()
    for k, v in attrs.items():
        if k.lower().lstrip("\\") == lower:
            return v
    return None


def _truthy(v) -> bool:
    if v is None:
        return False
    if isinstance(v, str):
        return v.strip() not in ("", "0", "0 ")
    return bool(v)


def _attr_str(v) -> str | None:
    if v is None:
        return None
    if isinstance(v, str):
        return v.strip()
    return str(v)


def _load_json(path: Path):
    try:
        with path.open() as f:
            return json.load(f, object_pairs_hook=OrderedDict)
    except FileNotFoundError:
        _fail(f"file not found: {path}")
    except json.JSONDecodeError as e:
        _fail(f"invalid JSON in {path}: {e}")


def _port_width(port: dict) -> int:
    bits = port.get("bits", [])
    if not isinstance(bits, list) or not bits:
        _fail(f"bad port bits: {port}")
    return len(bits)


def _explicit_port_role(module: dict, port_name: str) -> str | None:
    # Yosys stores port attributes on netnames, not directly in module['ports'].
    port = module.get("ports", {}).get(port_name)
    if port is None:
        return None
    bits = port.get("bits", [])
    for net in module.get("netnames", {}).values():
        if net.get("bits") != bits:
            continue
        role = _attr_str(_attr(net.get("attributes", {}), PORT_ROLE_ATTR))
        if role:
            role = role.lower()
            if role not in VALID_ROLES:
                _fail(f"invalid {PORT_ROLE_ATTR}={role!r} on port {port_name}")
            return role
    return None


def _infer_port_role(name: str, port: dict, module: dict, clock_names: set[str], reset_names: set[str]) -> str:
    explicit = _explicit_port_role(module, name)
    if explicit:
        return explicit
    if name in clock_names:
        return "clock"
    if name in reset_names:
        return "reset"
    direction = port.get("direction")
    if direction == "input":
        return "capture"
    if direction == "output":
        return "launch"
    _fail(f"unsupported direction on port {name}: {direction}")


def _module_has_gen_marker(module: dict) -> bool:
    if _truthy(_attr(module.get("attributes", {}), GEN_MODULE_ATTR)):
        return True
    # Linter-friendly syntax: allow the module marker to live on a port/net
    # attribute, typically the clock port, instead of before `module`.
    for net in module.get("netnames", {}).values():
        if _truthy(_attr(net.get("attributes", {}), GEN_MODULE_ATTR)):
            return True
    return False


def _resolve_ports(module_name: str, module: dict, clock_names: set[str], reset_names: set[str]) -> list[OrderedDict]:
    ports = []
    for name, port in module.get("ports", {}).items():
        direction = port.get("direction")
        if direction == "inout":
            _fail(f"module {module_name} port {name}: inout is unsupported in v1")
        if direction not in ("input", "output"):
            _fail(f"module {module_name} port {name}: unsupported direction {direction!r}")
        role = _infer_port_role(name, port, module, clock_names, reset_names)
        ports.append(
            OrderedDict(
                [
                    ("name", name),
                    ("direction", direction),
                    ("role", role),
                    ("width", _port_width(port)),
                ]
            )
        )
    return ports


def _compare_expected_ports(partition_id: str, resolved_ports: list[dict], expected_ports: list[dict] | None) -> None:
    if expected_ports is None:
        return
    resolved_by_name = {p["name"]: p for p in resolved_ports}
    expected_by_name = {p.get("name"): p for p in expected_ports}
    if None in expected_by_name:
        _fail(f"partition {partition_id}: expected_ports entry missing name")
    extra = sorted(set(resolved_by_name) - set(expected_by_name))
    missing = sorted(set(expected_by_name) - set(resolved_by_name))
    if extra or missing:
        _fail(f"partition {partition_id}: port set mismatch: extra={extra}, missing={missing}")
    for name, exp in expected_by_name.items():
        got = resolved_by_name[name]
        for field in ("direction", "role", "width"):
            if field not in exp:
                _fail(f"partition {partition_id} expected port {name}: missing {field}")
            if got[field] != exp[field]:
                _fail(
                    f"partition {partition_id} port {name}: {field} mismatch "
                    f"plan={exp[field]!r} rtl={got[field]!r}"
                )
        if exp.get("iface") is not None:
            got["iface"] = exp["iface"]


def _find_annotated_instances(modules: dict, top_name: str) -> dict[str, OrderedDict]:
    """Find SHORTSHIFT_GEN-annotated instances anywhere in the hierarchy under
    *top_name* (not just direct cells of the top), returning
    {partition_id: {..., instance_path}} with a dotted hierarchical path
    (e.g. "axi_base.gen"). The discovery yosys script keeps the design
    hierarchical (proc, no flatten), so sub-instances are visible here.

    A gen partition is opaque, so we do not descend into a found gen's own
    subtree. Top-level instances keep their bare cell name as the path, so
    existing single-level examples are unaffected.
    """
    by_pid: dict[str, OrderedDict] = {}

    def walk(module_name: str, prefix: str) -> None:
        module = modules.get(module_name)
        if module is None:
            return
        for cell_name, cell in module.get("cells", {}).items():
            inst_path = f"{prefix}{cell_name}"
            cell_type = cell.get("type")
            pid = _attr_str(_attr(cell.get("attributes", {}), GEN_INSTANCE_ATTR))
            if pid:
                if pid in by_pid:
                    _fail(
                        f"duplicate partition id {pid!r} on instances "
                        f"{by_pid[pid]['instance_path']} and {inst_path}"
                    )
                by_pid[pid] = OrderedDict(
                    [
                        ("partition_id", pid),
                        ("instance_path", inst_path),
                        ("module", cell_type),
                    ]
                )
                continue  # opaque partition: do not descend into a gen's subtree
            if cell_type in modules:
                walk(cell_type, f"{inst_path}.")

    walk(top_name, "")
    return by_pid


def _find_instance(modules: dict, top_name: str, instance_path: str) -> OrderedDict:
    """Resolve one elaborated hierarchical path without parsing source text.

    slang represents a generate scope and its leaf instance as a single RTLIL
    cell name (for example ``cores[0].core_instance``), while ordinary module
    hierarchy remains separate cells/modules.  Prefer an exact cell-name match,
    then consume the longest hierarchical cell prefix.  This makes both forms
    unambiguous and keeps the resolved owner/cell identity available downstream.
    """
    if not instance_path or "*" in instance_path:
        _fail(
            f"select must be one exact elaborated instance path (got {instance_path!r}); "
            "wildcard/template expansion is not part of the v1 selector surface"
        )

    def walk(module_name: str, remaining: str, prefix: str) -> OrderedDict | None:
        module = modules.get(module_name)
        if module is None:
            return None
        cells = module.get("cells", {})
        if remaining in cells:
            cell = cells[remaining]
            return OrderedDict(
                [
                    ("instance_path", f"{prefix}{remaining}"),
                    ("owner_module", module_name),
                    ("cell_name", remaining),
                    ("module", cell.get("type")),
                ]
            )
        for cell_name in sorted(cells, key=len, reverse=True):
            cell_prefix = f"{cell_name}."
            if not remaining.startswith(cell_prefix):
                continue
            cell_type = cells[cell_name].get("type")
            if cell_type not in modules:
                continue
            found = walk(
                cell_type,
                remaining[len(cell_prefix):],
                f"{prefix}{cell_name}.",
            )
            if found is not None:
                return found
        return None

    found = walk(top_name, instance_path, "")
    if found is None:
        _fail(f"selected instance {instance_path!r} not found below top {top_name!r}")
    return found


def _source_module_matches(source_module: str | None, elaborated_module: str | None) -> bool:
    """Accept slang's parameter-specialized ``module$hier.path`` type."""
    if not source_module:
        return True
    return elaborated_module == source_module or (
        isinstance(elaborated_module, str)
        and elaborated_module.startswith(f"{source_module}$")
    )


def _implementation_netlist(yosys: dict, root_module: str) -> OrderedDict:
    """Return the selected elaborated module and its transitive module closure."""
    modules = yosys.get("modules", {})
    keep: set[str] = set()

    def visit(module_name: str) -> None:
        if module_name in keep or module_name not in modules:
            return
        keep.add(module_name)
        for cell in modules[module_name].get("cells", {}).values():
            visit(cell.get("type"))

    visit(root_module)
    if root_module not in keep:
        _fail(f"cannot extract implementation module {root_module!r}")
    return OrderedDict(
        [
            ("creator", yosys.get("creator", "shortshift slang frontend")),
            ("modules", OrderedDict((name, copy.deepcopy(modules[name])) for name in modules if name in keep)),
        ]
    )


def _blackbox_module(partition: dict) -> OrderedDict:
    """Build the wrapper shell directly in RTLIL JSON (no Verilog parser)."""
    port_specs = [("clk", "input", 1), ("rst", "input", 1)]
    for port in partition["ports"]:
        if port["role"] == "launch":
            port_specs.append((port["name"], "output", port["width"]))
        elif port["role"] == "capture":
            # Keep the promoted capture output plus the cut input.
            port_specs.append((port["name"], "output", port["width"]))
            port_specs.append((f"{port['name']}_i", "input", port["width"]))

    ports = OrderedDict()
    netnames = OrderedDict()
    next_bit = 2
    for name, direction, width in port_specs:
        bits = list(range(next_bit, next_bit + width))
        next_bit += width
        ports[name] = OrderedDict([("direction", direction), ("bits", bits)])
        netnames[name] = OrderedDict(
            [("hide_name", 0), ("bits", bits), ("attributes", OrderedDict())]
        )
    return OrderedDict(
        [
            ("attributes", OrderedDict([("blackbox", "00000000000000000000000000000001")])),
            ("ports", ports),
            ("cells", OrderedDict()),
            ("netnames", netnames),
        ]
    )


def _glue_netlist(
    yosys: dict,
    top: str,
    resolved_partitions: list[dict],
    reset_names: list[str],
) -> OrderedDict:
    """Retarget selected elaborated cells to wrapper blackboxes in RTLIL JSON."""
    glue_design = copy.deepcopy(yosys)
    modules = glue_design.get("modules", {})
    for partition in resolved_partitions:
        owner = modules[partition["owner_module"]]
        cell = owner.get("cells", {}).get(partition["cell_name"])
        if cell is None:
            _fail(
                f"partition {partition['partition_id']}: selected cell disappeared while "
                "constructing glue-design netlist"
            )
        connections = OrderedDict()
        directions = OrderedDict()
        old_connections = cell.get("connections", {})
        for port in partition["ports"]:
            old_name = port["name"]
            if old_name not in old_connections:
                if port["role"] != "ignore":
                    _fail(
                        f"partition {partition['partition_id']}: cell connection {old_name!r} "
                        "missing from elaborated netlist"
                    )
                continue
            if port["role"] == "clock":
                new_name, direction = "clk", "input"
            elif port["role"] == "reset":
                new_name, direction = "rst", "input"
            elif port["role"] == "launch":
                new_name, direction = old_name, "output"
            elif port["role"] == "capture":
                new_name, direction = f"{old_name}_i", "input"
            else:
                continue
            connections[new_name] = old_connections[old_name]
            directions[new_name] = direction
        if "rst" not in connections:
            # The isolated wrapper always has a reset input, even when the selected module
            # does not. Drive it from the elaborated owner module's reset port; a nested owner
            # with no reset gets an explicit inactive constant.
            owner_ports = owner.get("ports", {})
            reset_port = next((name for name in reset_names if name in owner_ports), None)
            connections["rst"] = (
                owner_ports[reset_port]["bits"] if reset_port is not None else ["0"]
            )
            directions["rst"] = "input"
        attrs = cell.setdefault("attributes", OrderedDict())
        attrs["shortshift_original_type"] = cell.get("type", "")
        attrs["shortshift_instance_path"] = partition["instance_path"]
        cell["type"] = partition["wrapper_top"]
        cell["parameters"] = OrderedDict()
        cell["port_directions"] = directions
        cell["connections"] = connections
        modules[partition["wrapper_top"]] = _blackbox_module(partition)
    # The primitive declaration preload is broad; retain only the post-retarget top closure.
    return _implementation_netlist(glue_design, top)


_FENCE_DROP_ATTRS = {"src", "hdlname", "top", "keep_hierarchy", "module_not_derived", "cells_not_processed"}
_AUTO_COUNTER = re.compile(r"^(\$auto\$.*)\$\d+$")


def _fence_norm(value):
    return _AUTO_COUNTER.sub(r"\1", value) if isinstance(value, str) else value


def _netlist_signature(modules: dict, root: str) -> tuple:
    """Name-free structure of `root` and everything below it: the port shapes and the
    multiset of leaf cells (type, parameters, attributes, which connection bits are
    constants). Net and cell names, source locations and yosys auto-name counters are
    ignored, so the same RTL elaborated inside a design and on its own compares equal."""
    ports = tuple(
        (name, port["direction"], len(port["bits"]))
        for name, port in sorted(modules[root].get("ports", {}).items())
    )
    cells = Counter()

    def walk(name: str) -> None:
        for cell in modules[name].get("cells", {}).values():
            child = modules.get(cell["type"])
            if child is not None and "blackbox" not in child.get("attributes", {}):
                walk(cell["type"])
                continue
            attrs = {
                k: _fence_norm(v)
                for k, v in (cell.get("attributes") or {}).items()
                if k not in _FENCE_DROP_ATTRS
            }
            params = {k: _fence_norm(v) for k, v in (cell.get("parameters") or {}).items()}
            conns = {
                port: "".join(b if isinstance(b, str) else "x" for b in bits)
                for port, bits in sorted(cell.get("connections", {}).items())
            }
            cells[json.dumps([cell["type"], params, attrs, conns], sort_keys=True)] += 1

    walk(root)
    return ports, cells


def _parameter_fence(pid: str, design_modules: dict, instance_module: str, source_module: str,
                     standalone_json: Path, declared: dict) -> None:
    standalone = _load_json(standalone_json).get("modules", {})
    if source_module not in standalone:
        _fail(f"partition {pid}: standalone elaboration has no module {source_module!r}")
    if _netlist_signature(design_modules, instance_module) != _netlist_signature(standalone, source_module):
        shown = json.dumps(declared) if declared else "none"
        _fail(
            f"partition {pid}: the instance elaborates differently in the design than "
            f"{source_module!r} does on its own with the plan's params ({shown}). The gen "
            "would be built and cached from the wrong netlist. If the instance overrides "
            "parameters, declare them on the partition: \"params\": {\"NAME\": value}."
        )


def validate_plan(plan_path: Path, yosys_json_path: Path, resolved_out: Path | None,
                  standalone: dict[str, Path] | None = None) -> OrderedDict:
    plan = _load_json(plan_path)
    plan_dir = plan_path.parent

    if plan.get("version") != 1:
        _fail(f"unsupported plan version: {plan.get('version')!r}")
    top = plan.get("top")
    if not top:
        _fail("plan missing top")
    src_names = plan.get("design_sources")
    if not isinstance(src_names, list) or not src_names:
        _fail("plan missing non-empty design_sources")

    yosys = _load_json(yosys_json_path)
    modules = yosys.get("modules", {})
    if top not in modules:
        _fail(f"top module {top!r} not found in {yosys_json_path}")
    top_module = modules[top]

    plan_partitions = plan.get("partitions")
    if not isinstance(plan_partitions, list) or not plan_partitions:
        _fail("plan missing non-empty partitions")
    plan_by_pid = OrderedDict()
    for p in plan_partitions:
        pid = p.get("partition_id")
        if not pid:
            _fail("partition entry missing partition_id")
        if pid in plan_by_pid:
            _fail(f"duplicate partition_id in plan: {pid}")
        plan_by_pid[pid] = p

    floorplan_json_name = plan.get("floorplan_json")
    if floorplan_json_name:
        floorplan_path = plan_dir / floorplan_json_name
        floorplan = _load_json(floorplan_path)
    else:
        floorplan_path = None
        floorplan = plan.get("floorplan", {})
    floorplan_regions = floorplan.get("gen_regions", {})
    for pid in plan_by_pid:
        if pid not in floorplan_regions:
            source = f"{floorplan_path}" if floorplan_path else "plan.floorplan"
            _fail(f"partition {pid}: missing gen_regions entry in {source}")

    annotated_instances = _find_annotated_instances(modules, top)
    legacy_pids = {pid for pid, p in plan_by_pid.items() if "select" not in p}
    if set(annotated_instances) != legacy_pids:
        _fail(
            "partition ids mismatch between annotated RTL instances and legacy plan entries: "
            f"rtl={sorted(annotated_instances)}, plan={sorted(legacy_pids)}; "
            "use an exact `select` path for unannotated/generated instances"
        )

    clock_names = set(plan.get("clock_ports", DEFAULT_CLOCK_PORTS))
    reset_name_list = list(plan.get("reset_ports", DEFAULT_RESET_PORTS))
    reset_names = set(reset_name_list)

    resolved_partitions = []
    for pid, p in plan_by_pid.items():
        if "select" in p:
            instance_path = p.get("select")
            inst = _find_instance(modules, top, instance_path)
        else:
            inst = annotated_instances[pid]
            instance_path = p.get("instance_path", inst["instance_path"])
            if inst["instance_path"] != instance_path:
                _fail(
                    f"partition {pid}: instance path mismatch "
                    f"plan={instance_path!r} rtl={inst['instance_path']!r}"
                )
            # Annotated discovery carries no owner/cell identity; resolve it once through the
            # same elaborated-path walker used by selectors.
            inst = _find_instance(modules, top, instance_path)
        source_module = p.get("module")
        module_name = inst["module"]
        if not _source_module_matches(source_module, module_name):
            _fail(
                f"partition {pid}: source module assertion mismatch "
                f"plan={source_module!r} elaborated={module_name!r}"
            )
        if module_name not in modules:
            _fail(f"partition {pid}: module {module_name!r} not found in slang RTLIL JSON")
        if standalone is not None:
            if pid not in standalone:
                _fail(f"partition {pid}: no standalone elaboration for the parameter fence")
            _parameter_fence(pid, modules, module_name, source_module or pid,
                             standalone[pid], p.get("params") or {})
        module = modules[module_name]
        if "select" not in p and not _module_has_gen_marker(module):
            _fail(f"partition {pid}: module {module_name!r} lacks {GEN_MODULE_ATTR}=1 marker")

        ports = _resolve_ports(module_name, module, clock_names, reset_names)
        _compare_expected_ports(pid, ports, p.get("expected_ports"))
        if not any(port["role"] in ("capture", "launch") for port in ports):
            _fail(f"partition {pid}: no capture/launch boundary ports after classification")

        capture_bits = sum(port["width"] for port in ports if port["role"] == "capture")
        launch_bits = sum(port["width"] for port in ports if port["role"] == "launch")

        resolved_partitions.append(
            OrderedDict(
                [
                    ("partition_id", pid),
                    ("module", module_name),
                    ("source_module", source_module),
                    ("source", p.get("source")),
                    ("instance_path", instance_path),
                    ("select", p.get("select")),
                    ("owner_module", inst["owner_module"]),
                    ("cell_name", inst["cell_name"]),
                    ("wrapper_top", p.get("wrapper_top", f"{pid}_wrapper")),
                    ("capture_bits", capture_bits),
                    ("launch_bits", launch_bits),
                    ("ports", ports),
                    ("floorplan", floorplan_regions[pid]),
                ]
            )
        )

    resolved = OrderedDict(
        [
            ("version", 1),
            ("frontend", "slang"),
            ("source_plan", str(plan_path)),
            ("yosys_json", str(yosys_json_path)),
            ("elaborated_json", str(yosys_json_path)),
            ("top", top),
            ("design_sources", src_names),
            ("rest_sources", plan.get("rest_sources", [])),
            ("floorplan_json", floorplan_json_name or None),
            ("partitions", resolved_partitions),
        ]
    )

    if resolved_out is not None:
        resolved_out.parent.mkdir(parents=True, exist_ok=True)
        content = json.dumps(resolved, indent=2) + "\n"
        try:
            old = resolved_out.read_text()
        except FileNotFoundError:
            old = None
        if old != content:
            resolved_out.write_text(content)
        glue_out = resolved_out.with_name("module_gen_frontend.glue.json")
        _write_json_if_changed(
            glue_out,
            _glue_netlist(yosys, top, resolved_partitions, reset_name_list),
        )
        for partition in resolved_partitions:
            impl_out = resolved_out.with_name(
                f"module_gen_frontend.impl.{partition['partition_id']}.json"
            )
            _write_json_if_changed(
                impl_out, _implementation_netlist(yosys, partition["module"])
            )
        print(f"[module_gen_frontend] wrote resolved plan: {resolved_out}")

    print(
        f"[module_gen_frontend] validated {plan_path}: "
        f"top={top}, partitions={','.join(plan_by_pid)}"
    )
    return resolved


def _emit_ident(name: str) -> str:
    if name.startswith("\\"):
        return name if name.endswith(" ") else f"{name} "
    if not re.fullmatch(r"[A-Za-z_$][A-Za-z0-9_$]*", name):
        return f"\\{name} "
    return name


def _width_decl(width: int) -> str:
    return "" if width == 1 else f"[{width - 1}:0] "


def _write_if_changed(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        old = path.read_text()
    except FileNotFoundError:
        old = None
    if old != content:
        path.write_text(content)


def _write_json_if_changed(path: Path, value) -> None:
    _write_if_changed(path, json.dumps(value, indent=2) + "\n")


def _load_resolved_plan(path: Path) -> OrderedDict:
    resolved = _load_json(path)
    if resolved.get("version") != 1:
        _fail(f"unsupported resolved plan version: {resolved.get('version')!r}")
    return resolved


def _find_resolved_partition(resolved: dict, partition_id: str) -> dict:
    matches = [p for p in resolved.get("partitions", []) if p.get("partition_id") == partition_id]
    if not matches:
        _fail(f"partition {partition_id!r} not found in resolved plan")
    if len(matches) > 1:
        _fail(f"partition {partition_id!r} appears multiple times in resolved plan")
    return matches[0]


def render_gen_wrapper(partition: dict) -> str:
    partition_id = partition["partition_id"]
    # CUT: the wrapper instantiates the SOURCE module name (the standalone-elaboration
    # top), not the design-instance-specialized name — the gen build's netlist input is
    # the persisted canonical elaboration, where the module carries its source name.
    # (`module` = the design-elab uniquified name, e.g. `otter_core_gen16$farm_top.u_core0`;
    # `source_module` = plain; resolved plans without it fall back to `module`.)
    module = partition.get("source_module") or partition["module"]
    wrapper_top = partition["wrapper_top"]
    ports = partition["ports"]

    clock_ports = [p for p in ports if p["role"] == "clock"]
    if len(clock_ports) != 1:
        _fail(f"partition {partition_id}: expected exactly one clock port, found {len(clock_ports)}")
    reset_ports = [p for p in ports if p["role"] == "reset"]
    if len(reset_ports) > 1:
        _fail(f"partition {partition_id}: expected at most one reset port, found {len(reset_ports)}")

    boundary_ports = [p for p in ports if p["role"] in ("capture", "launch")]
    capture_ports = [p for p in boundary_ports if p["role"] == "capture"]
    capture_bits = sum(p["width"] for p in capture_ports)

    lines: list[str] = []
    lines.append("// Auto-generated by split_flow/module_gen_frontend.py")
    lines.append("`default_nettype none")
    lines.append("")
    lines.append(f"module {_emit_ident(wrapper_top)} (")
    lines.append("    input wire clk,")
    lines.append("    input wire rst")
    lines.append(");")

    if capture_bits:
        lines.append(f"    reg {_width_decl(capture_bits)}capture_stim;")

    for port in boundary_ports:
        role = port["role"]
        width = port["width"]
        direction = "wire"
        iface_attr = f", BOUNDARY_IFACE = \"{port['iface']}\"" if port.get("iface") else ""
        attr = f"(* BOUNDARY = \"1\", BOUNDARY_ROLE = \"{role}\"{iface_attr}, keep = \"true\" *)"
        lines.append(f"    {attr} {direction} {_width_decl(width)}{_emit_ident(port['name'])};")

    lines.append("")
    lines.append("    // rst is intentionally unused in module-GEN wrappers unless")
    lines.append("    // the GEN module has an explicit reset port classified by the frontend.")
    lines.append("    (* keep = \"true\" *) wire unused_rst = rst;")

    if capture_bits:
        lines.append("")
        lines.append("    // Local standalone stimulus keeps capture paths live during the isolated")
        lines.append("    // GEN build. The integrated rest build owns these drivers in the final")
        lines.append("    // merged design; this wrapper-local counter is not part of the bitstream.")
        lines.append("    always @(posedge clk) begin")
        if capture_bits == 1:
            lines.append("        capture_stim <= ~capture_stim;")
        else:
            lines.append(
                f"        capture_stim <= {{capture_stim[{capture_bits - 2}:0], ~capture_stim[{capture_bits - 1}]}};"
            )
        lines.append("    end")
        bit = 0
        def capture_drive_expr(idx: int) -> str:
            if capture_bits == 1:
                return "~capture_stim"
            return f"(capture_stim[{idx}] ^ capture_stim[{(idx + 1) % capture_bits}])"

        for port in capture_ports:
            width = port["width"]
            if width == 1:
                rhs = capture_drive_expr(bit)
            else:
                rhs = "{" + ", ".join(
                    capture_drive_expr(bit + j) for j in range(width - 1, -1, -1)
                ) + "}"
            lines.append(f"    assign {_emit_ident(port['name'])} = {rhs};")
            bit += width

    lines.append("")
    lines.append(f"    (* keep = \"true\" *) {_emit_ident(module)} u_gen (")
    max_name = max(len(p["name"]) for p in ports)
    connections = []
    for port in ports:
        name = port["name"]
        role = port["role"]
        if role == "clock":
            signal = "clk"
        elif role == "reset":
            signal = "rst"
        elif role in ("capture", "launch"):
            signal = _emit_ident(name)
        elif role == "ignore":
            if port["direction"] == "input":
                signal = "1'b0" if port["width"] == 1 else f"{port['width']}'h0"
            else:
                signal = ""
        else:
            _fail(f"partition {partition_id} port {name}: unsupported role {role!r}")
        if signal:
            connections.append(f"        .{_emit_ident(name):<{max_name}}({signal})")
    for i, conn in enumerate(connections):
        lines.append(conn + ("," if i != len(connections) - 1 else ""))
    lines.append("    );")
    lines.append("endmodule")
    lines.append("")
    lines.append("`default_nettype wire")
    # Terminate on a comment, not the bare `default_nettype directive: some
    # editors' tree-sitter SystemVerilog grammar mis-parses a compiler directive
    # at EOF and drops syntax highlighting. A trailing token avoids it, and a
    # comment is inert to synth/sim so compilation output is unchanged.
    lines.append("// end of generated gen wrapper")
    lines.append("")
    return "\n".join(lines)


def emit_wrapper(resolved_plan: Path, partition_id: str, out_path: Path) -> None:
    resolved = _load_resolved_plan(resolved_plan)
    partition = _find_resolved_partition(resolved, partition_id)
    rendered = render_gen_wrapper(partition)
    _write_if_changed(out_path, rendered)
    print(
        f"[module_gen_frontend] wrote wrapper: {out_path} "
        f"(partition={partition_id}, "
        f"instantiates={partition.get('source_module') or partition['module']}, "
        f"resolved={partition['module']}, top={partition['wrapper_top']})"
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    v = sub.add_parser("validate", help="Validate a checked-in frontend plan against slang RTLIL JSON")
    v.add_argument("--plan", required=True, type=Path, help="Checked-in split_flow.json-style plan")
    v.add_argument("--json", required=True, type=Path, help="RTLIL JSON emitted by read_slang --keep-hierarchy")
    v.add_argument("--resolved-out", type=Path, default=None, help="Optional resolved-plan JSON output path")
    v.add_argument("--standalone", action="append", default=None, metavar="PID=JSON",
                   help="Standalone --keep-hierarchy elaboration of a partition's gen (parameter fence)")

    w = sub.add_parser("emit-wrapper", help="Emit one GEN wrapper from a resolved frontend plan")
    w.add_argument("--resolved-plan", required=True, type=Path)
    w.add_argument("--partition-id", required=True)
    w.add_argument("--out", required=True, type=Path)

    args = ap.parse_args()

    if args.cmd == "validate":
        standalone = None
        if args.standalone is not None:
            standalone = {}
            for item in args.standalone:
                pid, sep, path = item.partition("=")
                if not sep:
                    _fail(f"--standalone expects PID=JSON, got {item!r}")
                standalone[pid] = Path(path)
        validate_plan(args.plan, args.json, args.resolved_out, standalone)
    elif args.cmd == "emit-wrapper":
        emit_wrapper(args.resolved_plan, args.partition_id, args.out)


if __name__ == "__main__":
    main()
