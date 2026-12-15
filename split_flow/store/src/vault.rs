//! vault.rs — opensstore's side of the shortshift adapter protocol (`sstore vault describe`
//! and `sstore vault point`). The launcher hashes and stores what this returns; everything
//! that knows opensstore's option point, knob table, bind_stats and output layout lives
//! here. Build ids derive from what this returns, so a change here moves them.

use opensstore_contract::shortshift_contract::adapter::{self, OracleSpec, PointRecord};
use opensstore_contract::{
    custom_knob_check, custom_knob_names, knob, BindStats, BindStyle, FloorplanRecord, KnobKind,
    OpensstoreMode, OpensstoreOptions, RestConfinement, CUSTOM_KNOB_PREFIX, STYLE_PRESETS,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where the toolchain identity comes from.
pub enum Identity {
    /// An image install: nextpnr runs natively beside sstore inside the image; the image's
    /// identity.json carries the content shas.
    Image {
        image_id: String,
        nextpnr_sha256: String,
        chipdb_sha256: String,
        /// identity.json's "engine" (absent: the legacy fork)
        engine: Option<String>,
    },
    /// A source checkout: the host fork nextpnr and chipdb, hashed by content.
    Host {
        image_id: String,
        nextpnr: PathBuf,
        chipdb: PathBuf,
    },
}

impl Identity {
    fn image_id(&self) -> &str {
        match self {
            Identity::Image { image_id, .. } | Identity::Host { image_id, .. } => image_id,
        }
    }

    /// The nextpnr engine an image names (himbaechel), None for the legacy fork.
    pub fn engine(&self) -> Option<&str> {
        match self {
            Identity::Image { engine, .. } => engine.as_deref(),
            Identity::Host { .. } => None,
        }
    }

    /// The chipdb's content sha (the chipdb is a package, not part of the image).
    fn chipdb_sha256(&self) -> Result<String, String> {
        match self {
            Identity::Image { chipdb_sha256, .. } => Ok(chipdb_sha256.clone()),
            Identity::Host { chipdb, .. } => sha_file(chipdb),
        }
    }

    /// The identity a host-side flow attests ("host" = not the warm-container fallback).
    fn host_config(&self) -> Result<Map<String, Value>, String> {
        let nextpnr_sha256 = match self {
            Identity::Image { nextpnr_sha256, .. } => nextpnr_sha256.clone(),
            Identity::Host { nextpnr, .. } => sha_file(nextpnr)?,
        };
        Ok(runtime_config(
            "host",
            &nextpnr_sha256,
            self.image_id(),
            &self.chipdb_sha256()?,
        ))
    }
}

fn runtime_config(mode: &str, nextpnr: &str, image_id: &str, chipdb: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("nextpnr_mode".into(), mode.into());
    m.insert("nextpnr_sha256".into(), nextpnr.into());
    m.insert("image_id".into(), image_id.into());
    m.insert("chipdb_sha256".into(), chipdb.into());
    m
}

fn sha_file(p: &Path) -> Result<String, String> {
    svelab::sha256_file(p).map_err(|e| format!("cannot hash {}: {e}", p.display()))
}

fn read_json(p: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON in {}: {e}", p.display()))
}

/// Environment lookup: the point's own assignments first, then the process environment
/// (the child build inherits both, so a prediction sees what the build will see).
pub struct Env<'a> {
    pub set: &'a BTreeMap<String, String>,
    pub process: &'a dyn Fn(&str) -> Option<String>,
}

impl Env<'_> {
    fn get(&self, k: &str) -> Option<String> {
        self.set
            .get(k)
            .cloned()
            .or_else(|| (self.process)(k))
            .filter(|v| !v.is_empty())
    }
}

