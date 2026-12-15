//! Native floorplan normalization — the Rust port of `gen/floorplan_schema.py`, so sstore
//! reads floorplans without spawning python on the spec/key paths.
//!
//! AUTHORITY NOTE: this module is the engine-side source of truth for slot specs and
//! floorplan content keys. `floorplan_schema.py` remains for python consumers that
//! cannot link Rust (`pre_place_gen.py` runs inside nextpnr's interpreter; the floorplan
//! generators). The differential test in `tests/floorplan_tests.rs` pins the two
//! implementations to SEMANTIC equality over every example floorplan, so a drift fails
//! the unit gate rather than silently forking cache identity.
//!
//! Port fidelity over elegance: the functions mirror the python one-to-one on a
//! `serde_json::Value` tree (the authored dialect is deliberately loose — optional
//! frames, legacy variants, cosmetic `_`-keys). The canonical serialization relies on
//! serde_json's BTreeMap object ordering (sorted keys) + `to_string` (no spaces), which
//! matches python's `sort_keys=True, separators=(",", ":")` for this integer-coordinate
//! data. Spec addresses and floorplan content keys derive from THESE bytes, not from
//! python-emitted ones (unicode escaping etc. could differ in principle).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "tests/floorplan_tests.rs"]
mod tests;

pub const EDGES: [&str; 4] = ["top", "bottom", "left", "right"];
const HORIZONTAL_EDGES: [&str; 2] = ["left", "right"];
/// pre_place_gen v1 semantics: legacy single zones may be tile-frame
pub const CACHE_SLOT_SCHEMA: i64 = 1;

/// An inclusive integer rectangle in whichever frame the context names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i64,
    pub x1: i64,
    pub y0: i64,
    pub y1: i64,
}

impl Rect {
    fn to_value(self) -> Value {
        json!({"x0": self.x0, "x1": self.x1, "y0": self.y0, "y1": self.y1})
    }

    fn contains(&self, inner: &Rect) -> bool {
        self.x0 <= inner.x0
            && inner.x0 <= inner.x1
            && inner.x1 <= self.x1
            && self.y0 <= inner.y0
            && inner.y0 <= inner.y1
            && inner.y1 <= self.y1
    }
}

fn err(msg: String) -> String {
    format!("floorplan schema: {msg}")
}

/// Drop comments/study keys beginning with '_' recursively (python `strip_cosmetic`).
pub fn strip_cosmetic(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| !k.starts_with('_'))
                .map(|(k, v)| (k.clone(), strip_cosmetic(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(strip_cosmetic).collect()),
        other => other.clone(),
    }
}

/// python ints arrive as JSON numbers; bools are NOT ints here (unlike python, where
/// `int(True)` = 1 — no authored floorplan uses bool coordinates, and the differential
/// test would catch one).
fn as_int(v: &Value, ctx: &str) -> Result<i64, String> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            // float coordinates truncate toward zero like python int()
            if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 {
                    return Ok(f as i64);
                }
            }
            Err(err(format!("{ctx}: coordinates must be integers ({v})")))
        }
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|e| err(format!("{ctx}: coordinates must be integers ({e})"))),
        _ => Err(err(format!("{ctx}: coordinates must be integers ({v})"))),
    }
}

fn int_rect(src: &Value, ctx: &str) -> Result<Rect, String> {
    let m = src
        .as_object()
        .ok_or_else(|| err(format!("{ctx}: expected an object rect")))?;
    let missing: Vec<&str> = ["x0", "x1", "y0", "y1"]
        .into_iter()
        .filter(|k| !m.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        return Err(err(format!("{ctx}: missing keys {missing:?}")));
    }
    let g = |k: &str| as_int(&m[k], ctx);
    let r = Rect {
        x0: g("x0")?,
        x1: g("x1")?,
        y0: g("y0")?,
        y1: g("y1")?,
    };
    if r.x0 > r.x1 {
        return Err(err(format!("{ctx}: x0 > x1")));
    }
    if r.y0 > r.y1 {
        return Err(err(format!("{ctx}: y0 > y1")));
    }
    Ok(r)
}

