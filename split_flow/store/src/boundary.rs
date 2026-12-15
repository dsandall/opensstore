//! boundary.rs — logical-boundary extraction.
//!
//! Reads a yosys JSON netlist (post `synth_xilinx -flatten`), finds nets carrying
//! `(* BOUNDARY = "1" *)`, traces each bit through any inserted IOB to the one
//! FDRE-family cell backing it, and writes the `logical_boundary.json` the nextpnr
//! pre-place scripts consume. Zero or >1 candidates fails the build with the
//! candidate set printed for diagnosis. Output bytes are stable (insertion-ordered keys,
//! 2-space indent, trailing newline, write-if-changed).

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Bit {
    Net(i64),
    Const(String),
}

impl Bit {
    fn of(v: &Value) -> Bit {
        match v {
            Value::Number(n) => Bit::Net(n.as_i64().unwrap_or(i64::MIN)),
            Value::String(s) => Bit::Const(s.clone()),
            other => Bit::Const(other.to_string()),
        }
    }
    fn repr(&self) -> String {
        match self {
            Bit::Net(n) => n.to_string(),
            Bit::Const(s) => s.clone(),
        }
    }
}

fn attr_truthy(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(s)) if !s.trim().is_empty() && s.trim() != "0")
}

fn attr_str<'a>(attrs: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    attrs.get(key).and_then(Value::as_str)
}

/// Cross-build identity = bare signal name: hdlname's last word when present, else the
/// last dotted component of the netname.
fn designator_from_net(netname: &str, attrs: &Map<String, Value>) -> String {
    if let Some(hdl) = attr_str(attrs, "hdlname") {
        if let Some(last) = hdl.split_whitespace().last() {
            return last.to_string();
        }
    }
    netname.rsplit('.').next().unwrap_or(netname).to_string()
}

fn declared_role(attrs: &Map<String, Value>) -> Result<Option<&'static str>, String> {
    match attr_str(attrs, "BOUNDARY_ROLE").map(str::trim) {
        None | Some("") => Ok(None),
        Some(r) => match r.to_lowercase().as_str() {
            "launch" => Ok(Some("launch")),
            "capture" => Ok(Some("capture")),
            _ => Err(format!(
                "invalid BOUNDARY_ROLE={r:?}; expected 'launch' or 'capture'"
            )),
        },
    }
}

fn declared_iface(attrs: &Map<String, Value>) -> String {
    match attr_str(attrs, "BOUNDARY_IFACE").map(str::trim) {
        None | Some("") => "default".into(),
        Some(i) => i.into(),
    }
}

/// yosys src strings are '|'-separated; the first segment is the original-source
/// `file:line.col` range — keep just the filename.
fn src_first_file(src: Option<&str>) -> String {
    let Some(s) = src else { return String::new() };
    if s.trim().is_empty() {
        return String::new();
    }
    let first = s.split('|').next().unwrap_or("");
    first.split(':').next().unwrap_or("").to_string()
}

static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

fn obj<'a>(v: &'a Value, key: &str) -> &'a Map<String, Value> {
    v.get(key).and_then(Value::as_object).unwrap_or(&EMPTY)
}

type Cands<'a> = Vec<(&'a str, &'a Value)>;

struct CellIdx<'a> {
    fdre_by_q: HashMap<Bit, Cands<'a>>,
    fdre_by_d: HashMap<Bit, Cands<'a>>,
    obuf_by_o: HashMap<Bit, Cands<'a>>,
    ibuf_by_i: HashMap<Bit, Cands<'a>>,
}

const FDRE_FAMILY: &[&str] = &[
    "FDRE", "FDSE", "FDCE", "FDPE", "FDRE_1", "FDSE_1", "FDCE_1", "FDPE_1",
];

fn conn_bits<'a>(cell: &'a Value, pin: &str) -> impl Iterator<Item = Bit> + 'a {
    obj(cell, "connections")
        .get(pin)
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .map(Bit::of)
}

