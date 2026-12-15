//! Glue synthesis as a standalone, frontend-anchored exact-key Action.
//!
//! The glue design's only synthesized input is `{BIND}/glue_source.json`, a byte copy of
//! the frontend's `build/module_gen_frontend.glue.json` — the Action depends on the
//! FRONTEND elaboration, not on gen P&R. `sstore glue` runs the Action standalone so
//! module_gen.mk can background it beside gen resolution: cold critical path =
//! max(gen P&R, glue), not their sum. `sstore bind` resolves the same Action through the
//! same `ensure_glue` and normally HITs.
//!
//! KEY MATERIAL: synth cmd string + each source's name+bytes + the yosys image id. Both
//! the standalone stage and the bind stage glue_source.json the same way, so both hash the
//! same bytes at the same path.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

use crate::exec::runner;
use crate::pipeline::tools::{self, BIND};

/// The glue-synth Action key: the full synth command string, then `\0name\0content` per
/// whitespace-split source file, then the yosys image id (a retagged/upgraded image must
/// miss). Raw byte-concat Sha256, NOT canonical_hash — preserved exactly; any edit here is
/// a deliberate glue + bind-package key rotation.
pub fn glue_action_key(
    synth_cmd: &str,
    synth_src: &str,
    image_id: Option<&str>,
) -> Result<String, String> {
    let mut h = Sha256::new();
    h.update(synth_cmd.as_bytes());
    for f in synth_src.split_whitespace() {
        let content = std::fs::read(f).map_err(|e| format!("glue source {f} unreadable: {e}"))?;
        h.update(b"\0");
        h.update(f.as_bytes());
        h.update(b"\0");
        h.update(&content);
    }
    h.update(b"\0yosys_image_id\0");
    h.update(image_id.unwrap_or("").as_bytes());
    Ok(format!("{:x}", h.finalize()))
}

