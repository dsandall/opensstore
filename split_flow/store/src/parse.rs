//! parse.rs — every string-scrape in one place.
//!
//! Pure text/bytes → value functions, no I/O and no decisions: tool logs, XDC tokens,
//! bitstream headers, so pipeline code reads as sequencing + decisions and each scrape has
//! a focused unit test. Behavior changes here are key/stats changes and must be deliberate.

use serde_json::{json, Value};
use std::path::Path;

// ── nextpnr route-output scrapes ────────────────────────────────────────────────────────────

/// Last "Max frequency for clock 'X': N MHz" as a NUMBER; null when absent. Feeds
/// bind_stats `fmax_mhz` — recorded, never citable.
pub fn route_log_fmax(log: &str) -> Value {
    let mut last: Option<f64> = None;
    for line in log.lines() {
        let mut rest = line;
        while let Some(i) = rest.find("Max frequency for clock '") {
            rest = &rest[i + 25..];
            if let Some(j) = rest.find("':") {
                let after = rest[j + 2..].trim_start();
                if let Some(tok) = after.split_whitespace().next() {
                    if after[tok.len()..].trim_start().starts_with("MHz") {
                        if let Ok(v) = tok.parse::<f64>() {
                            last = Some(v);
                        }
                    }
                }
            }
        }
    }
    last.map(|v| json!(v)).unwrap_or(Value::Null)
}

/// Last "Max frequency for clock" value as the LITERAL TOKEN: the gen impl record keeps
/// the string nextpnr printed —
/// `nextpnr_fmax_mhz_estimate_never_cite` — so no float round-trip can reshape it.
pub fn nextpnr_log_fmax_token(text: &str) -> Value {
    let mut last: Option<String> = None;
    for line in text.lines() {
        if let Some(i) = line.find("Max frequency for clock") {
            if let Some(j) = line[i..].find(": ") {
                let rest = &line[i + j + 2..];
                if let Some(tok) = rest.split_whitespace().next() {
                    last = Some(tok.to_string());
                }
            }
        }
    }
    last.map(Value::String).unwrap_or(Value::Null)
}

/// Parse nextpnr's split-flow replay summaries without conflating an absent phase with a
/// phase that ran and produced zeroes. `outcome` describes the enclosing nextpnr run
/// (`complete`, `failed`, or `aborted`); a running progress record is promoted to that
/// terminal outcome when the final route summary was not reached.
pub fn routing_replay(log: &str, applicable: bool, outcome: &str) -> Value {
    const LOAD_FIELDS: &[&str] = &[
        "requested_nets",
        "requested_wires",
        "bound_nets",
        "bound_wires",
        "severed_wires",
        "root_dropped_nets",
    ];
    const ROUTE_FIELDS: &[&str] = &[
        "replay_nets",
        "replay_arcs",
        "seeded_arcs",
        "kept_arcs",
        "rerouted_arcs",
        "yielded_nets",
        "iterations",
        "unbound_arcs",
        "router1_tail",
    ];

    let empty_phase = |status: &str, fields: &[&str]| {
        let mut phase = serde_json::Map::new();
        phase.insert("status".into(), json!(status));
        for field in fields {
            phase.insert((*field).into(), Value::Null);
        }
        Value::Object(phase)
    };
    if !applicable {
        return json!({
            "applicable": false,
            "load": empty_phase("not_applicable", LOAD_FIELDS),
            "route": empty_phase("not_applicable", ROUTE_FIELDS),
        });
    }

    let mut phases = serde_json::Map::new();
    for line in log.lines() {
        let Some(start) = line.find("[routing-replay] ") else {
            continue;
        };
        let mut words = line[start + 17..].split_whitespace();
        let Some(phase) = words.next() else { continue };
        let mut fields = serde_json::Map::new();
        for word in words {
            let Some((key, raw)) = word.split_once('=') else {
                continue;
            };
            if let Ok(n) = raw.parse::<i64>() {
                fields.insert(key.to_string(), json!(n));
            } else if key == "status" {
                fields.insert(key.to_string(), json!(raw));
            }
        }
        phases.insert(phase.to_string(), Value::Object(fields));
    }

    let load = phases
        .remove("load")
        .unwrap_or_else(|| empty_phase("not_reached", LOAD_FIELDS));
    let mut route = phases
        .remove("route")
        .or_else(|| phases.remove("progress"))
        .unwrap_or_else(|| empty_phase("not_reached", ROUTE_FIELDS));
    if let Some(fields) = route.as_object_mut() {
        let status = fields.get("status").and_then(Value::as_str);
        if status.is_none() {
            fields.insert(
                "status".into(),
                json!(if outcome == "complete" {
                    "complete"
                } else {
                    outcome
                }),
            );
        } else if status == Some("running") && outcome != "complete" {
            fields.insert("status".into(), json!(outcome));
        }
        for field in ROUTE_FIELDS {
            fields.entry(*field).or_insert(Value::Null);
        }
    }
    let mut load = load;
    if let Some(fields) = load.as_object_mut() {
        fields.entry("status").or_insert(json!("complete"));
        for field in LOAD_FIELDS {
            fields.entry(*field).or_insert(Value::Null);
        }
    }
    json!({"applicable": true, "load": load, "route": route})
}