/// Index FDRE-family / OBUF / IBUF cells by relevant pin bits. With `src_scope`, only
/// FDREs from that source file are indexed — the flattened multi-instance disambiguator:
/// a bit that is FDRE.Q in one instance and FDRE.D in another resolves on the side the
/// annotation was authored from.
fn index_cells<'a>(module: &'a Value, src_scope: Option<&str>) -> CellIdx<'a> {
    let mut idx = CellIdx {
        fdre_by_q: HashMap::new(),
        fdre_by_d: HashMap::new(),
        obuf_by_o: HashMap::new(),
        ibuf_by_i: HashMap::new(),
    };
    for (cn, c) in obj(module, "cells") {
        let t = c.get("type").and_then(Value::as_str).unwrap_or("");
        if FDRE_FAMILY.contains(&t) {
            if let Some(scope) = src_scope {
                if src_first_file(attr_str(obj(c, "attributes"), "src")) != scope {
                    continue;
                }
            }
            for b in conn_bits(c, "Q") {
                idx.fdre_by_q.entry(b).or_default().push((cn, c));
            }
            for b in conn_bits(c, "D") {
                idx.fdre_by_d.entry(b).or_default().push((cn, c));
            }
        } else if t == "OBUF" || t == "OBUFT" {
            for b in conn_bits(c, "O") {
                idx.obuf_by_o.entry(b).or_default().push((cn, c));
            }
        } else if t == "IBUF" || t.starts_with("IBUF_") {
            for b in conn_bits(c, "I") {
                idx.ibuf_by_i.entry(b).or_default().push((cn, c));
            }
        }
    }
    idx
}

fn port_direction<'a>(module: &'a Value, netname: &str) -> Option<&'a str> {
    obj(module, "ports")
        .get(netname)?
        .get("direction")
        .and_then(Value::as_str)
}

/// launch/capture from the port direction, else from the src-scoped FDRE index; None is
/// unresolvable and the caller fails fast.
fn role_for(module: &Value, netname: &str, bits: &[Bit], scoped: &CellIdx) -> Option<&'static str> {
    match port_direction(module, netname) {
        Some("output") => return Some("launch"),
        Some("input") => return Some("capture"),
        _ => {}
    }
    if bits.iter().all(|b| scoped.fdre_by_q.contains_key(b)) {
        return Some("launch");
    }
    if bits.iter().all(|b| scoped.fdre_by_d.contains_key(b)) {
        return Some("capture");
    }
    None
}

fn fail_multi(designator: &str, bit: &Bit, role: &str, cands: &Cands) -> String {
    let mut msg = format!(
        "FAIL: designator={designator} bit={} role={role}: multiple FDRE candidates ({}):",
        bit.repr(),
        cands.len()
    );
    for (cn, _) in cands {
        msg.push_str(&format!("\n    - {cn}"));
    }
    msg.push_str(
        "\n  remediation: simplify the path between port and register so exactly one FDRE \
         backs this signal, or split the signal into multiple annotated bits.",
    );
    msg
}

fn fail_no_candidate(designator: &str, bit: &Bit, role: &str, idx: &CellIdx, via: &str) -> String {
    let sample = |m: &HashMap<Bit, Cands>| {
        let mut keys: Vec<String> = m.keys().map(Bit::repr).collect();
        keys.sort();
        keys.truncate(8);
        keys
    };
    let mut msg = format!(
        "FAIL: designator={designator} bit={} role={role}{via}: no FDRE found backing this bit.\
         \n  sample FDRE.Q bits in this module: {:?}\
         \n  sample FDRE.D bits in this module: {:?}",
        bit.repr(),
        sample(&idx.fdre_by_q),
        sample(&idx.fdre_by_d),
    );
    msg.push_str(if role == "capture" {
        "\n  remediation: ensure the input feeds an FDRE.D directly with no LUT in between. \
         If logic is needed, move the annotation onto a named capture reg: \
         (* BOUNDARY = \"1\" *) reg <name>_q; always @(posedge clk) <name>_q <= <name>;"
    } else {
        "\n  remediation: ensure the output is driven directly by a registered signal — \
         declare the port as `output reg` so synth produces an FDRE whose Q drives the port."
    });
    msg
}