/// Resolve the glue-synth Action for a precomputed key: HIT ⇒ materialize glue_mapped.json
/// into the live bind slot; MISS (or `no_cache`) ⇒ run the synth through the caller's
/// executor, then publish (atomic tmp+rename; an existing entry means a racer won with
/// identical bytes — pure function of the key, losing the race is fine). ONE implementation
/// for the standalone stage and the bind pass. Returns whether the cache served it.
pub fn ensure_glue(
    store_root: &Path,
    no_cache: bool,
    key: &str,
    synth_cmd: &str,
    run: &dyn Fn(&str) -> Result<(), String>,
) -> Result<bool, String> {
    let action_dir = store_root.join("actions").join("glue-synth").join(key);
    let mapped = format!("{BIND}/glue_mapped.json");
    if !no_cache && action_dir.join("glue_mapped.json").is_file() {
        std::fs::copy(action_dir.join("glue_mapped.json"), &mapped)
            .map_err(|e| format!("glue cache materialize: {e}"))?;
        return Ok(true);
    }
    run(synth_cmd)?;
    let tmp = store_root
        .join("actions")
        .join("glue-synth")
        .join(format!(".{key}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    std::fs::copy(&mapped, tmp.join("glue_mapped.json")).map_err(|e| e.to_string())?;
    if std::fs::rename(&tmp, &action_dir).is_err() && !action_dir.is_dir() {
        return Err("glue action publish failed".into());
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(false)
}

/// Materialize the bind's glue-design input: stage the frontend elaboration as
/// `{BIND}/glue_source.json` — the bind must never reconstruct elaborator output from
/// Verilog text — plus the human-facing `bind_top.v` authority marker, and drop any stale
/// `gen_blackboxes.v` in the live slot.
pub fn emit_bind_top() -> Result<(), String> {
    std::fs::create_dir_all(BIND).map_err(|e| e.to_string())?;
    let frontend_glue = Path::new("build/module_gen_frontend.glue.json");
    if !frontend_glue.is_file() {
        return Err(
            "build/module_gen_frontend.glue.json missing; run `sstore frontend` before bind".into(),
        );
    }
    std::fs::copy(frontend_glue, format!("{BIND}/glue_source.json"))
        .map_err(|e| format!("cannot stage {BIND}/glue_source.json: {e}"))?;
    std::fs::write(
        format!("{BIND}/bind_top.v"),
        "// User RTL was elaborated by slang.\n\
         // The authoritative glue-design input is glue_source.json.\n",
    )
    .map_err(|e| e.to_string())?;
    match std::fs::remove_file(format!("{BIND}/gen_blackboxes.v")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{BIND}/gen_blackboxes.v: {e}")),
    }
    println!(
        "{}",
        json!({"glue_source": frontend_glue, "frontend": "slang"})
    );
    Ok(())
}

/// The image-id half of the glue key: docker image id, empty string when unavailable. One
/// definition so the standalone stage and the bind can never diverge on key material.
pub fn glue_image_id(img: &str) -> Option<String> {
    runner::docker_image_id(img).or(Some(String::new()))
}

/// The standalone stage — `sstore glue`. Stages `{BIND}/glue_source.json`, computes the
/// key, and on MISS synthesizes in a throwaway
/// container (native honors the runtime config) and publishes. `print_key` short-circuits
/// after the key (no container, no synth, no publish).
pub fn run_glue(root: &Path, cwd: &Path, plan_path: &str, print_key: bool) -> Result<i32, String> {
    let t_run = std::time::Instant::now();
    let plan: Value = serde_json::from_slice(
        &std::fs::read(plan_path).map_err(|e| format!("cannot read plan {plan_path}: {e}"))?,
    )
    .map_err(|e| format!("bad plan: {e}"))?;
    let top = plan
        .get("top")
        .and_then(|v| v.as_str())
        .ok_or("plan.top missing")?;
    let knobs = super::Knobs::from_env()?;

    let frontend_glue = Path::new("build/module_gen_frontend.glue.json");
    if !frontend_glue.is_file() {
        return Err(
            "build/module_gen_frontend.glue.json missing — run `sstore frontend` first \
             (the glue Action is frontend-anchored)"
                .into(),
        );
    }
    std::fs::create_dir_all(BIND).map_err(|e| e.to_string())?;
    std::fs::copy(frontend_glue, format!("{BIND}/glue_source.json"))
        .map_err(|e| format!("cannot stage {BIND}/glue_source.json: {e}"))?;

    let glue_extra: Vec<String> = Vec::new();
    let synth_src = tools::glue_synth_src(&glue_extra);
    let synth_cmd = tools::glue_synth_cmd(top, &synth_src);
    let env = crate::pipeline::bind::BindEnv::new(root, cwd, plan_path, None)?;
    let image_id = glue_image_id(&env.img);
    let key = glue_action_key(&synth_cmd, &synth_src, image_id.as_deref())?;

    if print_key {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "glue_action_key": key,
                "synth_cmd": synth_cmd,
                "synth_src": synth_src,
            }))
            .unwrap()
        );
        return Ok(0);
    }
    if knobs.no_glue_cache {
        println!(
            "[sstore glue] SPLIT_BIND_NO_GLUE_CACHE=1 -> hoisted prebuild skipped \
             (the bind synthesizes in-pass)"
        );
        return Ok(0);
    }

    let cfg = crate::exec::config::Config::load(root, cwd)?;
    let store_root = crate::exec::config::resolve_store_root(None, &cfg, cwd);
    // Container starts lazily INSIDE the miss path: a HIT never pays docker startup.
    let cached = ensure_glue(&store_root, false, &key, &synth_cmd, &|cmd| {
        let container =
            runner::WarmContainer::start(&env.root, &env.prjxray, &env.workdir, &env.img)?;
        container.sh("glue synth (hoisted)", cmd)
    })?;
    let _ = std::fs::write(
        "build/sstore_glue_outcome.json",
        serde_json::to_vec_pretty(
            &json!({"hoisted_hit": cached, "key": key, "wall_s": t_run.elapsed().as_secs_f64()}),
        )
        .unwrap(),
    );
    println!(
        "[sstore glue] {} {}… -> {BIND}/glue_mapped.json",
        if cached {
            "HIT"
        } else {
            "MISS -> synthesized + published"
        },
        &key[..16]
    );
    Ok(0)
}
