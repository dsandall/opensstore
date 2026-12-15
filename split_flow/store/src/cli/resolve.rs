//! `sstore resolve` — THE gen store path: HIT => materialize, MISS => build + publish.

use serde_json::{json, Map, Value};
use std::path::Path;

use super::ctx::*;
use super::*;
use crate::pipeline::gen;
use crate::store;
use crate::store::resolve::{self, Constraints, ImplRecord};

// ── sstore resolve ────────────────────────────────────────────────────────────────────────────

pub(super) fn resolve_flow(a: &ResolveArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    let plan = load_plan(&a.spec)?;
    let root = c.store_root(a.spec.store.as_deref());
    let memo = root.join("hdl-memo");
    let results = compute_all(&a.spec, &c, &plan, Some(&memo))?;

    // Constraints. Seed: --seed flag, else the GEN_SEED env. Clock: the top XDC parsed with
    // the gen-port filter — the same period the
    // gen build will bake into genX.xdc, so constraint and record can only agree.
    let seed = a
        .seed
        .clone()
        .or_else(|| std::env::var("GEN_SEED").ok())
        .filter(|s| !s.is_empty());
    let requested_period = plan.xdc.as_ref().and_then(|x| {
        crate::parse::xdc_requested_period(Path::new(x), crate::parse::GEN_XDC_PORTS)
    });

    let mut sel_partitions = Map::new();
    let mut misses: Vec<usize> = Vec::new(); // indices into plan.parts/results
    let mut hits = 0usize;

    for (i, (e, r)) in plan.parts.iter().zip(results.iter()).enumerate() {
        let pid = &e.input.partition_id;
        let constraints = Constraints {
            seed: seed.clone(),
            requested_period: requested_period.clone(),
            wrapper_top: e.wrapper_top.clone(),
            // always Some: env or the contract default — pre-knob impls (field
            // absent = stock) fit exactly when the consumer runs stock.
            heap_beta: Some(crate::pipeline::tools::gen_heap_beta()),
            ff_spread: Some(crate::pipeline::tools::gen_ff_spread()),
            route_confine_margin: Some(crate::pipeline::tools::gen_route_confine_margin()),
            synth_flags: Some(std::env::var("SPLIT_GEN_SYNTH_FLAGS").unwrap_or_default()),
        };
        let records: Vec<ImplRecord> = store::read_impls(&root, &r.address)
            .iter()
            .filter_map(ImplRecord::from_json)
            .collect();
        let sel = resolve::select_report(&records, &constraints);
        match &sel.chosen {
            Some(imp) => {
                let impl_dir = store::spec_dir(&root, &r.address).join(&imp.impl_id);
                let dest = obit_dest(&a.build_dir_template, pid);
                // integrity failure REFUSES the build loudly (a corrupt store must never
                // silently degrade into a rebuild that masks it) — hard error by design.
                store::materialize(&impl_dir, Path::new(&dest)).map_err(|err| {
                    format!("{pid}: store impl {}… refused: {err}", &imp.impl_id[..16])
                })?;
                println!(
                    "[sstore] {pid}: HIT  {}… impl={}… ({} candidates, {} fit; {}) -> {dest}",
                    &r.address[..16],
                    &imp.impl_id[..16],
                    sel.candidates,
                    sel.fit,
                    sel.reason
                );
                hits += 1;
                sel_partitions.insert(
                    pid.clone(),
                    json!({
                        "spec_address": r.address, "hasher": r.hasher, "outcome": "hit",
                        "impl_id": imp.impl_id, "candidates": sel.candidates, "fit": sel.fit,
                        "reason": sel.reason,
                    }),
                );
            }
            None => {
                println!(
                    "[sstore] {pid}: MISS {}… ({} candidates, {} fit; {}) -> must build",
                    &r.address[..16],
                    sel.candidates,
                    sel.fit,
                    sel.reason
                );
                sel_partitions.insert(
                    pid.clone(),
                    json!({
                        "spec_address": r.address, "hasher": r.hasher, "outcome": "miss",
                        "impl_id": Value::Null, "candidates": sel.candidates, "fit": sel.fit,
                        "reason": sel.reason,
                    }),
                );
                misses.push(i);
            }
        }
    }
    println!(
        "[sstore] {hits} hit / {} miss over {} gens (store: {})",
        misses.len(),
        plan.parts.len(),
        root.display()
    );

    let mut miss_build = Value::Null;
    let mut build_rc: Option<i32> = None;
    if !misses.is_empty() && a.build_misses {
        // Misses run the gen pipeline (pipeline/gen.rs), each a clean-room run of the whole
        // recipe. Bounded thread fan-out; each gen owns its build dir, the shared frontend
        // artifacts are read-only here (built by `sstore frontend` before us).
        let jobs = (if a.jobs > 0 { a.jobs } else { misses.len() }).max(1);
        let targets: Vec<String> = misses
            .iter()
            .map(|&i| plan.parts[i].input.partition_id.clone())
            .collect();
        // A pipeline-precondition failure (no host nextpnr, …) must not skip the selections
        // drop below — a partial run stays attributable — so it lands in miss_build/rc, not `?`.
        let mut failures: Vec<String> = Vec::new();
        let mut wall_ms = 0u64;
        match gen::PipelineEnv::new(
            &c.repo_root,
            &c.cwd,
            &a.spec.plan.to_string_lossy(),
            &plan.raw,
            &a.spec.floorplan.to_string_lossy(),
            &a.spec.part,
            c.nextpnr_bin(a.spec.nextpnr_bin.as_deref()).as_deref(),
            &a.build_dir_template,
            &seed,
            c.store_root(a.spec.store.as_deref()),
        ) {
            Err(e) => failures.push(e),
            Ok(penv) => {
                println!(
                    "[sstore] building {} miss(es) via the gen pipeline (jobs={jobs}): {}",
                    misses.len(),
                    targets.join(" ")
                );
                let t0 = std::time::Instant::now();
                let queue: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(misses.clone());
                let fail_mx: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
                std::thread::scope(|s| {
                    for _ in 0..jobs.min(misses.len()) {
                        s.spawn(|| loop {
                            let i = match queue.lock().unwrap().pop() {
                                Some(i) => i,
                                None => break,
                            };
                            let e = &plan.parts[i];
                            let wt = e.wrapper_top.as_deref().unwrap_or(&e.input.partition_id);
                            if let Err(err) = gen::build_gen(
                                &penv,
                                &e.input.partition_id,
                                wt,
                                &e.input.sources,
                                &results[i],
                            ) {
                                fail_mx.lock().unwrap().push(err);
                            }
                        });
                    }
                });
                wall_ms = t0.elapsed().as_millis() as u64;
                failures = fail_mx.into_inner().unwrap();
            }
        }
        miss_build = json!({
            "targets": targets, "jobs": jobs, "wall_ms": wall_ms,
            "runner": "pipeline_gen",
            "rc": if failures.is_empty() { 0 } else { 1 },
        });
        if !failures.is_empty() {
            for f in &failures {
                eprintln!("[sstore] pipeline: {f}");
            }
            build_rc = Some(1);
        } else {
            // publish every fresh build (atomic tmp+rename; an identical-impl_id republish is
            // a no-op), then record the selection as "built".
            let image_id = docker_image_id();
            let ver = version(&c.repo_root);
            for &i in &misses {
                let e = &plan.parts[i];
                let r = &results[i];
                let pid = e.input.partition_id.clone();
                let (impl_id, _record) = publish_built(
                    &root,
                    &a.build_dir_template,
                    e,
                    r,
                    &seed,
                    &image_id,
                    &ver,
                    wall_ms,
                    misses.len(),
                )?;
                println!(
                    "[sstore] {pid}: built + published impl={}… (seed={seed:?})",
                    &impl_id[..16]
                );
                sel_partitions.insert(
                    pid,
                    json!({
                        "spec_address": r.address, "hasher": r.hasher, "outcome": "built",
                        "impl_id": impl_id, "candidates": 0, "fit": 0,
                        "reason": "miss: built via gen pipeline, published",
                    }),
                );
            }
        }
    }

    // Selection records → bind_stats ingestion. Written even on
    // a failed miss build so a partial run is still attributable.
    if let Some(out) = &a.selections_out {
        // The floorplan CONTENT record: the floorplan is an option axis like bind_style,
        // keyed by its normalized content — never a path.
        // Hard error: resolve just normalized this floorplan for slot specs, so a
        // key-computation failure here is a real fault, not a missing feature.
        let floorplan = crate::spec::floorplan_content_record(Path::new(&a.spec.floorplan))?;
        let sel = json!({
            "schema": 1,
            "sstore_version": version(&c.repo_root),
            "store_root": root.to_string_lossy(),
            "constraints": {"seed": seed, "requested_period": requested_period},
            "floorplan": floorplan,
            "partitions": Value::Object(sel_partitions),
            "miss_build": miss_build,
        });
        if let Some(parent) = out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(out, serde_json::to_vec_pretty(&sel).unwrap())
            .map_err(|e| format!("cannot write selections {}: {e}", out.display()))?;
    }

    if let Some(rc) = build_rc {
        eprintln!("[sstore] ERROR: miss build failed (rc={rc})");
        return Ok(rc);
    }
    Ok(0)
}

pub(super) fn obit_dest(template: &str, pid: &str) -> String {
    let dir = template.replace("{partition_id}", pid);
    format!("{dir}/{pid}.obit")
}
