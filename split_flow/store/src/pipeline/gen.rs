//! The gen build recipe as engine Actions: wrapper emit → split-xdc → yosys synth
//! (container) → boundary_map extract → nextpnr P&R (host, three hooks) → boundary-contract
//! sync → pack.
//!
//! No per-file incrementality: one miss = one clean-room run of ALL steps producing ONE
//! atomic package, so artifacts from different P&R runs can never interleave.

use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::exec::runner;
use crate::pipeline::tools;
use crate::spec;

/// Everything the recipe consumes, resolved once per run.
pub struct PipelineEnv {
    pub repo_root: PathBuf,
    pub cwd: PathBuf,
    /// verbatim caller args (path FORM matters: it reaches the hook env)
    pub plan_path: String,
    pub floorplan: String,
    pub part: String,
    pub nextpnr_bin: String,
    pub build_dir_template: String,
    /// plan-level fields
    pub xdc: String,
    pub merged_build_dir: String,
    /// knobs (env-sourced)
    pub seed: Option<String>,
    pub synth_flags: String, // may be empty; spliced into the yosys -p string
    pub reserve_corridor: Option<String>,
    /// docker image and mounts
    pub image: String,
    pub docker_root: String,
    pub docker_workdir: String,
    /// the store root — the gen build reads `hdl-canon/` (its synth input) and the
    /// `actions/techmap/` cache from here.
    pub store_root: PathBuf,
}

impl PipelineEnv {
    /// Assemble from CLI args + env.
    pub fn new(
        repo_root: &Path,
        cwd: &Path,
        plan_path: &str,
        plan: &Value,
        floorplan: &str,
        part: &str,
        nextpnr_bin: Option<&Path>,
        build_dir_template: &str,
        seed: &Option<String>,
        store_root: PathBuf,
    ) -> Result<PipelineEnv, String> {
        // The gen P&R runs the HOST binary; no binary = no pipeline.
        let nextpnr_bin =
            nextpnr_bin.ok_or("the gen pipeline requires --nextpnr-bin (host fork binary)")?;
        if !nextpnr_bin.exists() {
            return Err(format!(
                "nextpnr binary {} does not exist",
                nextpnr_bin.display()
            ));
        }
        let env_nonempty = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
        Ok(PipelineEnv {
            repo_root: repo_root.to_path_buf(),
            cwd: cwd.to_path_buf(),
            plan_path: plan_path.to_string(),
            floorplan: floorplan.to_string(),
            part: part.to_string(),
            nextpnr_bin: nextpnr_bin.to_string_lossy().into_owned(),
            build_dir_template: build_dir_template.to_string(),
            xdc: plan
                .get("xdc")
                .and_then(|v| v.as_str())
                .unwrap_or("basys3.xdc") // emit-make-vars' own default
                .to_string(),
            merged_build_dir: plan
                .get("build")
                .and_then(|b| b.get("merged_build_dir"))
                .and_then(|v| v.as_str())
                .unwrap_or("build/opensstore-merged")
                .to_string(),
            seed: seed.clone().or_else(|| env_nonempty("GEN_SEED")),
            synth_flags: std::env::var("SPLIT_GEN_SYNTH_FLAGS").unwrap_or_default(),
            reserve_corridor: env_nonempty("SPLIT_GEN_RESERVE_CORRIDOR"),
            image: crate::exec::runtime::current().image().to_string(),
            docker_root: crate::exec::runtime::current()
                .workspace
                .to_string_lossy()
                .into_owned(),
            docker_workdir: crate::exec::runtime::current()
                .container_workdir
                .clone()
                .unwrap_or_else(|| {
                    // the example-Makefile convention: /repo/<cwd relative to repo root>
                    match cwd.strip_prefix(repo_root) {
                        Ok(rel) => format!("/repo/{}", rel.to_string_lossy()),
                        Err(_) => "/repo".to_string(),
                    }
                }),
            store_root,
        })
    }

