//! The slang frontend as an exact-key Action.
//!
//! Container read_slang hierarchy elaboration → `validate` (→ resolved plan) →
//! `emit-wrapper` per partition — into ONE keyed Action under
//! `.sstore/actions/frontend/<key>/`.
//!
//! Key: plan bytes + design-source CLOSURE bytes + TOP + yosys image id. The
//! closure (`spec::source_closure`) folds in `` `include `` headers and `$readmem` data so a
//! header/firmware edit misses; `plan_sha256` covers the plan's own bytes (partition set,
//! wrapper names, the floorplan_json POINTER). NOT keyed: the floorplan CONTENTS (its
//! embedded regions are informational; the gen SLOT digest catches floorplan changes).
//! The Python frontend transform/wrapper generator is keyed by content; changing it cannot
//! replay a stale wrapper/glue-design package.
//!
//! On HIT the package materializes the resolved plan, slang-elaborated RTLIL, glue-design RTLIL,
//! per-partition implementation closures, diagnostics, and one generated wrapper per partition.
//! The glue design and isolated GENs therefore consume the same elaboration rather than reparsing
//! user RTL or reconstructing it from source text.
//!
//! SPLIT_NO_GEN_CACHE bypasses the GEN store ONLY; the frontend Action always consults its
//! own exact-key cache. Its output is a pure function of the key — a stale hit is impossible
//! by construction.

use opensstore_contract::ToolId;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use crate::exec::runner;
use crate::spec;

/// Everything the frontend graph consumes, resolved once.
pub struct FrontendEnv {
    pub repo_root: PathBuf,
    pub cwd: PathBuf,
    pub plan_path: String,
    pub build_dir_template: String,
    /// docker image and mounts
    pub image: String,
    pub docker_root: String,
    pub docker_workdir: String,
    pub xilinx_cells: String,
}

impl FrontendEnv {
    pub fn new(
        repo_root: &Path,
        cwd: &Path,
        plan_path: &str,
        build_dir_template: &str,
    ) -> FrontendEnv {
        let runtime = crate::exec::runtime::current();
        let xilinx_cells = std::env::var("YOSYS_XILINX_CELLS").unwrap_or_else(|_| {
            if runtime.yosys().is_native() {
                Path::new(&runtime.yosys().binary_for(ToolId::Yosys))
                    .parent()
                    .and_then(Path::parent)
                    .unwrap_or_else(|| Path::new("/usr/local"))
                    .join("share/yosys/xilinx/cells_sim.v")
                    .to_string_lossy()
                    .into_owned()
            } else {
                "/usr/local/share/yosys/xilinx/cells_sim.v".into()
            }
        });
        FrontendEnv {
            repo_root: repo_root.to_path_buf(),
            cwd: cwd.to_path_buf(),
            plan_path: plan_path.to_string(),
            build_dir_template: build_dir_template.to_string(),
            image: crate::exec::runtime::current().image().to_string(),
            docker_root: crate::exec::runtime::current()
                .workspace
                .to_string_lossy()
                .into_owned(),
            docker_workdir: crate::exec::runtime::current()
                .container_workdir
                .clone()
                .unwrap_or_else(|| match cwd.strip_prefix(repo_root) {
                    Ok(rel) => format!("/repo/{}", rel.to_string_lossy()),
                    Err(_) => "/repo".to_string(),
                }),
            xilinx_cells,
        }
    }

    /// Absolute path to a repo-relative split_flow script (validate/emit-wrapper run on the
    /// HOST python3, so an absolute path is correct — unlike the container-side scripts the gen
    /// pipeline keeps relative for the /repo mount).
    fn frontend_tool(&self) -> String {
        crate::layout::split_dir(&self.repo_root)
            .join("module_gen_frontend.py")
            .to_string_lossy()
            .into_owned()
    }

    fn build_dir(&self, pid: &str) -> String {
        self.build_dir_template.replace("{partition_id}", pid)
    }
}

/// The plan fields the frontend needs, parsed once.
struct PlanView {
    top: String,
    design_sources: Vec<String>,
    /// (partition_id, wrapper_top) in plan order.
    parts: Vec<(String, String)>,
    /// One standalone elaboration per distinct gen config, and the partitions it covers.
    standalone: Vec<Standalone>,
}

