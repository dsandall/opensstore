//! `sstore build` + `sstore publish` — one gen through the pipeline, then into the store.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use super::ctx::*;
use super::*;
use crate::pipeline::gen;
use crate::spec::{self, SpecResult};
use crate::store;

// ── sstore build ─────────────────────────────────────────────────────────────────────────────

pub(super) fn build_flow(a: &BuildArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    if a.spec.partition.is_none() {
        return Err("build requires --partition".into());
    }
    let plan = load_plan(&a.spec)?; // --partition filter leaves exactly the one entry
    let e = plan.parts.first().ok_or("partition not found in plan")?;
    let root = c.store_root(a.spec.store.as_deref());
    let memo = root.join("hdl-memo");
    let results = compute_all(&a.spec, &c, &plan, Some(&memo))?;
    let r = &results[0];

    let seed = a
        .seed
        .clone()
        .or_else(|| std::env::var("GEN_SEED").ok())
        .filter(|s| !s.is_empty());
    let penv = gen::PipelineEnv::new(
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
    )?;
    let wt = e.wrapper_top.as_deref().unwrap_or(&e.input.partition_id);
    gen::build_gen(&penv, &e.input.partition_id, wt, &e.input.sources, r)?;

    let (impl_id, _record) = publish_built(
        &root,
        &a.build_dir_template,
        e,
        r,
        &seed,
        &docker_image_id(),
        &version(&c.repo_root),
        0,
        1,
    )?;
    println!(
        "[sstore] {}: built + published impl={}… under spec {}…",
        e.input.partition_id,
        &impl_id[..16],
        &r.address[..16]
    );
    Ok(0)
}

/// The impl record + publish, for one freshly built gen.
#[allow(clippy::too_many_arguments)]
pub(super) fn publish_built(
    root: &Path,
    build_dir_template: &str,
    e: &PartEntry,
    r: &SpecResult,
    seed: &Option<String>,
    image_id: &Option<String>,
    ver: &str,
    batch_wall_ms: u64,
    batch_size: usize,
) -> Result<(String, Value), String> {
    let pid = &e.input.partition_id;
    let build_dir = build_dir_template.replace("{partition_id}", pid);
    let obit = PathBuf::from(obit_dest(build_dir_template, pid));
    if !obit.is_dir() {
        return Err(format!(
            "{pid}: {} missing after the miss build (make succeeded but produced no obit?)",
            obit.display()
        ));
    }
    let members = store::dir_members(&obit)?;
    let impl_id = store::impl_id_of(&members);

    // requested period from the ACTUAL gen XDC the build consumed (authoritative record);
    // the resolve-time constraint was derived from the top XDC with the same filter, so the
    // two can only agree.
    let gen_xdc = e
        .wrapper_top
        .as_ref()
        .map(|wt| PathBuf::from(&build_dir).join(format!("{wt}.xdc")));
    let requested_period = gen_xdc
        .as_ref()
        .and_then(|p| crate::parse::xdc_requested_period(p, crate::parse::GEN_XDC_PORTS));

    // nextpnr's own fmax estimate — recorded for provenance, NEVER citable (the
    // field name carries the warning so a grep for the number finds the rule).
    let fmax = nextpnr_log_fmax(&PathBuf::from(&build_dir).join("nextpnr.log"));

    let member_map: Map<String, Value> = members
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let record = json!({
        "impl_id": impl_id,
        "spec_address": r.address,
        "partition_id": pid,
        "wrapper_top": e.wrapper_top,
        // a LIST: every seed known to reproduce these exact bytes (store.rs merges on
        // impl_id collision); this build contributes one entry (None = unseeded).
        "seeds": [seed],
        "requested_period": requested_period,
        "nextpnr_fmax_mhz_estimate_never_cite": fmax,
        "oracle_fmax": Value::Null,
        // the routing-confinement margin THIS build's P&R ran under (recorded even at
        // default — same resolver as the env composition, so record and run cannot
        // diverge). NOT key material: a different margin yields a
        // different impl_id (bytes differ), and this field says which margin made it.
        "route_confine_margin": crate::pipeline::tools::gen_route_confine_margin(),
        // gen placement spread: recorded even at default, and a selection
        // constraint (resolve::fits) — an impl built at another spread never serves
        // a consumer requesting this one.
        "heap_beta": crate::pipeline::tools::gen_heap_beta(),
        "ff_spread": crate::pipeline::tools::gen_ff_spread(),
        "synth_flags": std::env::var("SPLIT_GEN_SYNTH_FLAGS").ok().filter(|s| !s.is_empty()),
        "yosys_image": crate::exec::runtime::current().image(),
        "execution_mode": match crate::exec::runtime::current().bulk().backend {
            crate::exec::runtime::ExecutionMode::Native => "native",
            crate::exec::runtime::ExecutionMode::Container => "container",
        },
        "release_manifest": crate::exec::runtime::current().release_manifest,
        "yosys_image_id": image_id,
        "hasher": r.hasher,
        "hdl_id": spec::canonical_hash(&r.envelope["hdl"]),
        "members": Value::Object(member_map),
        // per-gen runtime is not cheaply separable from one -j batch; the batch total + size
        // are recorded instead (an honest denominator beats a fabricated per-gen number).
        "miss_batch_wall_ms": batch_wall_ms,
        "miss_batch_size": batch_size,
        "timestamp": unix_now(),
        "hostname": hostname(),
        "sstore_version": ver,
    });
    store::publish_impl_from_dir(root, &r.address, &impl_id, &obit, &members, &record)?;
    Ok((impl_id, record))
}