/// The BIND option point from the flow-knob environment. `floorplan_key` is the engine's
/// content key; a path never reaches it.
pub fn bind_point(env: &Env, floorplan_key: Option<&str>) -> Result<OpensstoreOptions, String> {
    let routing_reuse = env
        .get(knob("reuse_routing").expect("in table").env)
        .map(|v| v != "0")
        .unwrap_or(true);
    let fuzzy_hops = env
        .get(knob("fuzzy_hops").expect("in table").env)
        .filter(|v| v != "0");
    let mut flat = BTreeMap::new();
    flat.insert("mode".to_string(), "bind-only".to_string());
    if let Some(fp) = floorplan_key {
        flat.insert("floorplan".to_string(), fp.to_string());
    }
    match (routing_reuse, fuzzy_hops) {
        (false, None) => {
            flat.insert("bind_style".into(), "placement-only".into());
        }
        (false, Some(_)) => {
            return Err(
                "SPLIT_BIND_FUZZY_HOPS set while SPLIT_BIND_REUSE_ROUTING=0 — fuzzy rides \
                 routing reuse; refusing to record an incoherent point"
                    .into(),
            );
        }
        (true, None) => {
            flat.insert("bind_style".into(), "routing-reuse".into());
        }
        (true, Some(hops)) => {
            let bk = knob("fuzzy_breakaway").expect("in table");
            let default = match bk.kind {
                KnobKind::Value {
                    default: Some(d), ..
                } => d,
                _ => unreachable!("fuzzy_breakaway is a defaulted value knob"),
            };
            flat.insert("bind_style".into(), "fuzzy-routing".into());
            flat.insert("num_hops".into(), hops);
            flat.insert(
                "breakaway".into(),
                env.get(bk.env).unwrap_or_else(|| default.into()),
            );
        }
    }
    // Custom-knob deviations: a set env is point material verbatim, even at its default
    // value, so the child build and the collect wrapper derive the same build id.
    for name in custom_knob_names() {
        if let Some(v) = env.get(knob(name).expect("in table").env) {
            flat.insert(format!("{CUSTOM_KNOB_PREFIX}{name}"), v);
        }
    }
    OpensstoreOptions::from_flat(&flat)
}

/// Every knob the point requests must be echoed at the same value by the engine's knobs
/// export (bind_stats "knobs"): catches a knob that never reached the engine and a
/// derivation that overrode it.
pub fn verify_engine_knob_echo(mode: &OpensstoreMode, engine_knobs: &Value) -> Result<(), String> {
    let Some(requested) = mode.custom_knobs() else {
        return Ok(());
    };
    for (name, want) in requested {
        let echo = match engine_knobs.get(name) {
            Some(Value::Bool(b)) => Some(if *b { "1" } else { "0" }.to_string()),
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            Some(Value::Null) | None => None,
            Some(other) => Some(other.to_string()),
        };
        if echo.as_deref() != Some(want.as_str()) {
            return Err(format!(
                "knob {name}={want:?} did not take effect in the engine (bind_stats knobs \
                 echo: {}) — refusing to record a lie",
                echo.as_deref().unwrap_or("absent")
            ));
        }
    }
    Ok(())
}

/// The environment a named collect point needs: its style preset's knobs, any custom-knob
/// deviations (bind points only), and mono-fp's resolved confine_rest.
pub fn point_env(
    label: &str,
    knobs: &BTreeMap<String, String>,
    process: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    if let Some(preset) = STYLE_PRESETS.iter().find(|p| p.style == label) {
        for (name, value) in preset.sets {
            env.insert(
                knob(name).expect("preset knob in table").env.to_string(),
                value.to_string(),
            );
        }
        for (name, value) in knobs {
            let def = custom_knob_check(name, value)?;
            env.insert(def.env.to_string(), value.clone());
        }
        return Ok(env);
    }
    if !knobs.is_empty() {
        return Err(
            "--knob deviates one bind point: name it with --only placement-only | \
             routing-reuse | fuzzy-routing (monolithic/mono-fp take no bind knobs)"
                .into(),
        );
    }
    match label {
        "monolithic" => Ok(env),
        "mono-fp" => {
            let cr = confine_rest(&Env { set: &env, process })?;
            env.insert(confine_rest_env().into(), cr.as_str().into());
            Ok(env)
        }
        other => Err(format!(
            "{other:?} is not a collect point; valid: {:?}",
            opensstore_contract::collect_points()
                .iter()
                .map(|p| p.label.clone())
                .collect::<Vec<_>>()
        )),
    }
}

fn confine_rest_env() -> &'static str {
    knob("confine_rest").expect("confine_rest in table").env
}

/// mono-fp's confine_rest: its table env, defaulting through the shared contract.
fn confine_rest(env: &Env) -> Result<RestConfinement, String> {
    Ok(env
        .get(confine_rest_env())
        .map(|v| RestConfinement::parse(&v))
        .transpose()?
        .unwrap_or_default())
}

