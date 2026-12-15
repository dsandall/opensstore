//! `sstore spec` + `sstore query` — the addressing commands (crate::spec).

use serde_json::{json, Value};

use super::ctx::*;
use super::*;
use crate::spec::{self};
use crate::store;

// ── sstore spec ─────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_spec(a: &SpecArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    let root = c.store_root(a.store.as_deref());
    let memo = root.join("hdl-memo");
    let plan = load_plan(a)?;
    let results = compute_all(a, &c, &plan, Some(&memo))?;
    let arr: Vec<Value> = results
        .iter()
        .map(|r| {
            json!({
                "partition_id": r.partition_id,
                "address": r.address,
                "hasher": r.hasher,
                "slot_sha256": r.slot_sha256,
                "closure_files": r.closure_files,
                "readmem_files": r.readmem_files,
                "unresolved": r.unresolved,
                "notes": r.notes,
                "envelope": r.envelope,
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"partitions": arr})).unwrap()
    );
    Ok(0)
}

// ── sstore query ────────────────────────────────────────────────────────────────────────────

/// Exact-spec impls plus every cached placement of the same HDL: impls are matched
/// by the `hdl_id` their publish recorded. Impls that predate hdl_id are counted and
/// reported as unmatchable, never silently skipped.
pub(super) fn cmd_query(a: &SpecArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    let root = c.store_root(a.store.as_deref());
    let memo = root.join("hdl-memo");
    let plan = load_plan(a)?;
    let results = compute_all(a, &c, &plan, Some(&memo))?;
    // one store scan serves every partition
    let mut all: Vec<(String, Value)> = Vec::new(); // (spec_address, impl.json)
    let mut no_hdl_id = 0usize;
    if let Ok(rd) = std::fs::read_dir(&root) {
        for spec_dir in rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let addr = spec_dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if addr == "hdl-memo" || addr == "actions" {
                continue;
            }
            for v in store::read_impls(&root, &addr) {
                if v.get("hdl_id").and_then(|x| x.as_str()).is_none() {
                    no_hdl_id += 1;
                }
                all.push((addr.clone(), v));
            }
        }
    }

    results.iter().for_each(|r| {
        let hdl_id = spec::canonical_hash(&r.envelope["hdl"]);
        println!(
            "[sstore query] {}: spec {}… hdl {}… (hasher={})",
            r.partition_id,
            &r.address[..16],
            &hdl_id[..16],
            r.hasher
        );
        let mut exact = 0;
        let mut other = 0;
        for (addr, v) in &all {
            if v.get("hdl_id").and_then(|x| x.as_str()) != Some(hdl_id.as_str()) {
                continue;
            }
            let iid = v.get("impl_id").and_then(|x| x.as_str()).unwrap_or("?");
            let seeds = v.get("seeds").cloned().unwrap_or(Value::Null);
            let ts = v.get("timestamp").and_then(|x| x.as_i64()).unwrap_or(0);
            if addr == &r.address {
                exact += 1;
                println!("    EXACT  impl={}… seeds={} ts={}", &iid[..16], seeds, ts);
            } else {
                other += 1;
                println!(
                    "    OTHER-SLOT spec={}… impl={}… seeds={} ts={}",
                    &addr[..16],
                    &iid[..16],
                    seeds,
                    ts
                );
            }
        }
        println!(
            "    {exact} exact-spec impl(s), {other} other placement(s) of this HDL \
             ({} impl(s) total in store{})",
            all.len(),
            if no_hdl_id > 0 {
                format!("; {no_hdl_id} pre-hdl_id impl(s) unmatchable")
            } else {
                String::new()
            }
        );
    });

    Ok(0)
}

// ── sstore floorplan-key ────────────────────────────────────────────────────────────────────

pub(super) fn cmd_floorplan_key(a: &FloorplanKeyArgs) -> Result<i32, CmdErr> {
    let rec = spec::floorplan_content_record(&a.floorplan).map_err(CmdErr::Setup)?;
    println!(
        "{}",
        serde_json::to_string(&rec).expect("record serializes")
    );
    Ok(0)
}