/// A gen elaborated on its own, with hierarchy kept, for the parameter fence in `validate`.
#[derive(Debug, PartialEq)]
pub(crate) struct Standalone {
    pub module: String,
    pub sources: Vec<String>,
    pub params: std::collections::BTreeMap<String, String>,
    pub pids: Vec<String>,
}

fn parse_plan(plan: &Value) -> Result<PlanView, String> {
    let top = plan
        .get("top")
        .and_then(|v| v.as_str())
        .ok_or("plan.top missing")?
        .to_string();
    let design_sources: Vec<String> = plan
        .get("design_sources")
        .and_then(|v| v.as_array())
        .ok_or("plan.design_sources missing")?
        .iter()
        .filter_map(|s| s.as_str().map(String::from))
        .collect();
    if design_sources.is_empty() {
        return Err("plan.design_sources is empty".into());
    }
    let mut parts = Vec::new();
    let mut standalone: Vec<Standalone> = Vec::new();
    for p in plan
        .get("partitions")
        .and_then(|v| v.as_array())
        .ok_or("plan.partitions missing")?
    {
        let pid = p
            .get("partition_id")
            .and_then(|v| v.as_str())
            .ok_or("partition missing partition_id")?
            .to_string();
        // validate bakes `<pid>_wrapper` as the default into the resolved plan, so mirror it
        // here for the materialize destination path.
        let wt = p
            .get("wrapper_top")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("{pid}_wrapper"));
        let module = p
            .get("module")
            .and_then(|v| v.as_str())
            .unwrap_or(&pid)
            .to_string();
        let sources: Vec<String> = match p.get("source") {
            Some(Value::String(s)) => s.split_whitespace().map(String::from).collect(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => Vec::new(),
        };
        let params = svelab::params_from_json(p.get("params"))
            .map_err(|e| format!("partition {pid}: {e}"))?;
        if !sources.is_empty() {
            match standalone.iter_mut().find(|s: &&mut Standalone| {
                s.module == module && s.sources == sources && s.params == params
            }) {
                Some(s) => s.pids.push(pid.clone()),
                None => standalone.push(Standalone {
                    module,
                    sources,
                    params,
                    pids: vec![pid.clone()],
                }),
            }
        }
        parts.push((pid, wt));
    }
    if parts.is_empty() {
        return Err("plan.partitions is empty".into());
    }
    Ok(PlanView {
        top,
        design_sources,
        parts,
        standalone,
    })
}

/// The exact key: plan bytes + design-source closure shas + TOP + frontend toolchain id. All
/// strings/maps — no floats — so serde's sorted-compact form IS the canonical digest input.
pub fn frontend_key(
    plan_sha256: &str,
    top: &str,
    closure_shas: &Map<String, Value>,
    image_id: &str,
    frontend_tool_sha256: &str,
) -> String {
    spec::canonical_hash(&json!({
        "schema": 4,
        "plan_sha256": plan_sha256,
        "top": top,
        "design_closure": closure_shas,
        "frontend_toolchain_id": image_id,
        "frontend_tool_sha256": frontend_tool_sha256,
        "frontend": "read_slang --keep-hierarchy",
        "svelab_commit": spec::SVELAB_COMMIT,
        "slang_submodule": spec::SLANG_SUBMODULE,
    }))
}

/// Hash every file in the design-source closure (the same scanner the gen spec uses). A missing
/// source is a hard error — a key that silently omits a file could alias two different designs.
fn closure_shas(design_sources: &[String]) -> Result<Map<String, Value>, String> {
    let closure = spec::source_closure(design_sources, &[]);
    let mut shas = Map::new();
    for f in &closure.closure {
        let h = spec::sha256_file(Path::new(f))
            .map_err(|e| format!("frontend closure file {f} unhashable: {e}"))?;
        shas.insert(f.clone(), Value::String(h));
    }
    Ok(shas)
}