/// Output-port/internal-reg bit → its FDRE: direct Q==bit, else OBUF.O==bit → OBUF.I → Q.
fn trace_launch(idx: &CellIdx, bit: &Bit, designator: &str) -> Result<String, String> {
    if let Some(cands) = idx.fdre_by_q.get(bit) {
        if cands.len() == 1 {
            return Ok(cands[0].0.to_string());
        }
        return Err(fail_multi(designator, bit, "launch", cands));
    }
    if let Some(ob_list) = idx.obuf_by_o.get(bit) {
        if ob_list.len() > 1 {
            return Err(fail_multi(
                designator,
                bit,
                "launch (multiple OBUFs on net)",
                ob_list,
            ));
        }
        let (ob_name, ob_cell) = ob_list[0];
        let i_bits: Vec<Bit> = conn_bits(ob_cell, "I").collect();
        if i_bits.len() != 1 {
            return Err(format!(
                "designator={designator} bit={} role=launch: OBUF {ob_name} has unexpected \
                 I width {}",
                bit.repr(),
                i_bits.len()
            ));
        }
        if let Some(cands) = idx.fdre_by_q.get(&i_bits[0]) {
            if cands.len() == 1 {
                return Ok(cands[0].0.to_string());
            }
            return Err(fail_multi(designator, bit, "launch (via OBUF)", cands));
        }
    }
    Err(fail_no_candidate(designator, bit, "launch", idx, ""))
}

/// Input-port bit → its FDRE: direct D==bit, or IBUF.I==bit → IBUF.O → D.
fn trace_capture(idx: &CellIdx, bit: &Bit, designator: &str) -> Result<String, String> {
    let mut candidate_bit = bit.clone();
    let mut via = "";
    if let Some(ib_list) = idx.ibuf_by_i.get(bit) {
        if ib_list.len() > 1 {
            return Err(fail_multi(
                designator,
                bit,
                "capture (multiple IBUFs on net)",
                ib_list,
            ));
        }
        let (ib_name, ib_cell) = ib_list[0];
        let o_bits: Vec<Bit> = conn_bits(ib_cell, "O").collect();
        if o_bits.len() != 1 {
            return Err(format!(
                "designator={designator} bit={} role=capture: IBUF {ib_name} has unexpected \
                 O width {}",
                bit.repr(),
                o_bits.len()
            ));
        }
        candidate_bit = o_bits[0].clone();
        via = " (via IBUF)";
    }
    let Some(cands) = idx.fdre_by_d.get(&candidate_bit) else {
        return Err(fail_no_candidate(designator, bit, "capture", idx, via));
    };
    let cands: Cands = cands
        .iter()
        .filter(|(_, c)| conn_bits(c, "D").next().as_ref() == Some(&candidate_bit))
        .copied()
        .collect();
    match cands.len() {
        1 => Ok(cands[0].0.to_string()),
        0 => Err(fail_no_candidate(designator, bit, "capture", idx, via)),
        _ => Err(fail_multi(
            designator,
            bit,
            &format!("capture{via}"),
            &cands,
        )),
    }
}

#[derive(serde::Serialize, Clone, PartialEq)]
struct Entry {
    partition_id: String,
    iface: String,
    signal: String,
    designator: String,
    bit: usize,
    role: String,
    fdre_cell: String,
}

#[derive(serde::Serialize)]
struct BoundaryDoc {
    version: u32,
    top_module: String,
    partition_id: String,
    entries: Vec<Entry>,
}

