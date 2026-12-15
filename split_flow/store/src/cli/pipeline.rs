//! The thin shims over crate::pipeline: `bind`, `glue`, `frontend`, `partitions`.

use serde_json::Value;

use super::*;
use crate::pipeline::frontend;

// ── sstore bind ─────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_bind(a: &BindCmdArgs) -> Result<i32, CmdErr> {
    let plan_path = resolve_plan_path(&a.plan);
    let c = setup()?;
    Ok(crate::pipeline::bind::run_bind(
        &c.repo_root,
        &c.cwd,
        &plan_path,
        a.part.as_deref(),
        a.print_plan,
    )?)
}

// ── sstore glue ─────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_glue(a: &GlueArgs) -> Result<i32, CmdErr> {
    let plan_path = resolve_plan_path(&a.plan);
    let c = setup()?;
    Ok(crate::pipeline::glue::run_glue(
        &c.repo_root,
        &c.cwd,
        &plan_path,
        a.print_key,
    )?)
}

// ── sstore frontend ─────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_frontend(a: &FrontendArgs) -> Result<i32, CmdErr> {
    let plan_path = resolve_plan_path(&a.plan);
    let c = setup()?;
    let env = frontend::FrontendEnv::new(&c.repo_root, &c.cwd, &plan_path, &a.build_dir_template);
    Ok(frontend::run_frontend(&env, a.print_key)?)
}

// ── sstore partitions ───────────────────────────────────────────────────────────────────────

pub(super) fn cmd_partitions(a: &PartitionsArgs) -> Result<i32, CmdErr> {
    let plan_path = resolve_plan_path(&a.plan);
    let plan: Value = std::fs::read(&plan_path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot read plan {plan_path}: {e}"))?;
    let ids: Vec<&str> = plan
        .get("partitions")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.get("partition_id").and_then(|v| v.as_str()))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err(format!("plan {plan_path} has no partitions").into());
    }
    println!("{}", ids.join(" "));
    Ok(0)
}