    /// The relative path from the example dir to split_flow. Kept RELATIVE deliberately: it
    /// resolves identically on the host and under the /repo mount.
    fn split_rel(&self) -> String {
        let ups = self
            .cwd
            .strip_prefix(&self.repo_root)
            .map(|r| r.components().count())
            .unwrap_or(2);
        let mut p: Vec<&str> = std::iter::repeat("..").take(ups.max(1)).collect();
        let split = format!("{}/split_flow", crate::layout::rel(&self.repo_root));
        p.push(&split);
        p.join("/")
    }

    fn build_dir(&self, pid: &str) -> String {
        self.build_dir_template.replace("{partition_id}", pid)
    }

    fn abs(&self, rel: &str) -> String {
        format!("{}/{}", self.cwd.display(), rel)
    }

    fn chipdb(&self) -> String {
        let root = crate::exec::runtime::current().chipdb.to_string_lossy();
        format!("{root}/{}", part_chipdb_name(&self.part))
    }
}

/// The chipdb file for `part` under this runtime's engine: legacy, its device (the part
/// without the speed grade) + `.bin`; himbaechel, its die (`xc7a50t.bin`, one per die).
pub fn part_chipdb_name(part: &str) -> String {
    tools::Engine::current().chipdb_name(part)
}

/// The himbaechel gen build's -o pr-window: the bounding box of the partition's region and
/// its grid-frame boundary zones (a zone may hug the region's edge from outside), grown by
/// the routing-confinement margin. None when the floorplan names no region for it.
pub fn gen_window(
    floorplan: &str,
    plan_path: &str,
    pid: &str,
) -> Result<Option<crate::floorplan::Rect>, String> {
    let fp = crate::floorplan::load(Path::new(floorplan))?;
    let plan: Value = serde_json::from_slice(
        &std::fs::read(plan_path).map_err(|e| format!("cannot read plan {plan_path}: {e}"))?,
    )
    .map_err(|e| format!("bad plan {plan_path}: {e}"))?;
    let norm = crate::floorplan::normalize_floorplan(
        &fp,
        &crate::floorplan::expected_ports_from_plan(&plan),
    )?;
    let slot = crate::floorplan::cache_slot_spec(&norm, pid)?;
    let rect = |v: &Value| -> Option<crate::floorplan::Rect> {
        Some(crate::floorplan::Rect {
            x0: v.get("x0")?.as_i64()?,
            x1: v.get("x1")?.as_i64()?,
            y0: v.get("y0")?.as_i64()?,
            y1: v.get("y1")?.as_i64()?,
        })
    };
    let Some(mut w) = rect(&slot["region"]["grid"]) else {
        return Ok(None);
    };
    let mut grow = |r: crate::floorplan::Rect| {
        w.x0 = w.x0.min(r.x0);
        w.y0 = w.y0.min(r.y0);
        w.x1 = w.x1.max(r.x1);
        w.y1 = w.y1.max(r.y1);
    };
    let boundary = &slot["boundary"];
    let zones = boundary
        .get("interfaces")
        .and_then(Value::as_object)
        .map(|m| m.values().cloned().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(boundary.get("default").cloned());
    for z in zones {
        if z.get("frame").and_then(Value::as_str) != Some("grid") {
            continue;
        }
        let rects: Vec<Value> = match z.get("rects").and_then(Value::as_array) {
            Some(rs) => rs.clone(),
            None => z.get("rect").cloned().into_iter().collect(),
        };
        for r in rects.iter().filter_map(rect) {
            grow(r);
        }
    }
    let margin: i64 = tools::gen_route_confine_margin()
        .parse()
        .map_err(|e| format!("route_confine_margin: {e}"))?;
    // Floorplan rects name CLB columns; a CLB's interconnect tile is its neighbour column
    // (x+1 for a CLB*_L, x-1 for a CLB*_R), so the window takes one more column each side or
    // the edge columns' slice pins are unreachable.
    w.x0 = (w.x0 - margin - 1).max(0);
    w.y0 = (w.y0 - margin).max(0);
    w.x1 += margin + 1;
    w.y1 += margin;
    Ok(Some(w))
}

/// Boundary-contract sync: the pinned per-partition contract under the merged dir is copied
/// only when the as-built manifest differs, so the drift guard never retriggers downstream
/// rebuilds spuriously. Returns "unchanged"|"updated".
pub fn boundary_contract_sync(manifest: &Path, contract: &Path) -> Result<&'static str, String> {
    if let Some(dir) = contract.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let new = std::fs::read(manifest)
        .map_err(|e| format!("boundary manifest {} unreadable: {e}", manifest.display()))?;
    if let Ok(old) = std::fs::read(contract) {
        if old == new {
            return Ok("unchanged");
        }
    }
    std::fs::write(contract, &new).map_err(|e| e.to_string())?;
    Ok("updated")
}