/// What a himbaechel bind held of its gens (path B), from nextpnr's own summary lines:
///   "Pre-placed: P cell(s) pinned to their reference bel, M not in this design, U with an
///    unknown bel; T tile(s) closed to other cells."
///   "Pre-routed: N net(s) given their reference route (D dangling wire(s) pruned), M not in
///    this design, C collided and left to the router."
/// Fields a run did not print stay null (placement-only prints no Pre-routed line).
pub fn hb_replay(log: &str) -> Value {
    fn nums(line: &str) -> Vec<i64> {
        line.split(|c: char| !c.is_ascii_digit())
            .filter(|t| !t.is_empty())
            .filter_map(|t| t.parse().ok())
            .collect()
    }
    let summary = |prefix: &str, marker: &str| {
        log.lines()
            .rev()
            .filter_map(|l| l.split_once(prefix).map(|(_, r)| r))
            .find(|r| r.contains(marker))
            .map(nums)
    };
    let placed = summary("Pre-placed: ", "pinned to their reference bel");
    let routed = summary("Pre-routed: ", "given their reference route");
    // "D constrained cells (...) were not legal where they were asked to be and are placed freely"
    let dropped = log
        .lines()
        .rev()
        .find(|l| l.contains("constrained cells") && l.contains("were not legal"))
        .map(nums);
    // "Pre-routed: M net(s) with a pin on a cell the placer moved left to the router."
    let moved = log
        .lines()
        .rev()
        .find(|l| l.contains("Pre-routed: ") && l.contains("the placer moved"))
        .map(nums);
    let at = |v: &Option<Vec<i64>>, i: usize| v.as_ref().and_then(|v| v.get(i)).copied();
    json!({
        "cells_pinned": at(&placed, 0),
        "cells_missing": at(&placed, 1),
        "cells_unknown_bel": at(&placed, 2),
        "tiles_closed": at(&placed, 3),
        "cells_dropped_illegal": at(&dropped, 0),
        "nets_replayed": at(&routed, 0),
        "wires_pruned": at(&routed, 1),
        "nets_missing": at(&routed, 2),
        "nets_collided": at(&routed, 3),
        "nets_on_moved_cells": at(&moved, 0),
    })
}

pub fn nextpnr_failure(log: &str, rc: i32) -> Value {
    let (stage, kind) = if log.contains("[import-frozen]") && log.contains("ERROR") {
        ("native_import", "native_import_error")
    } else if log.contains("multiply driven") {
        ("pack", "multiple_driver")
    } else if log.contains("SPLIT_ROUTER_ITER_LIMIT=") {
        ("route", "overuse_plateau")
    } else if log.contains("no legal placement") || log.contains("HeAP") && log.contains("legal") {
        ("place", "legalization_failed")
    } else if log.contains("overused=") || log.contains("failed to route") {
        ("route", "routing_failed")
    } else {
        ("nextpnr", "nonzero_exit")
    };
    json!({"stage": stage, "kind": kind, "rc": rc})
}

// ── XDC scrape ───────────────────────────────────────────────────────────────────────────────
// Mirrors generate_split_xdcs.py's _CREATE_CLOCK_RE + gen-port filter: a create_clock line
// survives into the gen XDC only when its port is a wrapper port (default clk,rst;
// module_gen.mk never overrides --gen-ports). Parsing the TOP xdc with the same filter
// therefore predicts the gen XDC's period at resolve time; at publish time the built gen
// XDC itself is parsed (same function — the filter is a no-op there since only surviving
// lines exist).

/// The wrapper-port set generate_split_xdcs.py defaults to (module_gen.mk never overrides it).
pub const GEN_XDC_PORTS: &[&str] = &["clk", "rst"];