/// Extract the logical boundary of `top_module` into `out_path`; returns the report line.
pub fn extract(
    yosys_json_path: &Path,
    top_module: &str,
    out_path: &Path,
    partition_id: Option<&str>,
) -> Result<String, String> {
    let doc: Value = serde_json::from_slice(
        &std::fs::read(yosys_json_path)
            .map_err(|e| format!("{}: {e}", yosys_json_path.display()))?,
    )
    .map_err(|e| format!("{}: {e}", yosys_json_path.display()))?;
    let Some(module) = obj(&doc, "modules").get(top_module) else {
        return Err(format!(
            "top module '{top_module}' not in {}",
            yosys_json_path.display()
        ));
    };
    let pid = partition_id.unwrap_or(top_module);

    let unscoped = index_cells(module, None);
    let mut entries: Vec<Entry> = Vec::new();
    for (nn, n) in obj(module, "netnames") {
        let attrs = obj(n, "attributes");
        if !attr_truthy(attrs.get("BOUNDARY")) {
            continue;
        }
        let bits: Vec<Bit> = n
            .get("bits")
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(Bit::of)
            .collect();
        let designator = designator_from_net(nn, attrs);
        let src_scope = src_first_file(attr_str(attrs, "src"));
        let scoped;
        let scoped_idx = if src_scope.is_empty() {
            &unscoped
        } else {
            scoped = index_cells(module, Some(&src_scope));
            &scoped
        };
        let declared = declared_role(attrs)?;
        let iface = declared_iface(attrs);
        // explicit roles (wrapper-top re-annotations) trace whole-module; inferred roles
        // trace in the annotation's own source scope, falling back to whole-module when
        // the generated scope holds no FDREs
        let mut trace_idx = scoped_idx;
        if declared.is_some() && !src_scope.is_empty() {
            trace_idx = &unscoped;
        }
        let role = match declared {
            Some(r) => r,
            None => match role_for(module, nn, &bits, scoped_idx) {
                Some(r) => r,
                None => {
                    let fallback = if src_scope.is_empty() {
                        None
                    } else {
                        trace_idx = &unscoped;
                        role_for(module, nn, &bits, &unscoped)
                    };
                    fallback.ok_or_else(|| {
                        format!(
                            "designator={designator}: cannot infer role (no FDRE in scope \
                             '{src_scope}' has Q or D matching all bits {:?}). For \
                             flattened-instance annotations, ensure the annotation lives on \
                             a wire that connects directly to an FDRE inside the same module.",
                            bits.iter().map(Bit::repr).collect::<Vec<_>>()
                        )
                    })?
                }
            },
        };
        for (bit_index, b) in bits.iter().enumerate() {
            let Bit::Net(_) = b else {
                return Err(format!(
                    "designator={designator} bit={bit_index}: net is tied to a constant \
                     ('{}'), cannot map to an FDRE.",
                    b.repr()
                ));
            };
            let cell = if role == "launch" {
                trace_launch(trace_idx, b, &designator)?
            } else {
                trace_capture(trace_idx, b, &designator)?
            };
            entries.push(Entry {
                partition_id: pid.to_string(),
                iface: iface.clone(),
                signal: designator.clone(),
                designator: designator.clone(),
                bit: bit_index,
                role: role.to_string(),
                fdre_cell: cell,
            });
        }
    }

    // a designator can appear via both port-direction and net forms — keep the first
    // occurrence per (designator, bit), refuse cross-pass cell disagreement
    let mut seen: HashMap<(String, usize), Entry> = HashMap::new();
    let mut final_entries: Vec<Entry> = Vec::new();
    for e in entries {
        let key = (e.designator.clone(), e.bit);
        if let Some(prev) = seen.get(&key) {
            if prev.fdre_cell != e.fdre_cell {
                return Err(format!(
                    "designator={} bit={}: resolved to multiple cells across passes \
                     ({} vs {})",
                    e.designator, e.bit, prev.fdre_cell, e.fdre_cell
                ));
            }
            continue;
        }
        seen.insert(key, e.clone());
        final_entries.push(e);
    }
    final_entries.sort_by(|a, b| (&a.designator, a.bit).cmp(&(&b.designator, b.bit)));

    let launch = final_entries.iter().filter(|e| e.role == "launch").count();
    let capture = final_entries.len() - launch;
    let out = BoundaryDoc {
        version: 1,
        top_module: top_module.to_string(),
        partition_id: pid.to_string(),
        entries: final_entries,
    };
    // exact bytes: indent=2 + trailing newline, write-if-changed
    let content = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())? + "\n";
    let n = out.entries.len();
    let changed = std::fs::read(out_path).ok().as_deref() != Some(content.as_bytes());
    if changed {
        std::fs::write(out_path, &content).map_err(|e| format!("{}: {e}", out_path.display()))?;
    }
    Ok(format!(
        "[boundary_map] {} {}: {n} boundary entries ({launch} launch, {capture} capture)",
        if changed { "wrote" } else { "reused" },
        out_path.display()
    ))
}

#[cfg(test)]
#[path = "tests/boundary_tests.rs"]
mod tests;
