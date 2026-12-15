//! Shared setup for every subcommand: the repo/cwd context, the plan read, and the
//! per-partition spec computation they all start from.

use opensstore_contract::ToolId;
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::*;
use crate::spec::{self, PartitionInput, SpecResult};

// ── shared setup ────────────────────────────────────────────────────────────────────────────

pub(super) struct Ctx {
    pub(super) repo_root: PathBuf,
    pub(super) cwd: PathBuf,
    /// sstore.toml (repo-root overlaid by cwd); malformed = hard error.
    pub(super) cfg: crate::exec::config::Config,
}

impl Ctx {
    /// store-root precedence: CLI flag > [store].root > <cwd>/.sstore (config.rs).
    pub(super) fn store_root(&self, cli_root: Option<&Path>) -> PathBuf {
        crate::exec::config::resolve_store_root(cli_root, &self.cfg, &self.cwd)
    }

    /// --nextpnr-bin, else the config's own answer. Ask nextpnr's backend, not the global
    /// view (which is yosys's): the gen pipeline requires a host binary, and
    /// `[tools.nextpnr] binary` already states it.
    pub(super) fn nextpnr_bin(&self, cli: Option<&Path>) -> Option<PathBuf> {
        cli.map(Path::to_path_buf).or_else(|| {
            let t = crate::exec::runtime::current().nextpnr();
            t.is_native()
                .then(|| PathBuf::from(t.binary_for(ToolId::Nextpnr)))
        })
    }
}

pub(super) fn discover(cwd: &Path) -> Result<PathBuf, String> {
    // walk up until we find the split_flow tree (the repo root the toolchain lives under).
    if let Some(root) = walk_up(cwd) {
        return Ok(root);
    }
    // a project outside any checkout: the launcher's host workspace for an image install.
    if let Some(ws) = std::env::var_os("SSTORE_WORKSPACE").map(PathBuf::from) {
        if crate::layout::is_workspace(&ws) {
            return Ok(ws);
        }
        return Err(format!(
            "SSTORE_WORKSPACE={} has no modules/opensstore/split_flow",
            ws.display()
        ));
    }
    Err(format!(
        "could not locate repo root (modules/opensstore/split_flow) above {} \
         (set SSTORE_WORKSPACE for a project outside a checkout)",
        cwd.display()
    ))
}

fn walk_up(cwd: &Path) -> Option<PathBuf> {
    let mut d = cwd;
    loop {
        if crate::layout::is_workspace(d) {
            return Some(d.to_path_buf());
        }
        d = d.parent()?;
    }
}

pub(super) fn ctx() -> Result<Ctx, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo_root = discover(&cwd)?;
    // MIXED-TREE GUARD: the scripts sstore drives are resolved from the cwd-derived repo
    // root, so a binary from checkout A running in checkout B silently mixes code trees and
    // fails with baffling diagnostics deep in Python. If this executable lives under a tree,
    // that tree must BE the discovered one. (A binary outside any tree — e.g. an installed
    // copy — skips.)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if let Ok(exe_root) = discover(exe_dir) {
                if exe_root != repo_root {
                    return Err(format!(
                        "mixed trees: this sstore binary lives under {} but cwd resolves \
                         to repo root {} — its python/scripts would come from the OTHER \
                         tree. cd into an example under the binary's tree (or point \
                         SHORTSHIFT_HOME / SSTORE_BIN at matching trees).",
                        exe_root.display(),
                        repo_root.display()
                    ));
                }
            }
        }
    }
    let cfg = crate::exec::config::Config::load(&repo_root, &cwd)?;
    Ok(Ctx {
        repo_root,
        cwd,
        cfg,
    })
}