pub(super) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn hostname() -> Value {
    json!(crate::exec::runner::hostname())
}

/// Image id of the build image (recorded, never keyed — closes "which yosys built this?" as a
/// purgeable query). Null when docker is unavailable.
pub(super) fn docker_image_id() -> Option<String> {
    let runtime = crate::exec::runtime::current();
    if let Some(id) = &runtime.in_image_id {
        return Some(id.clone());
    }
    match runtime.bulk().backend {
        crate::exec::runtime::ExecutionMode::Native => None,
        crate::exec::runtime::ExecutionMode::Container => {
            crate::exec::runner::docker_image_id(runtime.image())
        }
    }
}

/// Last "Max frequency for clock" literal token in a nextpnr log file (scrape in parse.rs).
pub(super) fn nextpnr_log_fmax(log: &Path) -> Value {
    match std::fs::read_to_string(log) {
        Ok(text) => crate::parse::nextpnr_log_fmax_token(&text),
        Err(_) => Value::Null,
    }
}

// ── sstore publish ────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_publish(a: &PublishArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    if a.spec.partition.is_none() {
        return Err("publish requires --partition".into());
    }
    let plan = load_plan(&a.spec)?;
    let e = plan.parts.first().ok_or("partition not found in plan")?;
    let root = c.store_root(a.spec.store.as_deref());
    let memo = root.join("hdl-memo");
    let results = compute_all(&a.spec, &c, &plan, Some(&memo))?;
    let r = &results[0];
    let impl_id = match &a.obit_dir {
        // default: the standard build slot, with the full impl record (the exact step
        // resolve runs after a miss build).
        None => {
            publish_built(
                &root,
                &a.build_dir_template,
                e,
                r,
                &a.seed,
                &docker_image_id(),
                &version(&c.repo_root),
                0,
                0,
            )?
            .0
        }
        // explicit --obit-dir: publish exactly these bytes (tests / store surgery); the
        // build-dir-derived fields (gen XDC period, nextpnr fmax) are unavailable → null.
        Some(dir) => {
            let members = store::dir_members(dir)?;
            let impl_id = store::impl_id_of(&members);
            let member_map: Map<String, Value> = members
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            let record = json!({
                "impl_id": impl_id, "spec_address": r.address,
                "partition_id": e.input.partition_id, "wrapper_top": e.wrapper_top,
                "seeds": [a.seed], "requested_period": Value::Null,
                "heap_beta": crate::pipeline::tools::gen_heap_beta(),
                "ff_spread": crate::pipeline::tools::gen_ff_spread(),
                "oracle_fmax": Value::Null, "hasher": r.hasher,
                "members": Value::Object(member_map),
                "timestamp": unix_now(), "hostname": hostname(),
                "sstore_version": version(&c.repo_root),
            });
            store::publish_impl_from_dir(&root, &r.address, &impl_id, dir, &members, &record)?;
            impl_id
        }
    };
    println!(
        "[sstore] {}: published impl={}… under spec {}…",
        e.input.partition_id,
        &impl_id[..16],
        &r.address[..16]
    );
    Ok(0)
}