/// Canonicalize a set of POSSIBLY-OVERLAPPING inclusive grid rectangles: authored form =
/// rect SET, canonical form = the UNION. Mirrors floorplan_schema._union_slabs
/// byte-for-byte; the parity test pins both.
fn rect_list(src: &Value, ctx: &str) -> Result<Vec<Rect>, String> {
    let raw = src
        .get("rects")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| err(format!("{ctx}.rects must be a non-empty list")))?;
    let mut rects = Vec::with_capacity(raw.len());
    for (i, r) in raw.iter().enumerate() {
        rects.push(int_rect(r, &format!("{ctx}.rects[{i}]"))?);
    }
    Ok(union_slabs(&rects))
}

/// Deterministic maximal-horizontal-slab decomposition of a rect-set's union: y-bands
/// cut at every rect edge; per band the x-intervals merge (overlap AND edge-adjacency);
/// vertically-contiguous bands with identical interval lists merge back. A single rect
/// round-trips to itself (simple regions keep their content keys).
fn union_slabs(rects: &[Rect]) -> Vec<Rect> {
    let mut ys: Vec<i64> = rects.iter().flat_map(|r| [r.y0, r.y1 + 1]).collect();
    ys.sort_unstable();
    ys.dedup();
    // (y0, y1, intervals)
    let mut bands: Vec<(i64, i64, Vec<(i64, i64)>)> = Vec::new();
    for w in ys.windows(2) {
        let (ya, yb) = (w[0], w[1]);
        let mut ivs: Vec<(i64, i64)> = rects
            .iter()
            .filter(|r| r.y0 <= ya && yb - 1 <= r.y1)
            .map(|r| (r.x0, r.x1))
            .collect();
        ivs.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for (x0, x1) in ivs {
            match merged.last_mut() {
                Some(last) if x0 <= last.1 + 1 => last.1 = last.1.max(x1),
                _ => merged.push((x0, x1)),
            }
        }
        if !merged.is_empty() {
            match bands.last_mut() {
                Some(last) if last.2 == merged && last.1 + 1 == ya => last.1 = yb - 1,
                _ => bands.push((ya, yb - 1, merged)),
            }
        }
    }
    let mut slabs: Vec<Rect> = bands
        .iter()
        .flat_map(|(y0, y1, ivs)| {
            ivs.iter().map(|&(x0, x1)| Rect {
                x0,
                x1,
                y0: *y0,
                y1: *y1,
            })
        })
        .collect();
    slabs.sort_by_key(|r| (r.x0, r.y0, r.x1, r.y1));
    slabs
}

/// `a` minus `b` as up to four disjoint rects (inclusive coords) — union containment.
fn rect_minus(a: &Rect, b: &Rect) -> Vec<Rect> {
    if a.x0 > b.x1 || b.x0 > a.x1 || a.y0 > b.y1 || b.y0 > a.y1 {
        return vec![*a];
    }
    let mut out = Vec::new();
    if a.y0 < b.y0 {
        out.push(Rect {
            x0: a.x0,
            x1: a.x1,
            y0: a.y0,
            y1: b.y0 - 1,
        });
    }
    if a.y1 > b.y1 {
        out.push(Rect {
            x0: a.x0,
            x1: a.x1,
            y0: b.y1 + 1,
            y1: a.y1,
        });
    }
    let (ym0, ym1) = (a.y0.max(b.y0), a.y1.min(b.y1));
    if a.x0 < b.x0 {
        out.push(Rect {
            x0: a.x0,
            x1: b.x0 - 1,
            y0: ym0,
            y1: ym1,
        });
    }
    if a.x1 > b.x1 {
        out.push(Rect {
            x0: b.x1 + 1,
            x1: a.x1,
            y0: ym0,
            y1: ym1,
        });
    }
    out
}

fn rect_bbox(rects: &[Rect]) -> Rect {
    Rect {
        x0: rects.iter().map(|r| r.x0).min().unwrap(),
        x1: rects.iter().map(|r| r.x1).max().unwrap(),
        y0: rects.iter().map(|r| r.y0).min().unwrap(),
        y1: rects.iter().map(|r| r.y1).max().unwrap(),
    }
}