pub fn xdc_requested_period(path: &Path, gen_ports: &[&str]) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let t = line.trim();
        if !t.starts_with("create_clock") {
            continue;
        }
        // port filter: the [get_ports {<port>}] group (the split-xdc regex anchors it at EOL)
        let port = t
            .rfind("[get_ports")
            .and_then(|i| {
                let rest = &t[i..];
                let open = rest.find('{')?;
                let close = rest.find('}')?;
                Some(rest[open + 1..close].trim().to_string())
            })
            .unwrap_or_default();
        if !gen_ports.contains(&port.as_str()) {
            continue;
        }
        // -period <token>: keep the literal token (exact-string constraint, no float parse)
        let mut it = t.split_whitespace();
        while let Some(tok) = it.next() {
            if tok == "-period" {
                if let Some(v) = it.next() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

// ── gen XDC emit ─────────────────────────────────────────────────────────────────────────────
// Output bytes are pinned, header line included: the gen XDC lands in the published obit
// package, so any byte change rotates impl_id → bind_action_key on the next gen rebuild.

/// `[get_ports {<port>}]` anchored at end-of-line starting at `s[i]`; returns the port.
fn get_ports_anchored(s: &str, i: usize) -> Option<String> {
    let rest = s[i..].strip_prefix("[get_ports")?;
    let trimmed = rest.trim_start();
    if trimmed.len() == rest.len() {
        return None;
    }
    let body = trimmed.strip_prefix('{')?;
    let close = body.find('}')?;
    let port = &body[..close];
    if port.is_empty() || !body[close + 1..].strip_prefix(']')?.trim().is_empty() {
        return None;
    }
    Some(port.trim().to_string())
}

fn set_property_port(line: &str) -> Option<(String, String)> {
    let t = line.trim_start().strip_prefix("set_property")?;
    let mut rest = t.strip_prefix(|c: char| c.is_whitespace())?.trim_start();
    let mut take_word = |r: &mut &str| -> Option<String> {
        let end = r.find(char::is_whitespace)?;
        let w = r[..end].to_string();
        *r = r[end..].trim_start();
        (!w.is_empty()).then_some(w)
    };
    let prop = take_word(&mut rest)?;
    let _val = take_word(&mut rest)?;
    let start = line.len() - rest.len();
    Some((prop, get_ports_anchored(line, start)?))
}

fn create_clock_port(line: &str) -> Option<String> {
    let t = line.trim_start().strip_prefix("create_clock")?;
    if t.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    // greedy match: the LAST occurrence that anchors wins
    let base = line.len() - t.len();
    let hits: Vec<usize> = line[base..]
        .match_indices("[get_ports")
        .map(|(i, _)| base + i)
        .collect();
    hits.into_iter()
        .rev()
        .find_map(|i| get_ports_anchored(line, i))
}

/// Emit the gen wrapper XDC from the project XDC: create_clock + set_property lines whose
/// port is a wrapper port survive; each wrapper port must carry PACKAGE_PIN + IOSTANDARD.
/// Skips the write when the bytes are unchanged; returns a report line.
pub fn generate_gen_xdc(
    in_xdc: &str,
    gen_out: &Path,
    gen_ports: &[&str],
) -> Result<String, String> {
    let text = std::fs::read_to_string(in_xdc).map_err(|e| format!("{in_xdc}: {e}"))?;
    let mut kept: Vec<&str> = Vec::new();
    let mut props: std::collections::BTreeMap<&str, Vec<String>> =
        gen_ports.iter().map(|p| (*p, Vec::new())).collect();
    for line in text.split_inclusive('\n') {
        if let Some(port) = create_clock_port(line) {
            if gen_ports.contains(&port.as_str()) {
                kept.push(line);
            }
            continue;
        }
        if let Some((prop, port)) = set_property_port(line) {
            if let Some(seen) = props.get_mut(port.as_str()) {
                kept.push(line);
                seen.push(prop);
            }
        }
    }
    for (port, seen) in &props {
        let missing: Vec<&str> = ["PACKAGE_PIN", "IOSTANDARD"]
            .into_iter()
            .filter(|p| !seen.iter().any(|s| s == p))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "{in_xdc}: port '{port}' missing required properties: {}",
                missing.join(", ")
            ));
        }
    }
    let mut content =
        format!("# Auto-generated by split_flow/generate_split_xdcs.py\n# Source: {in_xdc}\n");
    content.extend(kept.iter().copied());
    let unchanged = std::fs::read(gen_out).is_ok_and(|old| old == content.as_bytes());
    if !unchanged {
        if let Some(dir) = gen_out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(gen_out, &content).map_err(|e| format!("{}: {e}", gen_out.display()))?;
    }
    Ok(format!(
        "[generate_split_xdcs] gen={} ({} lines, {})",
        gen_out.display(),
        kept.len(),
        if unchanged { "unchanged" } else { "updated" }
    ))
}

// ── bitstream IDCODE scrape ─────────────────────────────────────────────────────────────────

/// The Type1 write command targeting the IDCODE register; the next 4 bytes are the IDCODE
/// (the flash boundary rewrites exactly that word).
pub const IDCODE_CMD: [u8; 4] = [0x30, 0x01, 0x80, 0x01];

/// Locate the bitstream's IDCODE: (offset of the 4 IDCODE bytes, lowercase hex). None when
/// no Type1 IDCODE write exists (some tools omit it — the device then accepts any).
pub fn find_idcode(bits: &[u8]) -> Option<(usize, String)> {
    let i = bits.windows(4).position(|w| w == IDCODE_CMD)?;
    if i + 8 > bits.len() {
        return None;
    }
    let hex: String = bits[i + 4..i + 8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some((i + 4, hex))
}

#[cfg(test)]
#[path = "tests/parse_tests.rs"]
mod tests;