/// Identity of the actual elaboration toolchain. Container mode keys the immutable image id;
/// native mode keys the installed yosys (read_slang built in since v0.67; pinned v0.69), primitive
/// declarations, and release manifest.
fn frontend_toolchain_id(env: &FrontendEnv) -> String {
    if let Some(id) = crate::exec::runtime::in_image_id() {
        return id.to_string();
    }
    if crate::exec::runtime::current().bulk().is_container() {
        return runner::docker_image_id(&env.image).unwrap_or_default();
    }
    let sha = |p: &Path| spec::sha256_file(p).unwrap_or_default();
    spec::canonical_hash(&json!({
        "mode": "native",
        "yosys": sha(Path::new(&crate::exec::runtime::current().yosys().binary_for(ToolId::Yosys))),
        "xilinx_cells": sha(Path::new(&env.xilinx_cells)),
        "release_manifest": crate::exec::runtime::current().release_manifest.as_ref()
            .map(|p| sha(p)).unwrap_or_default(),
    }))
}

/// One package member: the stored (flat) name, the source path on disk, and the build/-relative
/// destination.
struct Member {
    name: String,
    src: String,
    dest_rel: String,
}

/// Compute the key + the composed member layout WITHOUT touching docker or the build — the
/// `--print-key` surface (and the key-sensitivity contract test). Toolchain identity is included
/// so the printed key equals what a real run would compute on this host.
pub struct FrontendComposed {
    pub key: String,
    pub top: String,
    pub closure_files: Vec<String>,
}

pub fn compose(env: &FrontendEnv, plan: &Value) -> Result<FrontendComposed, String> {
    let pv = parse_plan(plan)?;
    let plan_sha = spec::sha256_file(Path::new(&env.plan_path)).map_err(|e| {
        format!(
            "plan {} unreadable (frontend key input): {e}",
            env.plan_path
        )
    })?;
    let shas = closure_shas(&pv.design_sources)?;
    let frontend_tool_sha = spec::sha256_file(Path::new(&env.frontend_tool()))
        .map_err(|e| format!("frontend tool unhashable: {e}"))?;
    let key = frontend_key(
        &plan_sha,
        &pv.top,
        &shas,
        &frontend_toolchain_id(env),
        &frontend_tool_sha,
    );
    let mut closure_files: Vec<String> = shas.keys().cloned().collect();
    closure_files.sort();
    Ok(FrontendComposed {
        key,
        top: pv.top,
        closure_files,
    })
}