/// A `width`-deep boundary band on one edge of a gen region, IN NEXTPNR-GRID COORDS (the
/// placement frame; render-top == low grid_y).
pub fn edge_band_grid(g: Rect, edge: &str, width: i64) -> Result<Rect, String> {
    if !EDGES.contains(&edge) {
        return Err(err(format!(
            "unknown edge {edge:?}; expected one of {EDGES:?}"
        )));
    }
    let w = width.max(1);
    Ok(match edge {
        "right" => Rect {
            x0: g.x0.max(g.x1 - w + 1),
            x1: g.x1,
            y0: g.y0,
            y1: g.y1,
        },
        "left" => Rect {
            x0: g.x0,
            x1: g.x1.min(g.x0 + w - 1),
            y0: g.y0,
            y1: g.y1,
        },
        "top" => Rect {
            x0: g.x0,
            x1: g.x1,
            y0: g.y0,
            y1: g.y1.min(g.y0 + w - 1),
        },
        _ => Rect {
            x0: g.x0,
            x1: g.x1,
            y0: g.y0.max(g.y1 - w + 1),
            y1: g.y1,
        },
    })
}

/// Authored region blocks keyed by partition id; legacy maps to `<legacy>`.
pub fn raw_regions(floorplan: &Value) -> Result<BTreeMap<String, Value>, String> {
    if let Some(regs) = floorplan.get("gen_regions") {
        let m = regs
            .as_object()
            .ok_or_else(|| err("gen_regions must be an object".into()))?;
        return Ok(m.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    }
    if let Some(legacy) = floorplan.get("gen_master_region") {
        return Ok([("<legacy>".to_string(), legacy.clone())].into());
    }
    Err(err(
        "expected gen_regions or legacy gen_master_region".into()
    ))
}

struct NormRegion {
    grid: Rect,
    rects: Option<Vec<Rect>>,
    display: Map<String, Value>,
    vivado_clb: Option<Rect>,
}

fn normalize_region(block: &Value, partition_id: &str) -> Result<NormRegion, String> {
    let ctx = format!("{partition_id}.region");
    let mut display = Map::new();
    let mut vivado_clb = None;
    if let Some(v) = block.get("vivado_clb") {
        let r = int_rect(v, &format!("{ctx}.vivado_clb"))?;
        vivado_clb = Some(r);
        display.insert("vivado_clb".into(), r.to_value());
    }
    if let Some(v) = block.get("vivado_int") {
        display.insert(
            "vivado_int".into(),
            int_rect(v, &format!("{ctx}.vivado_int"))?.to_value(),
        );
    }

    let grid_src = block
        .get("nextpnr_grid")
        .ok_or_else(|| err(format!("{ctx}: missing nextpnr_grid")))?;
    if grid_src.get("rects").is_some() {
        let rects = rect_list(grid_src, &format!("{ctx}.nextpnr_grid"))?;
        return Ok(NormRegion {
            grid: rect_bbox(&rects),
            rects: Some(rects),
            display,
            vivado_clb,
        });
    }
    let mut grid_src = grid_src.clone();
    if grid_src.get("y0").is_none() {
        let clb = vivado_clb.ok_or_else(|| {
            err(format!(
                "{ctx}.nextpnr_grid: missing y0 and no vivado_clb to derive it"
            ))
        })?;
        // Same conversion as pre_place_gen.py.
        let y1 = as_int(
            grid_src
                .get("y1")
                .ok_or_else(|| err(format!("{ctx}.nextpnr_grid: missing keys [\"y0\"]")))?,
            &format!("{ctx}.nextpnr_grid"),
        )?;
        grid_src
            .as_object_mut()
            .unwrap()
            .insert("y0".into(), json!(y1 - (clb.y1 - clb.y0)));
    }
    Ok(NormRegion {
        grid: int_rect(&grid_src, &format!("{ctx}.nextpnr_grid"))?,
        rects: None,
        display,
        vivado_clb,
    })
}

fn nearest_horizontal_edge(
    partition_id: &str,
    my_clb: Option<Rect>,
    all_blocks: &BTreeMap<String, Value>,
    fallback: &str,
) -> String {
    let fallback = if HORIZONTAL_EDGES.contains(&fallback) {
        fallback
    } else {
        "right"
    };
    let Some(my) = my_clb else {
        return fallback.to_string();
    };
    let mut best_gap: Option<i64> = None;
    let mut best_edge = fallback.to_string();
    for (pid, other_block) in all_blocks {
        if pid == partition_id {
            continue;
        }
        // python only needs x0/x1 present; reuse int_rect leniently via direct reads
        let Some(o) = other_block.get("vivado_clb").and_then(Value::as_object) else {
            continue;
        };
        let (Some(ox0), Some(ox1)) = (
            o.get("x0").and_then(Value::as_i64),
            o.get("x1").and_then(Value::as_i64),
        ) else {
            continue;
        };
        let gap_right = if ox0 > my.x1 {
            Some(ox0 - my.x1 - 1)
        } else {
            None
        };
        let gap_left = if my.x0 > ox1 {
            Some(my.x0 - ox1 - 1)
        } else {
            None
        };
        for (gap, edge) in [(gap_right, "right"), (gap_left, "left")] {
            if let Some(g) = gap {
                if best_gap.is_none() || g < best_gap.unwrap() {
                    best_gap = Some(g);
                    best_edge = edge.to_string();
                }
            }
        }
    }
    best_edge
}

/// Match resolve_boundary_zone(auto)'s CLB/tile rectangle semantics.
fn auto_legacy_tile_rect(
    block: &Value,
    all_blocks: &BTreeMap<String, Value>,
    partition_id: &str,
    bz: &Map<String, Value>,
) -> Result<(Rect, String, i64), String> {
    let clb = int_rect(
        block.get("vivado_clb").unwrap_or(&json!({})),
        &format!("{partition_id}.vivado_clb"),
    )?;
    let authored_w = match bz.get("width").or_else(|| bz.get("width_cols")) {
        Some(v) => as_int(v, &format!("{partition_id}.boundary.width"))?,
        None => 2,
    };
    let width = authored_w.min(clb.x1 - clb.x0 + 1).max(1);
    let fallback = bz.get("edge").and_then(Value::as_str).unwrap_or("right");
    let edge = nearest_horizontal_edge(partition_id, Some(clb), all_blocks, fallback);
    let (x0, x1) = if edge == "right" {
        (clb.x1 - width + 1, clb.x1)
    } else {
        (clb.x0, clb.x0 + width - 1)
    };
    Ok((
        Rect {
            x0,
            x1,
            y0: clb.y0,
            y1: clb.y1,
        },
        edge,
        width,
    ))
}

fn grid_zone_from_spec(
    spec: &Value,
    region_grid: Rect,
    ctx: &str,
) -> Result<Map<String, Value>, String> {
    let mut zone = Map::new();
    zone.insert("frame".into(), json!("grid"));
    let edge_checked = |edge: Option<&Value>| -> Result<Option<String>, String> {
        match edge.and_then(Value::as_str) {
            Some(e) if EDGES.contains(&e) => Ok(Some(e.to_string())),
            Some(e) => Err(err(format!("{ctx}.edge={e:?}; expected one of {EDGES:?}"))),
            None if edge.is_some() && !edge.unwrap().is_null() => Err(err(format!(
                "{ctx}.edge={:?}; expected one of {EDGES:?}",
                edge.unwrap()
            ))),
            None => Ok(None),
        }
    };
    if spec.get("rects").is_some() {
        let rects = rect_list(spec, ctx)?;
        zone.insert(
            "rects".into(),
            Value::Array(rects.iter().map(|r| r.to_value()).collect()),
        );
        if let Some(e) = edge_checked(spec.get("edge"))? {
            zone.insert("edge".into(), json!(e));
        }
        return Ok(zone);
    }
    if let Some(g) = spec.get("nextpnr_grid") {
        zone.insert(
            "rect".into(),
            int_rect(g, &format!("{ctx}.nextpnr_grid"))?.to_value(),
        );
        if let Some(e) = edge_checked(spec.get("edge"))? {
            zone.insert("edge".into(), json!(e));
        }
        return Ok(zone);
    }
    let edge = spec
        .get("edge")
        .and_then(Value::as_str)
        .filter(|e| EDGES.contains(e))
        .ok_or_else(|| {
            err(format!(
                "{ctx}: expected edge in {EDGES:?} or explicit nextpnr_grid"
            ))
        })?;
    let width = match spec.get("width").or_else(|| spec.get("width_cols")) {
        Some(v) => as_int(v, &format!("{ctx}.width"))?,
        None => 2,
    };
    zone.insert(
        "rect".into(),
        edge_band_grid(region_grid, edge, width)?.to_value(),
    );
    zone.insert("edge".into(), json!(edge));
    zone.insert("width".into(), json!(width));
    Ok(zone)
}

fn expected_ports_by_iface(expected_ports: Option<&[Value]>) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in expected_ports.unwrap_or(&[]) {
        let (Some(iface), Some(name)) = (
            p.get("iface").and_then(Value::as_str),
            p.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        out.entry(iface.to_string())
            .or_default()
            .push(name.to_string());
    }
    for names in out.values_mut() {
        names.sort();
    }
    out
}

fn normalize_boundary(
    block: &Value,
    all_blocks: &BTreeMap<String, Value>,
    partition_id: &str,
    region_grid: Rect,
    expected_ports: Option<&[Value]>,
) -> Result<Map<String, Value>, String> {
    let default_bz = json!({"strategy": "auto"});
    let bz = match block.get("boundary_zone") {
        Some(v) if !v.is_null() => v,
        _ => &default_bz,
    };
    let bz = bz
        .as_object()
        .ok_or_else(|| err(format!("{partition_id}.boundary_zone must be an object")))?;
    let by_iface = expected_ports_by_iface(expected_ports);

    if bz.contains_key("interfaces") {
        let mut interfaces = Map::new();
        let mut seen: std::collections::BTreeSet<String> = Default::default();
        let iface_map: BTreeMap<String, Value> = bz
            .get("interfaces")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        for (name, spec) in &iface_map {
            let mut zone = grid_zone_from_spec(
                spec,
                region_grid,
                &format!("{partition_id}.boundary.interfaces.{name}"),
            )?;
            let authored: std::collections::BTreeSet<String> = spec
                .get("signals")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|s| match s {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let signals: Vec<String> = if authored.is_empty() {
                by_iface.get(name).cloned().unwrap_or_default()
            } else {
                authored.into_iter().collect()
            };
            let overlap: Vec<&String> = signals.iter().filter(|s| seen.contains(*s)).collect();
            if !overlap.is_empty() {
                return Err(err(format!(
                    "{partition_id}: signals assigned to multiple interfaces: {overlap:?}"
                )));
            }
            seen.extend(signals.iter().cloned());
            if !signals.is_empty() {
                zone.insert("signals".into(), json!(signals));
            }
            interfaces.insert(name.clone(), Value::Object(zone));
        }
        let mut out = Map::new();
        out.insert("mode".into(), json!("interfaces"));
        out.insert("interfaces".into(), Value::Object(interfaces));
        if let Some(d) = bz.get("default") {
            out.insert(
                "default".into(),
                Value::Object(grid_zone_from_spec(
                    d,
                    region_grid,
                    &format!("{partition_id}.boundary.default"),
                )?),
            );
        }
        return Ok(out);
    }

    let strategy = bz.get("strategy").and_then(Value::as_str).unwrap_or("auto");
    if strategy == "context" {
        return Err(err(format!(
            "{partition_id}: boundary_zone strategy='context' is not implemented"
        )));
    }
    if strategy != "auto" && strategy != "manual" {
        return Err(err(format!(
            "{partition_id}: unknown boundary_zone strategy {strategy:?}"
        )));
    }

    if strategy == "manual" {
        let grid_hint = int_rect(
            bz.get("nextpnr_grid").ok_or_else(|| {
                err(format!(
                    "{partition_id}.boundary: manual requires nextpnr_grid"
                ))
            })?,
            &format!("{partition_id}.boundary.nextpnr_grid"),
        )?;
        let edge = match bz.get("edge") {
            Some(Value::String(e)) if EDGES.contains(&e.as_str()) => Some(e.clone()),
            Some(Value::Null) | None => None,
            Some(other) => {
                return Err(err(format!(
                    "{partition_id}.boundary.edge={other:?}; expected one of {EDGES:?}"
                )))
            }
        };
        // Compatibility: pre_place_gen legacy path filters using _zone_clb when present.
        let mut default = Map::new();
        if let Some(clb) = bz.get("vivado_clb") {
            let rect = int_rect(clb, &format!("{partition_id}.boundary.vivado_clb"))?;
            default.insert("frame".into(), json!("tile"));
            default.insert("rect".into(), rect.to_value());
            default.insert("grid_hint".into(), grid_hint.to_value());
        } else {
            default.insert("frame".into(), json!("grid"));
            default.insert("rect".into(), grid_hint.to_value());
        }
        if let Some(e) = edge {
            default.insert("edge".into(), json!(e));
        }
        if let Some(w) = bz.get("width").or_else(|| bz.get("width_cols")) {
            default.insert(
                "width".into(),
                json!(as_int(w, &format!("{partition_id}.boundary.width"))?),
            );
        }
        let mut out = Map::new();
        out.insert("mode".into(), json!("single"));
        out.insert("strategy".into(), json!("manual"));
        out.insert("default".into(), Value::Object(default));
        return Ok(out);
    }

    let (rect, edge, width) = auto_legacy_tile_rect(block, all_blocks, partition_id, bz)?;
    let mut default = Map::new();
    default.insert("frame".into(), json!("tile"));
    default.insert("rect".into(), rect.to_value());
    default.insert("edge".into(), json!(edge));
    default.insert("width".into(), json!(width));
    let mut out = Map::new();
    out.insert("mode".into(), json!("single"));
    out.insert("strategy".into(), json!("auto"));
    out.insert("default".into(), Value::Object(default));
    Ok(out)
}

/// The canonical normalized envelope (python `normalize_floorplan`).
/// `expected_ports_by_partition` maps partition_id → the plan's expected_ports list.
pub fn normalize_floorplan(
    floorplan: &Value,
    expected_ports_by_partition: &BTreeMap<String, Vec<Value>>,
) -> Result<Value, String> {
    let regs = raw_regions(floorplan)?;
    let mut regions = Map::new();
    for (pid, block) in &regs {
        let region = normalize_region(block, pid)?;
        let boundary = normalize_boundary(
            block,
            &regs,
            pid,
            region.grid,
            expected_ports_by_partition.get(pid).map(Vec::as_slice),
        )?;
        // Validate grid-frame INTERFACE zones sit inside the region (authored,
        // multi-edge). Tile-frame zones are legacy-frame (containment not meaningful);
        // the single `default` boundary is NOT containment-checked (device-true corner
        // band may hug/extend past the region — see the python original).
        if let Some(ifaces) = boundary.get("interfaces").and_then(Value::as_object) {
            let region_rects: Vec<Rect> = region.rects.clone().unwrap_or_else(|| vec![region.grid]);
            for zone in ifaces.values() {
                if zone.get("frame").and_then(Value::as_str) != Some("grid") {
                    continue;
                }
                let zone_rects: Vec<Rect> = match zone.get("rects").and_then(Value::as_array) {
                    Some(rs) => rs
                        .iter()
                        .map(|r| int_rect(r, "zone"))
                        .collect::<Result<_, _>>()?,
                    None => vec![int_rect(zone.get("rect").unwrap(), "zone")?],
                };
                for rect in &zone_rects {
                    // UNION containment (mirrors floorplan_schema.py):
                    // subtract every slab; any remainder is genuinely outside
                    let mut remainder = vec![*rect];
                    for outer in &region_rects {
                        let mut nxt = Vec::new();
                        for piece in &remainder {
                            nxt.extend(rect_minus(piece, outer));
                        }
                        remainder = nxt;
                        if remainder.is_empty() {
                            break;
                        }
                    }
                    if !remainder.is_empty() {
                        return Err(err(format!(
                            "{pid}: boundary interface zone {rect:?} outside region {region_rects:?}"
                        )));
                    }
                }
            }
        }
        let mut region_norm = Map::new();
        region_norm.insert("grid".into(), region.grid.to_value());
        if let Some(rects) = &region.rects {
            region_norm.insert(
                "rects".into(),
                Value::Array(rects.iter().map(|r| r.to_value()).collect()),
            );
        }
        let mut entry = Map::new();
        entry.insert("region".into(), Value::Object(region_norm));
        entry.insert("boundary".into(), Value::Object(boundary));
        entry.insert("display".into(), Value::Object(region.display.clone()));
        entry.insert("source_floorplan_block".into(), strip_cosmetic(block));
        regions.insert(pid.clone(), Value::Object(entry));
    }
    Ok(json!({"schema": CACHE_SLOT_SCHEMA, "regions": regions}))
}

/// partition_id → expected_ports from a split_flow plan (python
/// `expected_ports_by_partition_from_plan`).
pub fn expected_ports_from_plan(plan: &Value) -> BTreeMap<String, Vec<Value>> {
    let mut out = BTreeMap::new();
    for p in plan
        .get("partitions")
        .and_then(Value::as_array)
        .unwrap_or(&vec![])
    {
        if let Some(pid) = p.get("partition_id").and_then(Value::as_str) {
            let ports = p
                .get("expected_ports")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            out.insert(pid.to_string(), ports);
        }
    }
    out
}

/// The normalized slot spec for one partition (python `cache_slot_spec_from_file`):
/// legacy `gen_master_region` floorplans map any requested partition to `<legacy>`.
pub fn cache_slot_spec(norm: &Value, partition_id: &str) -> Result<Value, String> {
    let regions = norm
        .get("regions")
        .and_then(Value::as_object)
        .ok_or_else(|| err("normalized envelope has no regions".into()))?;
    let r = regions
        .get(partition_id)
        .or_else(|| regions.get("<legacy>"))
        .ok_or_else(|| {
            err(format!(
                "partition {partition_id:?} not found in gen_regions; known={:?}",
                regions.keys().collect::<Vec<_>>()
            ))
        })?;
    Ok(json!({
        "schema": CACHE_SLOT_SCHEMA,
        "semantics": "pre_place_gen_v1",
        "region": r["region"],
        "boundary": r["boundary"],
    }))
}

/// Canonical bytes: serde_json Value objects are BTreeMap-backed (sorted keys) and
/// `to_string` emits no whitespace — the Rust analogue of python's
/// `json.dumps(sort_keys=True, separators=(",", ":"))`.
pub fn canonical(v: &Value) -> String {
    serde_json::to_string(v).expect("Value serialization cannot fail")
}

pub fn load(path: &std::path::Path) -> Result<Value, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| err(format!("cannot read floorplan {}: {e}", path.display())))?;
    serde_json::from_slice(&bytes).map_err(|e| {
        err(format!(
            "floorplan {} is not valid JSON: {e}",
            path.display()
        ))
    })
}

/// The floorplan CONTENT envelope: canonical bytes of the plan-independent normalized
/// floorplan. `opensstore_contract::floorplan_content_key` over these bytes is the
/// vault's floorplan option value.
pub fn content_envelope(path: &std::path::Path) -> Result<String, String> {
    Ok(canonical(&normalize_floorplan(
        &load(path)?,
        &BTreeMap::new(),
    )?))
}

/// The canonical slot-spec text for one partition — the spec-address digest input.
pub fn slot_spec_canonical(
    floorplan: &std::path::Path,
    plan: &Value,
    partition_id: &str,
) -> Result<String, String> {
    let ep = expected_ports_from_plan(plan);
    let norm = normalize_floorplan(&load(floorplan)?, &ep)?;
    Ok(canonical(&cache_slot_spec(&norm, partition_id)?))
}