/// The PORT FENCE: the standalone canonical elaboration's top-module interface must EQUAL
/// the resolved design instance's port contract (name → direction/width, exact set). A
/// mismatch means the design instantiates
/// the partition with parameterization the standalone elaboration didn't see — fail loudly
/// instead of building an aliased gen. (Same-interface internal divergence is not caught
/// here; HIL remains the outer gate.)
fn port_fence(pid: &str, canon_src: &Path, resolved_plan: &str) -> Result<(), String> {
    let canon: Value = serde_json::from_slice(
        &std::fs::read(canon_src).map_err(|e| format!("{pid}: hdl-canon unreadable: {e}"))?,
    )
    .map_err(|e| format!("{pid}: hdl-canon not valid json: {e}"))?;
    let resolved: Value = serde_json::from_slice(
        &std::fs::read(resolved_plan).map_err(|e| format!("{pid}: resolved plan: {e}"))?,
    )
    .map_err(|e| format!("{pid}: resolved plan not valid json: {e}"))?;
    let rec = resolved["partitions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["partition_id"].as_str() == Some(pid))
        .ok_or_else(|| format!("{pid}: not in resolved plan"))?;
    let source_module = rec["source_module"]
        .as_str()
        .or_else(|| rec["module"].as_str())
        .ok_or_else(|| format!("{pid}: resolved record has no module name"))?;
    let module = canon["modules"].get(source_module).ok_or_else(|| {
        format!(
            "{pid}: canonical elaboration has no module {source_module} (has: {})",
            canon["modules"]
                .as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        )
    })?;
    let canon_ports: std::collections::BTreeMap<String, (String, usize)> = module["ports"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(n, p)| {
            (
                n.clone(),
                (
                    p["direction"].as_str().unwrap_or("").to_string(),
                    p["bits"].as_array().map(|b| b.len()).unwrap_or(0),
                ),
            )
        })
        .collect();
    let mut errs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for p in rec["ports"].as_array().into_iter().flatten() {
        let name = p["name"].as_str().unwrap_or_default();
        seen.insert(name.to_string());
        let want = (
            p["direction"].as_str().unwrap_or("").to_string(),
            p["width"].as_u64().unwrap_or(0) as usize,
        );
        match canon_ports.get(name) {
            Some(got) if *got == want => {}
            Some(got) => errs.push(format!(
                "{name}: contract {}/{} vs standalone {}/{}",
                want.0, want.1, got.0, got.1
            )),
            None => errs.push(format!("{name}: in contract, absent standalone")),
        }
    }
    for name in canon_ports.keys() {
        if !seen.contains(name) {
            errs.push(format!("{name}: standalone port not in contract"));
        }
    }
    if !errs.is_empty() {
        return Err(format!(
            "{pid}: PORT FENCE: standalone elaboration of {source_module} disagrees with \
             the resolved design contract — undeclared parameterization? [{}]",
            errs.join("; ")
        ));
    }
    Ok(())
}

fn step(
    pid: &str,
    what: &str,
    program: &str,
    args: &[String],
    envs: &[(String, String)],
) -> Result<(), String> {
    runner::Cmd::new(program)
        .args(args.iter().cloned())
        .envs(envs)
        .run_step(&format!("{pid}: {what}"))
}

fn docker_sh(env: &PipelineEnv, pid: &str, what: &str, script: String) -> Result<(), String> {
    let mounts = [format!("{}:/repo", env.docker_root)];
    runner::docker_sh_mounts(
        &env.image,
        &mounts,
        &env.docker_root,
        &env.docker_workdir,
        &format!("{pid}: {what}"),
        script,
    )
}

/// Build ONE gen, clean-room, all steps. Caller (resolve/build) publishes the resulting
/// obit afterwards. `spec` is the partition's computed spec — the obit manifest is stamped
/// with its address/arch.
pub fn build_gen(
    env: &PipelineEnv,
    pid: &str,
    wrapper_top: &str,
    _sources: &[String],
    spec: &crate::spec::SpecResult,
) -> Result<(), String> {
    let bd = env.build_dir(pid); // relative, e.g. build/opensstore-genA
    let abs_bd = env.abs(&bd);
    let split = env.split_rel();
    let resolved_plan = env.abs("build/module_gen_frontend.resolved.json");
    if !Path::new(&resolved_plan).is_file() {
        return Err(format!(
            "{pid}: {resolved_plan} missing — run `make frontend-plan` first (the frontend \
             runs from make)"
        ));
    }

    // Clean room: one run owns every artifact in the gen dir, so no cross-run mixing is
    // representable.
    let _ = std::fs::remove_dir_all(&abs_bd);
    std::fs::create_dir_all(&abs_bd).map_err(|e| e.to_string())?;

    // 1. wrapper emit
    println!("[sstore build] {pid}: wrapper emit");
    step(
        pid,
        "wrapper emit",
        "python3",
        &tools::emit_wrapper_argv(
            format!("{split}/module_gen_frontend.py"),
            resolved_plan.clone(),
            pid,
            format!("{abs_bd}/{wrapper_top}.v"),
        ),
        &[],
    )?;

    // 2. split-xdc
    println!("[sstore build] {pid}: split-xdc");
    let report = crate::parse::generate_gen_xdc(
        &env.xdc,
        Path::new(&format!("{abs_bd}/{wrapper_top}.xdc")),
        crate::parse::GEN_XDC_PORTS,
    )
    .map_err(|e| format!("{pid}: split-xdc: {e}"))?;
    println!("{report}");

    // 3. yosys synth — STANDALONE: the input is the PERSISTED CANONICAL ELABORATION
    // (<store>/hdl-canon/<netlist_sha>.json — the exact bytes spec_address's hdl block
    // hashes), never the frontend design slice. The keyed identity IS the build input; the
    // PORT FENCE below still cross-checks the standalone module's interface against the
    // resolved design instance's contract (undeclared parameterization fails loudly).
    let netlist_sha = spec.envelope["hdl"]["netlist_sha256"]
        .as_str()
        .ok_or_else(|| format!("{pid}: spec envelope missing hdl.netlist_sha256"))?;
    let canon_src = env
        .store_root
        .join("hdl-canon")
        .join(format!("{netlist_sha}.json"));
    if !canon_src.is_file() {
        return Err(format!(
            "{pid}: canonical elaboration missing at {} — hdl-canon is a derivable cache; \
             delete the hdl-memo entry (or the whole hdl-memo/) and rerun so spec \
             computation re-elaborates and persists it",
            canon_src.display()
        ));
    }
    let got = spec::sha256_file(&canon_src).map_err(|e| format!("{pid}: hdl-canon: {e}"))?;
    if got != netlist_sha {
        return Err(format!(
            "{pid}: hdl-canon corrupt: sha256 {got} != {netlist_sha} (delete {} and rerun)",
            canon_src.display()
        ));
    }
    let canon_rel = format!("{bd}/canonical_elab.json");
    std::fs::copy(&canon_src, env.abs(&canon_rel))
        .map_err(|e| format!("{pid}: cannot stage canonical elaboration: {e}"))?;
    port_fence(pid, &canon_src, &resolved_plan)?;

    // The techmap Action (.sstore/actions/techmap/): exact-key memo of the synth —
    // key = {canonical netlist sha, wrapper bytes, synth cmd, image id}. Slot-independent
    // by construction (no floorplan input), so a floorplan change re-P&Rs WITHOUT
    // re-synthesizing. Like the frontend Action it is exempt from SPLIT_NO_GEN_CACHE: the
    // output is a pure function of the key, a stale hit is unrepresentable.
    let synth_script = tools::gen_synth_script(&env.synth_flags, wrapper_top, &bd, &canon_rel);
    let wrapper_sha = spec::sha256_file(Path::new(&format!("{abs_bd}/{wrapper_top}.v")))
        .map_err(|e| format!("{pid}: wrapper unhashable: {e}"))?;
    let image_id = crate::pipeline::glue::glue_image_id(&env.image);
    let techmap_key = spec::canonical_hash(&serde_json::json!({
        "schema": 1,
        "canonical_netlist_sha256": netlist_sha,
        "wrapper_sha256": wrapper_sha,
        "synth_cmd": synth_script,
        "image_id": image_id.as_deref().unwrap_or(""),
    }));
    let techmap_ns = env.store_root.join("actions").join("techmap");
    let techmap_dir = techmap_ns.join(&techmap_key);
    let out_member = format!("{wrapper_top}.json");
    if techmap_dir.join("manifest.json").is_file() {
        let members = crate::store::read_verified_manifest(&techmap_dir, "techmap package")?;
        if !members.contains_key(&out_member) {
            return Err(format!(
                "{pid}: techmap package {} missing member {out_member}",
                &techmap_key[..16]
            ));
        }
        std::fs::copy(
            techmap_dir.join(&out_member),
            format!("{abs_bd}/{out_member}"),
        )
        .map_err(|e| format!("{pid}: techmap materialize: {e}"))?;
        println!(
            "[sstore build] {pid}: techmap HIT {}… (synth skipped)",
            &techmap_key[..16]
        );
        let _ = std::fs::write(
            format!("{abs_bd}/techmap_outcome.json"),
            serde_json::to_vec_pretty(&serde_json::json!({"hit": true, "key": techmap_key}))
                .unwrap(),
        );
    } else {
        println!(
            "[sstore build] {pid}: yosys synth (container; techmap MISS {}…)",
            &techmap_key[..16]
        );
        docker_sh(env, pid, "yosys synth", synth_script.clone())?;
        let sources = vec![(
            out_member.clone(),
            crate::store::MemberSource::File {
                src: PathBuf::from(format!("{abs_bd}/{out_member}")),
                sha: None,
            },
        )];
        let mut extra = serde_json::Map::new();
        extra.insert(
            "techmap_action_key".into(),
            Value::String(techmap_key.clone()),
        );
        crate::store::publish_package(
            &env.store_root,
            &techmap_ns,
            &techmap_key,
            &sources,
            extra,
            &[],
            "techmap package",
        )?;
        let _ = std::fs::write(
            format!("{abs_bd}/techmap_outcome.json"),
            serde_json::to_vec_pretty(&serde_json::json!({"hit": false, "key": techmap_key}))
                .unwrap(),
        );
    }

    // 4. boundary_map extract
    println!("[sstore build] {pid}: boundary_map extract");
    let report = crate::boundary::extract(
        Path::new(&format!("{abs_bd}/{wrapper_top}.json")),
        wrapper_top,
        Path::new(&format!("{abs_bd}/logical_boundary.json")),
        Some(pid),
    )
    .map_err(|e| format!("{pid}: boundary_map extract: {e}"))?;
    println!("{report}");

    // 5. nextpnr P&R on the HOST (composition and its rationale: tools::NpnrGenInputs).
    println!("[sstore build] {pid}: nextpnr P&R (host)");
    let engine = tools::Engine::current();
    let inputs = tools::NpnrGenInputs {
        seed: env.seed.as_deref(),
        chipdb: env.chipdb(),
        abs_bd: &abs_bd,
        bd: &bd,
        wt: wrapper_top,
        split_rel: &split,
        reserve_corridor: env.reserve_corridor.is_some(),
        floorplan: &env.floorplan,
        plan_path: &env.plan_path,
    };
    let (args, mut hook_env) = match engine {
        tools::Engine::Legacy => tools::npnr_gen_composition(&inputs),
        tools::Engine::Himbaechel => {
            if env.reserve_corridor.is_some() {
                return Err(format!(
                    "{pid}: SPLIT_GEN_RESERVE_CORRIDOR is a legacy-engine experiment (its hooks \
                     bind wires through the fork's API); unset it for himbaechel"
                ));
            }
            let window = gen_window(&env.floorplan, &env.plan_path, pid)?;
            tools::npnr_gen_composition_hb(&inputs, &env.part, window)
        }
    };
    if let Some(home) = &crate::exec::runtime::current().nextpnr().python_home {
        hook_env.push(("PYTHONHOME".into(), home.clone()));
    }
    hook_env.push(("SHORTSHIFT_ARCH_CHIPDB".into(), env.chipdb()));
    hook_env.push((
        "SHORTSHIFT_ARCH_CHIPDB_SHA256".into(),
        spec::sha256_file(Path::new(&env.chipdb())).map_err(|e| e.to_string())?,
    ));
    step(pid, "nextpnr P&R", &env.nextpnr_bin, &args, &hook_env)?;

    // 6. boundary contract
    let contract = env.abs(&format!(
        "{}/boundary_manifest.{pid}.json",
        env.merged_build_dir
    ));
    let st = boundary_contract_sync(
        Path::new(&format!("{abs_bd}/boundary_manifest.json")),
        Path::new(&contract),
    )?;
    println!("[boundary-contract] {st} {contract}");

    // 7. pack the obit: plain file ops + a manifest carrying the spec_address + arch.
    println!("[sstore build] {pid}: pack obit");
    pack_obit(pid, wrapper_top, &abs_bd, spec)?;
    Ok(())
}

/// Assemble `<bd>/<pid>.obit/` atomically (tmp sibling + rename): routed/state/boundary/
/// preflight artifacts + `obit_manifest.json` (schema v2: member sha256s + the spec identity).
fn pack_obit(
    pid: &str,
    wrapper_top: &str,
    abs_bd: &str,
    spec: &crate::spec::SpecResult,
) -> Result<(), String> {
    let member_files: Vec<(String, String)> = [
        (
            format!("{wrapper_top}_routed.json"),
            format!("{abs_bd}/{wrapper_top}_routed.json"),
        ),
        ("gen_state.json".into(), format!("{abs_bd}/gen_state.json")),
        (
            "boundary_manifest.json".into(),
            format!("{abs_bd}/boundary_manifest.json"),
        ),
        ("preflight.json".into(), format!("{abs_bd}/preflight.json")),
    ]
    .into();
    // himbaechel binds re-pack the gen from its own synth netlist (splice_gen.py), so the
    // netlist travels in the obit; the legacy bind imports the packed routed JSON alone
    let mut member_files = member_files;
    if tools::Engine::current() == tools::Engine::Himbaechel {
        member_files.push((
            format!("{wrapper_top}.json"),
            format!("{abs_bd}/{wrapper_top}.json"),
        ));
    }
    for (name, path) in &member_files {
        if !Path::new(path).is_file() {
            return Err(format!(
                "{pid}: missing obit member {name}: {path} (gen build incomplete?)"
            ));
        }
    }

    let out = format!("{abs_bd}/{pid}.obit");
    let tmp = format!("{out}.tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;

    let mut members = serde_json::Map::new();
    for (name, path) in &member_files {
        std::fs::copy(path, format!("{tmp}/{name}")).map_err(|e| format!("{name}: {e}"))?;
        members.insert(
            name.clone(),
            Value::String(spec::sha256_file(Path::new(path)).map_err(|e| e.to_string())?),
        );
    }

    let manifest = serde_json::json!({
        "version": 2,                       // v2: carries the spec identity
        "partition_id": pid,
        "wrapper_top": wrapper_top,
        "members": members,
        // the spec identity: the full spec address, the HDL-block hash (`sstore query`'s same-HDL key),
        // which hasher keyed it, and the arch stamp the address was computed against.
        "spec_address": spec.address,
        "hdl_id": crate::spec::canonical_hash(&spec.envelope["hdl"]),
        "hasher": spec.hasher,
        "arch": spec.envelope["arch"],
    });
    std::fs::write(
        format!("{tmp}/obit_manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    let _ = std::fs::remove_dir_all(&out);
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    println!(
        "[sstore build] {pid}: {} members, spec_address={}… -> {out}",
        members.len() + 1,
        &spec.address[..16]
    );
    Ok(())
}

#[cfg(test)]
#[path = "../tests/pipeline_gen_tests.rs"]
mod tests;