/// Run the frontend Action. HIT ⇒ materialize the package into build/; MISS ⇒ run the
/// command sequence (container yosys elaborate → validate → emit-wrapper per partition),
/// then publish. Returns 0 on success.
pub fn run_frontend(env: &FrontendEnv, print_key: bool) -> Result<i32, String> {
    let t_run = std::time::Instant::now();
    let plan: Value = serde_json::from_slice(
        &std::fs::read(&env.plan_path)
            .map_err(|e| format!("cannot read plan {}: {e}", env.plan_path))?,
    )
    .map_err(|e| format!("bad plan {}: {e}", env.plan_path))?;
    let pv = parse_plan(&plan)?;
    let composed = compose(env, &plan)?;
    let key = &composed.key;

    if print_key {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "frontend_action_key": key,
                "top": composed.top,
                "closure_files": composed.closure_files,
            }))
            .unwrap()
        );
        return Ok(0);
    }

    // sstore.toml store-root override: [store].root, shared-library mode.
    let cfg = crate::exec::config::Config::load(&env.repo_root, &env.cwd)?;
    let store_root = crate::exec::config::resolve_store_root(None, &cfg, &env.cwd);
    let action_dir = store_root.join("actions").join("frontend").join(key);

    // The materialize destinations (build/-relative), needed for both the HIT copy-out and the
    // MISS publish. resolved plan + elaboration JSON under build/; one wrapper per
    // partition in its gen build dir.
    let resolved_rel = "module_gen_frontend.resolved.json".to_string();
    let yosys_rel = "module_gen_frontend.yosys.json".to_string();
    let glue_rel = "module_gen_frontend.glue.json".to_string();
    let slang_log_rel = "module_gen_frontend.slang.log".to_string();
    let mut wrapper_dests: Vec<(String, String, String)> = Vec::new(); // (pid, wt, dest_rel)
    for (pid, wt) in &pv.parts {
        let bd = env.build_dir(pid); // e.g. build/opensstore-genA
        let dest_rel = format!("{}/{wt}.v", bd.strip_prefix("build/").unwrap_or(&bd));
        wrapper_dests.push((pid.clone(), wt.clone(), dest_rel));
    }

    // ── HIT: materialize (always cache — frontend is exempt from SPLIT_NO_GEN_CACHE) ──────────
    if action_dir.join("manifest.json").is_file() {
        let names = materialize_frontend(&action_dir, Path::new("build"))?;
        let _ = std::fs::write(
            "build/sstore_frontend_outcome.json",
            serde_json::to_vec_pretty(&json!({"hit": true, "key": key,
                "wall_s": t_run.elapsed().as_secs_f64()}))
            .unwrap(),
        );
        println!(
            "[sstore frontend] HIT {}… -> materialized {} member(s) into build/",
            &key[..16],
            names.len()
        );
        return Ok(0);
    }

    // ── MISS: run the command sequence ─────────────────────────────────────
    println!(
        "[sstore frontend] MISS {}… -> slang elaborate + resolve + emit artifacts",
        &key[..16]
    );
    std::fs::create_dir_all("build").map_err(|e| format!("cannot create build/: {e}"))?;
    let build_resolved = format!("build/{resolved_rel}");
    let build_yosys = format!("build/{yosys_rel}");

    // 1. Parse and elaborate user RTL once through slang, preserving generated hierarchy.
    println!("[sstore frontend] slang elaboration (container)");
    docker_sh(
        env,
        "slang elaboration",
        crate::pipeline::tools::frontend_elab_script(
            &pv.design_sources.join(" "),
            &pv.top,
            &build_yosys,
            &env.xilinx_cells,
        ),
    )?;

    // 1b. Each distinct gen config on its own, hierarchy kept: validate compares it with
    //     the instance in the design, which catches parameter overrides the plan omits.
    std::fs::create_dir_all("build/fence")
        .map_err(|e| format!("cannot create build/fence: {e}"))?;
    let mut fence_pairs: Vec<(String, String)> = Vec::new();
    for (i, s) in pv.standalone.iter().enumerate() {
        let out = format!("build/fence/{i}.json");
        println!(
            "[sstore frontend] standalone elaboration {} ({})",
            s.module,
            s.pids.join(",")
        );
        docker_sh(
            env,
            "standalone gen elaboration",
            crate::pipeline::tools::frontend_standalone_script(
                &s.sources.join(" "),
                &s.module,
                &svelab::param_flags(&s.params).join(" "),
                &out,
                &format!("build/fence/{i}.log"),
                &env.xilinx_cells,
            ),
        )?;
        for pid in &s.pids {
            fence_pairs.push((pid.clone(), out.clone()));
        }
    }

    // 2. validate → resolved plan (on the HOST python3).
    println!("[sstore frontend] validate -> resolved plan");
    let mut validate_argv = crate::pipeline::tools::frontend_validate_argv(
        env.frontend_tool(),
        env.plan_path.clone(),
        build_yosys.clone(),
        build_resolved.clone(),
    );
    for (pid, path) in &fence_pairs {
        validate_argv.push("--standalone".into());
        validate_argv.push(format!("{pid}={path}"));
    }
    step("validate", "python3", &validate_argv)?;

    // 3. emit-wrapper per partition (the same argv the gen pipeline's wrapper step uses; identical
    //    bytes by construction — the gen build re-emits the same wrapper into the same path).
    let mut members: Vec<Member> = vec![
        Member {
            name: resolved_rel.clone(),
            src: build_resolved.clone(),
            dest_rel: resolved_rel.clone(),
        },
        Member {
            name: yosys_rel.clone(),
            src: build_yosys.clone(),
            dest_rel: yosys_rel.clone(),
        },
        Member {
            name: glue_rel.clone(),
            src: format!("build/{glue_rel}"),
            dest_rel: glue_rel.clone(),
        },
        Member {
            name: slang_log_rel.clone(),
            src: format!("build/{slang_log_rel}"),
            dest_rel: slang_log_rel.clone(),
        },
    ];
    for (pid, _wt, dest_rel) in &wrapper_dests {
        let out = format!("build/{dest_rel}");
        println!("[sstore frontend] emit wrapper {pid} -> {out}");
        step(
            &format!("emit-wrapper {pid}"),
            "python3",
            &crate::pipeline::tools::emit_wrapper_argv(
                env.frontend_tool(),
                build_resolved.clone(),
                pid,
                out.clone(),
            ),
        )?;
        members.push(Member {
            // flat store name encodes the partition so members stay a flat dir
            name: format!("wrapper.{pid}.v"),
            src: out,
            dest_rel: dest_rel.clone(),
        });
        let impl_rel = format!("module_gen_frontend.impl.{pid}.json");
        members.push(Member {
            name: format!("implementation.{pid}.json"),
            src: format!("build/{impl_rel}"),
            dest_rel: impl_rel,
        });
    }

    // 4. publish the package atomically.
    let dir = publish_frontend_package(&store_root, key, &members)?;
    let _ = std::fs::write(
        "build/sstore_frontend_outcome.json",
        serde_json::to_vec_pretty(&json!({"hit": false, "key": key,
            "wall_s": t_run.elapsed().as_secs_f64()}))
        .unwrap(),
    );
    println!(
        "[sstore frontend] published package {}… ({} members) -> {}",
        &key[..16],
        members.len(),
        dir.display()
    );
    Ok(0)
}