/// One `sstore vault point` request.
pub struct PointRequest<'a> {
    pub flow: &'a str,
    /// The project directory; output paths are read relative to it.
    pub project: &'a Path,
    pub top: &'a str,
    /// The floorplan the build uses (resolved by the caller; plan default included).
    pub floorplan: Option<&'a Path>,
    pub fp_scope: Option<&'a str>,
    /// A named collect point: its environment is part of the answer.
    pub point: Option<&'a str>,
    pub knobs: &'a BTreeMap<String, String>,
    /// Read the build's own outputs instead of predicting.
    pub attest: bool,
    pub identity: Identity,
}

fn floorplan_key(fp: Option<&Path>, what: &str) -> Result<String, String> {
    let fp = fp.ok_or_else(|| format!("{what} needs --floorplan (the plan default, resolved)"))?;
    Ok(crate::spec::floorplan_content_record(fp)?.content_key)
}

fn mtime_ms(p: &Path) -> Option<u64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// Which stores served this bind, from the engine's breadcrumb files (best-effort: an
/// absent breadcrumb is null, never guessed). entry = BIND_FUSE only when every stage hit.
fn bind_trace(project: &Path) -> Value {
    let read = |rel: &str| -> Option<Value> {
        serde_json::from_slice(&std::fs::read(project.join(rel)).ok()?).ok()
    };
    let fe = read("build/sstore_frontend_outcome.json");
    let gl = read("build/sstore_glue_outcome.json");
    let sel = read("build/sstore_selections.json");
    let (mut g_hit, mut g_miss) = (0u32, 0u32);
    if let Some(parts) = sel.as_ref().and_then(|v| v["partitions"].as_object()) {
        for rec in parts.values() {
            match rec["outcome"].as_str() {
                Some("hit") => g_hit += 1,
                Some(_) => g_miss += 1,
                None => {}
            }
        }
    }
    let (mut t_hit, mut t_miss) = (0u32, 0u32);
    if let Ok(rd) = std::fs::read_dir(project.join("build")) {
        for e in rd.flatten() {
            if let Some(v) = std::fs::read(e.path().join("techmap_outcome.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                if v["hit"].as_bool() == Some(true) {
                    t_hit += 1
                } else {
                    t_miss += 1
                }
            }
        }
    }
    let fe_hit = fe.as_ref().and_then(|v| v["hit"].as_bool());
    let gl_hit = gl.as_ref().and_then(|v| v["hoisted_hit"].as_bool());
    let entry = if fe_hit == Some(true) && gl_hit == Some(true) && g_miss == 0 && g_hit > 0 {
        "BIND_FUSE"
    } else {
        "FRONT"
    };
    json!({
        "entry": entry,
        "frontend_hit": fe_hit,
        "glue_hoisted_hit": gl_hit,
        "techmap": {"hit": t_hit, "miss": t_miss},
        "gen_store": {"hit": g_hit, "miss": g_miss},
        "frontend_wall_s": fe.as_ref().and_then(|v| v["wall_s"].as_f64()),
        "glue_wall_s": gl.as_ref().and_then(|v| v["wall_s"].as_f64()),
        "gens_build_wall_s": sel.as_ref().and_then(|v| v["wall_ms"].as_u64()).map(|ms| ms as f64 / 1000.0),
        "bind_total_s": read("build/opensstore-bind/bind_stats.json").and_then(|v| v["total_s"].as_f64()),
    })
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// `sstore vault point`.
pub fn point(
    req: &PointRequest,
    process: &dyn Fn(&str) -> Option<String>,
) -> Result<PointRecord, String> {
    let set = match req.point {
        Some(label) => {
            let def = opensstore_contract::collect_points()
                .into_iter()
                .find(|p| p.label == label)
                .ok_or_else(|| format!("{label:?} is not a collect point"))?;
            if def.flow != req.flow {
                return Err(format!(
                    "point {label} builds with --flow {}, not {}",
                    def.flow, req.flow
                ));
            }
            point_env(label, req.knobs, process)?
        }
        None if !req.knobs.is_empty() => return Err("--knob needs --point".into()),
        None => BTreeMap::new(),
    };
    let env = Env { set: &set, process };
    let project = req.project;
    let mut rec = PointRecord {
        schema: adapter::SCHEMA,
        toolchain: "opensstore".into(),
        runtime_config: Map::new(),
        options: Value::Null,
        env: set.clone(),
        extra: Map::new(),
        oracle: None,
        artifact_key: None,
        artifact_mtime_ms: None,
        evidence: vec![],
    };
    match (req.flow, req.attest) {
        ("bind", false) => {
            let key = floorplan_key(req.floorplan, "a bind point")?;
            let opts = bind_point(&env, Some(&key))?;
            check_label(req.point, &opts)?;
            rec.runtime_config = req.identity.host_config()?;
            rec.options = opts.canonical();
            rec.extra = obj(json!({
                "floorplan_path": req.floorplan.map(|p| p.to_string_lossy().to_string()),
            }));
            rec.extra.insert("trace".into(), bind_trace(project));
            bind_artifact(project, &mut rec);
        }
        ("bind", true) => {
            let stats_path = project.join("build/opensstore-bind/bind_stats.json");
            let stats = read_json(&stats_path)?;
            // the systematic knob export (a superset of BindStats), for the echo check
            let engine_knobs = stats.get("knobs").cloned().unwrap_or(Value::Null);
            let bs: BindStats = serde_json::from_value(stats).map_err(|e| {
                format!("bind_stats.json does not match the shared BindStats schema: {e}")
            })?;
            let opts = bind_point(&env, Some(&bs.floorplan.content_key))?;
            check_label(req.point, &opts)?;
            // the engine's own account must match the env-derived point: the resolved
            // bind mode agrees, and a fuzzy point carries a fuzzy_rebind
            let is_fuzzy = matches!(
                &opts.mode,
                OpensstoreMode::BindOnly {
                    bind_style: BindStyle::FuzzyRouting { .. },
                    ..
                }
            );
            if opts.mode.bind_mode() != Some(bs.bind_mode)
                || (is_fuzzy && bs.fuzzy_rebind.is_none())
            {
                return Err(format!(
                    "bind_stats bind_mode={:?} (fuzzy_rebind present: {}) contradicts the \
                     env-derived point {:?} — refusing to record a lie",
                    bs.bind_mode.as_str(),
                    bs.fuzzy_rebind.is_some(),
                    opts.canonical()["bind_style"]
                ));
            }
            verify_engine_knob_echo(&opts.mode, &engine_knobs)?;
            rec.runtime_config = runtime_config(
                &bs.toolchain.nextpnr.mode,
                bs.toolchain.nextpnr.sha256.as_deref().unwrap_or_default(),
                &bs.toolchain.opensstore_image_id,
                &bs.toolchain.chipdb_sha256,
            );
            rec.options = opts.canonical();
            rec.extra = obj(json!({
                "bind_action_key": bs.bind_action_key,
                "bind_mode": bs.bind_mode.as_str(),
                "steps": bs.steps,
                "engine_total_s": bs.total_s,
                // recorded but never citable: the oracle is the fmax
                "nextpnr_fmax_mhz_provenance_only": bs.fmax_mhz,
                // display metadata only; the option key is the content key
                "floorplan_path": bs.floorplan.path,
                "floorplan_name": bs.floorplan.name,
                "trace": bind_trace(project),
            }));
            rec.oracle = Some(OracleSpec {
                dir: format!(".sstore/actions/bind/{}", bs.bind_action_key),
                fasm: "bind.fasm".into(),
                top: req.top.into(),
                prefix: "bind".into(),
            });
            bind_artifact(project, &mut rec);
        }
        ("gens", false) => {
            let key = floorplan_key(req.floorplan, "a gens point")?;
            let flat = BTreeMap::from([
                ("mode".to_string(), "gens-only".to_string()),
                ("floorplan".to_string(), key),
            ]);
            rec.runtime_config = req.identity.host_config()?;
            rec.options = OpensstoreOptions::from_flat(&flat)?.canonical();
        }
        ("gens", true) => {
            // gens has no bind_stats; the resolve step's selections carry the same
            // engine-computed floorplan record.
            let fp_rec = read_json(&project.join("build/sstore_selections.json"))
                .ok()
                .and_then(|v| {
                    serde_json::from_value::<Option<FloorplanRecord>>(v.get("floorplan")?.clone())
                        .ok()
                        .flatten()
                });
            if req.floorplan.is_some() && fp_rec.is_none() {
                return Err(
                    "--floorplan was given but selections carry no floorplan record — the \
                     sstore that ran predates floorplan content keys; rebuild it"
                        .into(),
                );
            }
            let mut flat = BTreeMap::from([("mode".to_string(), "gens-only".to_string())]);
            if let Some(r) = &fp_rec {
                flat.insert("floorplan".to_string(), r.content_key.clone());
            }
            rec.runtime_config = req.identity.host_config()?;
            rec.options = OpensstoreOptions::from_flat(&flat)?.canonical();
            rec.extra = obj(json!({"floorplan_path": fp_rec.map(|r| r.path)}));
        }
        ("mono", attest) => {
            let flat = BTreeMap::from([("mode".to_string(), "monolithic".to_string())]);
            rec.options = OpensstoreOptions::from_flat(&flat)?.canonical();
            // container mode: the image id pins every tool; the chipdb is a mounted package
            rec.runtime_config = runtime_config(
                "container",
                "in-image",
                req.identity.image_id(),
                &req.identity.chipdb_sha256()?,
            );
            if attest {
                let fasm = format!("{}.fasm", req.top);
                rec.extra = obj(json!({
                    "fasm_sha256": sha_file(&project.join("build/opensstore").join(&fasm))?,
                }));
                rec.oracle = Some(OracleSpec {
                    dir: "build/opensstore".into(),
                    fasm,
                    top: req.top.into(),
                    prefix: "mono".into(),
                });
                rec.evidence = vec![format!("build/opensstore/{}_routed.json", req.top)];
            }
        }
        ("mono-fp", attest) => {
            let scope = req
                .fp_scope
                .ok_or("mono-fp needs --fp-scope (union | per-gen)")?;
            if !matches!(scope, "union" | "per-gen") {
                return Err(format!("unknown --fp-scope {scope:?} (union | per-gen)"));
            }
            let flat = BTreeMap::from([
                ("mode".to_string(), "mono-fp".to_string()),
                ("scope".to_string(), scope.to_string()),
                (
                    "confine_rest".to_string(),
                    confine_rest(&env)?.as_str().to_string(),
                ),
                (
                    "floorplan".to_string(),
                    floorplan_key(req.floorplan, "a mono-fp point")?,
                ),
            ]);
            rec.runtime_config = req.identity.host_config()?;
            rec.options = OpensstoreOptions::from_flat(&flat)?.canonical();
            if attest {
                let dir = project.join("build/opensstore-mono-fp");
                let fasm = format!("{}.fasm", req.top);
                rec.extra = obj(json!({
                    "fasm_sha256": sha_file(&dir.join(&fasm))?,
                    // the hook's denominator report: counts per constrained group, glue
                    // size, preflight
                    "monofp_preplace": read_json(&dir.join("monofp_preplace.json"))?,
                }));
                rec.oracle = Some(OracleSpec {
                    dir: "build/opensstore-mono-fp".into(),
                    fasm,
                    top: req.top.into(),
                    prefix: "monofp".into(),
                });
            }
        }
        (other, _) => {
            return Err(format!(
                "no vault point for flow {other:?} (bind | gens | mono | mono-fp)"
            ))
        }
    }
    // A non-default nextpnr engine is named in the runtime config, so rows say which engine
    // built them (an image id alone is opaque); the legacy engine adds nothing, so its build
    // ids do not move.
    if let Some(engine) = req.identity.engine().filter(|e| *e != "legacy") {
        rec.runtime_config.insert("engine".into(), engine.into());
    }
    Ok(rec)
}

/// A named bind point must land on its own style: an ambient env that turns
/// routing-reuse into fuzzy is a mislabeled row, not a measurement.
fn check_label(label: Option<&str>, opts: &OpensstoreOptions) -> Result<(), String> {
    let Some(label) = label else { return Ok(()) };
    let got = opts.canonical()["bind_style"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if got != label {
        return Err(format!(
            "point {label} resolves to bind_style {got:?} — the environment overrides the \
             point's style knobs; unset them and rerun"
        ));
    }
    Ok(())
}

/// The bind package key from bind_stats, with when it was written, so the launcher pins
/// only a key from the run it records.
fn bind_artifact(project: &Path, rec: &mut PointRecord) {
    let p = project.join("build/opensstore-bind/bind_stats.json");
    if let Ok(v) = read_json(&p) {
        rec.artifact_key = v["bind_action_key"].as_str().map(String::from);
        rec.artifact_mtime_ms = mtime_ms(&p);
    }
}

#[cfg(test)]
#[path = "tests/vault_tests.rs"]
mod tests;