pub(super) fn version(repo_root: &Path) -> String {
    // crate version + best-effort git sha: every impl/selection record carries which sstore
    // wrote it.
    let sha = crate::exec::runner::Cmd::new("git")
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "rev-parse",
            "--short",
            "HEAD",
        ])
        .run_captured()
        .ok()
        .filter(|r| r.ok)
        .map(|r| String::from_utf8_lossy(&r.stdout).trim().to_string());
    match sha {
        Some(s) if !s.is_empty() => format!("{}+g{}", env!("CARGO_PKG_VERSION"), s),
        _ => env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// One plan partition as resolve needs it: the spec inputs plus the artifact-side fields
/// (wrapper_top for fitness guard).
pub(super) struct PartEntry {
    pub(super) input: PartitionInput<'static>,
    pub(super) wrapper_top: Option<String>,
}

pub(super) struct PlanData {
    pub(super) raw: Value,
    pub(super) xdc: Option<String>,
    pub(super) parts: Vec<PartEntry>,
}

/// Top module = the partition's `module` (else its id); sources =
/// `source` split on whitespace. The plan/floorplan paths are leaked to 'static — this is a
/// single short-lived process.
pub(super) fn load_plan(a: &SpecArgs) -> Result<PlanData, String> {
    let plan_bytes = std::fs::read(&a.plan).map_err(|e| format!("cannot read plan: {e}"))?;
    let plan: Value = serde_json::from_slice(&plan_bytes).map_err(|e| format!("bad plan: {e}"))?;
    let parts = plan
        .get("partitions")
        .and_then(|v| v.as_array())
        .ok_or("plan has no partitions array")?;
    let floorplan: &'static Path = Box::leak(a.floorplan.clone().into_boxed_path());
    let plan_path: &'static Path = Box::leak(a.plan.clone().into_boxed_path());

    // Preflight: every plan partition must have a floorplan region BEFORE any
    // per-partition work starts. The two axes are selected independently on the CLI
    // (--param config vs --floorplan), so a disagreement is easy to produce — without this
    // it surfaces only when the fan-out REACHES the uncovered partition, after the covered
    // gens have already paid full P&R. Legacy single-region floorplans (`<legacy>`) cover
    // any partition by construction, and a --partition filter must not narrow the check.
    let fp_v = crate::floorplan::load(floorplan)?;
    let regions = crate::floorplan::raw_regions(&fp_v)?;
    if !regions.contains_key("<legacy>") {
        let missing: Vec<&str> = parts
            .iter()
            .filter_map(|p| p.get("partition_id").and_then(|v| v.as_str()))
            .filter(|pid| !regions.contains_key(*pid))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "plan/floorplan mismatch: plan {} has {} partition(s) but floorplan {} has \
                 no gen_regions entry for {missing:?} (regions: {:?}) — wrong --floorplan \
                 for this config, or wrong --param config for this floorplan?",
                plan_path.display(),
                parts.len(),
                floorplan.display(),
                regions.keys().collect::<Vec<_>>()
            ));
        }
    }

    let mut out = Vec::new();
    for p in parts {
        let pid = p
            .get("partition_id")
            .and_then(|v| v.as_str())
            .ok_or("partition missing partition_id")?
            .to_string();
        if let Some(only) = &a.partition {
            if only != &pid {
                continue;
            }
        }
        let top_module = p
            .get("module")
            .and_then(|v| v.as_str())
            .unwrap_or(&pid)
            .to_string();
        let sources = match p.get("source") {
            Some(Value::String(s)) => s.split_whitespace().map(String::from).collect(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => Vec::new(),
        };
        let extra_hash_inputs = match p.get("extra_hash_inputs") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => Vec::new(),
        };
        let expected_ports = p
            .get("expected_ports")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let pid_for_err = pid.clone();
        out.push(PartEntry {
            input: PartitionInput {
                partition_id: pid,
                top_module,
                sources,
                extra_hash_inputs,
                expected_ports,
                floorplan,
                plan: plan_path,
                part: a.part.clone(),
                params: svelab::params_from_json(p.get("params"))
                    .map_err(|e| format!("partition {}: {e}", pid_for_err))?,
            },
            wrapper_top: p
                .get("wrapper_top")
                .and_then(|v| v.as_str())
                .map(String::from),
        });
    }
    Ok(PlanData {
        xdc: plan.get("xdc").and_then(|v| v.as_str()).map(String::from),
        parts: out,
        raw: plan,
    })
}

pub(super) fn compute_all(
    a: &SpecArgs,
    c: &Ctx,
    plan: &PlanData,
    memo_dir: Option<&Path>,
) -> Result<Vec<SpecResult>, String> {
    let nextpnr = c.nextpnr_bin(a.nextpnr_bin.as_deref());
    let mut out = Vec::new();
    for e in &plan.parts {
        out.push(spec::compute_spec(
            &e.input,
            &c.repo_root,
            &c.cwd,
            nextpnr.as_deref(),
            memo_dir,
        )?);
    }
    Ok(out)
}