fn step(what: &str, program: &str, args: &[String]) -> Result<(), String> {
    runner::Cmd::new(program)
        .args(args.iter().cloned())
        .run_step(&format!("frontend: {what}"))
}

/// The shared throwaway-container convention (runner::docker_sh), frontend-labelled.
fn docker_sh(env: &FrontendEnv, what: &str, script: String) -> Result<(), String> {
    let mounts = [format!("{}:/repo", env.docker_root)];
    runner::docker_sh_mounts(
        &env.image,
        &mounts,
        &env.docker_root,
        &env.docker_workdir,
        what,
        script,
    )
}

/// Publish the frontend package atomically under `.sstore/actions/frontend/<key>/`: flat member
/// files + a manifest of {name: sha} and the build/-relative layout. An existing key is left
/// untouched (same inputs ⇒ same bytes; first-write-wins).
fn publish_frontend_package(
    store_root: &Path,
    key: &str,
    members: &[Member],
) -> Result<PathBuf, String> {
    let ns = store_root.join("actions").join("frontend");
    if ns.join(key).is_dir() {
        return Ok(ns.join(key)); // first-write-wins: same inputs => same bytes
    }
    let sources: Vec<(String, crate::store::MemberSource)> = members
        .iter()
        .map(|m| {
            (
                m.name.clone(),
                crate::store::MemberSource::File {
                    src: PathBuf::from(&m.src),
                    sha: None,
                },
            )
        })
        .collect();
    let layout: Map<String, Value> = members
        .iter()
        .map(|m| (m.name.clone(), Value::String(m.dest_rel.clone())))
        .collect();
    let mut extra = Map::new();
    extra.insert("frontend_action_key".into(), json!(key));
    extra.insert("layout".into(), Value::Object(layout));
    crate::store::publish_package(
        store_root,
        &ns,
        key,
        &sources,
        extra,
        &[],
        "frontend package",
    )
    .map(|(dir, _)| dir)
}

/// Materialize a published frontend package into `build_dir`: verify every member's sha against
/// the manifest FIRST (a corrupt package refuses loudly), then copy each member to its recorded
/// build/-relative destination (creating parent dirs). Returns the destination relpaths.
fn materialize_frontend(pkg_dir: &Path, build_dir: &Path) -> Result<Vec<String>, String> {
    let members = crate::store::read_verified_manifest(pkg_dir, "frontend package")?;
    // the layout map (member -> build/-relative dest) rides beside members in the manifest
    let man: Value = serde_json::from_slice(
        &std::fs::read(pkg_dir.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("bad frontend package manifest: {e}"))?;
    let layout = man["layout"]
        .as_object()
        .ok_or("frontend package manifest missing layout")?;
    let mut dests = Vec::new();
    for name in members.keys() {
        let dest_rel = layout
            .get(name)
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("frontend package layout missing {name}"))?;
        let dest = build_dir.join(dest_rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(pkg_dir.join(name), &dest)
            .map_err(|e| format!("materialize frontend {name}: {e}"))?;
        dests.push(dest_rel.to_string());
    }
    Ok(dests)
}

#[cfg(test)]
#[path = "../tests/pipeline_frontend_tests.rs"]
mod tests;
