//! The bind pass as engine steps.
//!
//! Bind graph: obit open/verify → materialize slang-elaborated glue-design RTLIL → resolve the
//! glue-synth EXACT-KEY Action (pipeline/glue.rs, shared with the standalone `sstore glue`
//! stage; key = synth cmd + source bytes + yosys image id) → prepare frozen partition views →
//! import them natively in nextpnr → the one nextpnr pass (host binary preferred,
//! warm-container fallback) → fasm2frames+bitgen.
//!
//! bind_stats.json field names/types are a consumed contract. `--print-plan` exposes the
//! composed argv/env WITHOUT running anything (the knob-wiring contract tests diff it).

use opensstore_contract::{BindNextpnr, BindStats, BindToolchain, FloorplanRecord, ToolId};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use crate::exec::runner;
use crate::pipeline::glue;
use crate::spec;

use crate::pipeline::tools::{self, BIND};

use super::{env_flag, env_nonempty, Knobs};

pub struct BindEnv {
    pub root: PathBuf,
    pub cwd: PathBuf,
    pub plan_path: String,
    /// the compiled part ([`resolve_part`]: the caller's `--part`, agreeing with the plan's)
    pub part: String,
    pub chipdb: String,
    pub prjxray: String,
    pub img: String,
    pub workdir: String,
    /// host fork binary, or None = in-image fallback
    pub npnr_host: Option<String>,
    pub engine: tools::Engine,
    pub split_dir: PathBuf, // <root>/split_flow (absolute)
}

/// The part a plan without one compiles for (the Basys3 die; shortshift's default part).
pub const DEFAULT_PART: &str = "xc7a50tcpg236-1";

/// The compiled part: the caller's `--part` (make's PART, from shortshift.toml [design]),
/// else the plan's `part`, else [`DEFAULT_PART`]. A plan naming a different part than the
/// caller is refused: the gens compile for the caller's part, so the bind must too.
pub fn resolve_part(cli: Option<&str>, plan: Option<&Value>) -> Result<String, String> {
    let planned = plan.and_then(|p| p.get("part")).and_then(|v| v.as_str());
    match (cli, planned) {
        (Some(c), Some(p)) if crate::part::device(c) != crate::part::device(p) => Err(format!(
            "the plan names part {p} but the build is for {c}: set [design] part in \
             shortshift.toml and the plan's \"part\" to the same part"
        )),
        (Some(c), _) => Ok(c.to_string()),
        (None, Some(p)) => Ok(p.to_string()),
        (None, None) => Ok(DEFAULT_PART.to_string()),
    }
}

impl BindEnv {
    pub fn new(
        root: &Path,
        cwd: &Path,
        plan_path: &str,
        cli_part: Option<&str>,
    ) -> Result<BindEnv, String> {
        let runtime = crate::exec::runtime::current();
        // chipdb derived from the compiled part (same file for the default part, so
        // key-neutral).
        let plan = std::fs::read(plan_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let part = resolve_part(cli_part, plan.as_ref())?;
        let chipdb_root = runtime.chipdb.to_string_lossy();
        let chipdb = format!(
            "{chipdb_root}/{}",
            crate::pipeline::gen::part_chipdb_name(&part)
        );
        let prjxray = runtime.prjxray_db.to_string_lossy().into_owned();
        let img = runtime.image().to_string();
        let workdir = format!(
            "/repo/examples/{}",
            cwd.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        // prefer the HOST fork binary; fall back (loudly) to the in-image nextpnr. Ask
        // nextpnr's OWN backend: it is host even when the bulk is containerized.
        let npnr = runtime.nextpnr();
        let npnr_bin = npnr.binary_for(ToolId::Nextpnr);
        let npnr_host = if npnr.is_native() || is_executable(Path::new(&npnr_bin)) {
            Some(npnr_bin)
        } else {
            None
        };
        Ok(BindEnv {
            root: root.to_path_buf(),
            cwd: cwd.to_path_buf(),
            plan_path: plan_path.to_string(),
            part,
            chipdb,
            prjxray,
            img,
            workdir,
            npnr_host,
            engine: tools::Engine::current(),
            split_dir: crate::layout::split_dir(root),
        })
    }

    /// Map a host path under the repo root to its /repo mount.
    fn repo_map(&self, p: &str) -> String {
        p.replace(&self.root.to_string_lossy().into_owned(), "/repo")
    }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn sha256_file(p: &str) -> Option<String> {
    spec::sha256_file(Path::new(p)).ok()
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn now() -> std::time::Instant {
    std::time::Instant::now()
}

/// The typed consumed subset (`BindStats`) + the engine-extras
/// superset, ONE write path. A key composed on both sides is a hard error — except
/// `floorplan`, where the verbatim selections forward wins (byte-stable across selections
/// vintages) and must agree with the typed record's content_key.
struct BindStatsDoc {
    core: BindStats,
    extras: Map<String, Value>,
}

impl BindStatsDoc {
    fn compose(&self) -> Result<Value, String> {
        let Value::Object(mut m) = serde_json::to_value(&self.core).map_err(|e| e.to_string())?
        else {
            return Err("BindStats serialized to a non-object".into());
        };
        for (k, v) in &self.extras {
            if k == "floorplan" {
                let fwd = v.get("content_key").and_then(Value::as_str).unwrap_or("");
                if fwd != self.core.floorplan.content_key {
                    return Err(format!(
                        "floorplan forward/typed content_key mismatch: {fwd} != {}",
                        self.core.floorplan.content_key
                    ));
                }
            } else if m.contains_key(k) {
                return Err(format!("bind_stats key composed on both sides: {k}"));
            }
            m.insert(k.clone(), v.clone());
        }
        Ok(Value::Object(m))
    }

    fn write(
        &mut self,
        steps: &Map<String, Value>,
        started: &std::time::Instant,
        status: &str,
    ) -> Result<Value, String> {
        self.core.status = Some(status.to_string());
        self.core.steps = Value::Object(steps.clone());
        self.core.total_s = Some(round2(started.elapsed().as_secs_f64()));
        let v = self.compose()?;
        std::fs::write(
            format!("{BIND}/bind_stats.json"),
            serde_json::to_vec_pretty(&v).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        Ok(v)
    }
}

/// The composed plan of action — everything decided BEFORE anything runs. `--print-plan`
/// emits exactly this; the real run executes it. One composition path = the wiring the
/// contract tests pin is the wiring the build uses.
pub struct BindPlan {
    pub top: String,
    pub part: String,
    pub xdc: String,
    pub parts: Vec<Value>,
    pub gbd: String,
    pub knobs: Knobs,
    /// the nextpnr engine the runtime drives (legacy fork / himbaechel)
    pub engine: tools::Engine,
    /// (label, argv) python steps before the solve, in order: legacy, freeze_gen per gen
    /// (pid); himbaechel, splice_gen then replay_gen
    pub freeze_argvs: Vec<(String, Vec<String>)>,
    /// legacy only: verify_combined compares the packed design with the gens' baselines
    pub verify_argv: Option<Vec<String>>,
    pub npnr_cmd: Vec<String>,
    pub npnr_env: Vec<(String, String)>,
    pub combined_in: String,
    pub synth_cmd: String,
    pub synth_src: String,
    /// composed here too so --print-plan pins THE script the run executes
    pub bitgen_script: String,
}

pub fn compose(env: &BindEnv, plan: &Value) -> Result<BindPlan, String> {
    let knobs = Knobs::from_env()?;
    let top = plan
        .get("top")
        .and_then(|v| v.as_str())
        .ok_or("plan.top missing")?
        .to_string();
    let part = env.part.clone();
    let xdc = plan
        .get("xdc")
        .and_then(|v| v.as_str())
        .ok_or("plan.xdc missing")?
        .to_string();
    // The frontend is authoritative for elaborated instance identity. In particular, a slang
    // `select` such as cores[1].core_instance resolves to a concrete cell and may carry a
    // parameter-specialized module type. Keep the raw plan as the fallback for --print-plan
    // before frontend materialization, but execute binds from the resolved partition records.
    let resolved_plan = std::fs::read("build/module_gen_frontend.resolved.json")
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let has_selectors = plan
        .get("partitions")
        .and_then(|v| v.as_array())
        .map(|parts| parts.iter().any(|p| p.get("select").is_some()))
        .unwrap_or(false);
    if has_selectors && resolved_plan.is_none() {
        return Err(
            "selector-based plan requires build/module_gen_frontend.resolved.json; run `sstore frontend` first"
                .into(),
        );
    }
    let parts: Vec<Value> = resolved_plan
        .as_ref()
        .and_then(|v| v.get("partitions"))
        .and_then(|v| v.as_array())
        .or_else(|| plan.get("partitions").and_then(|v| v.as_array()))
        .ok_or("plan.partitions missing")?
        .clone();
    let gbd = plan
        .get("build")
        .and_then(|b| b.get("gen_build_dir_template"))
        .and_then(|v| v.as_str())
        .unwrap_or("build/opensstore-{partition_id}")
        .to_string();
    let here = env.split_dir.join("bind");
    let here_s = here.to_string_lossy();

    // glue design synthesis — KEY MATERIAL, composed in tools.rs.
    let glue_extra: Vec<String> = Vec::new();
    let synth_src = tools::glue_synth_src(&glue_extra);
    let synth_cmd = tools::glue_synth_cmd(&top, &synth_src);

    // the per-gen views the composers consume, all in PLAN order
    let pid_of = |p: &Value| p["partition_id"].as_str().unwrap_or_default().to_string();
    let wt_of = |p: &Value| p["wrapper_top"].as_str().unwrap_or_default().to_string();
    let gens_pw: Vec<(String, String)> = parts.iter().map(|p| (pid_of(p), wt_of(p))).collect();
    let gens_pwi: Vec<(String, String, String)> = parts
        .iter()
        .map(|p| {
            (
                pid_of(p),
                wt_of(p),
                p["instance_path"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let engine = env.engine;
    engine.check_bind_knobs(&knobs)?;
    let mut freeze_argvs = Vec::new();
    let verify_argv;
    let combined_in;
    match engine {
        tools::Engine::Legacy => {
            // prepare frozen views for native import in nextpnr's JSON frontend
            for (pid, wt) in &gens_pw {
                freeze_argvs.push((
                    pid.clone(),
                    tools::freeze_gen_argv(&here_s, &env.plan_path, &gbd, pid, wt, &knobs),
                ));
            }
            verify_argv = Some(tools::verify_combined_argv(
                &here_s,
                &top,
                &gbd,
                &gens_pwi,
                &format!("{BIND}/bind_routed.json"),
            ));
            combined_in = format!("{BIND}/glue_mapped.json");
        }
        tools::Engine::Himbaechel => {
            // splice every gen's synth netlist into the glue by name, and write
            // the gens' placement (and routing) as the solve's replay files.
            freeze_argvs.push((
                "splice".into(),
                tools::splice_gen_argv(&here_s, &env.plan_path, &top, &gbd, &gens_pwi),
            ));
            freeze_argvs.push((
                "replay".into(),
                tools::replay_gen_argv(&here_s, &gbd, &gens_pwi, &knobs),
            ));
            verify_argv = None;
            combined_in = tools::HB_BIND_IN.to_string();
        }
    }

    // the one nextpnr pass — argv/env composed in tools.rs, decisions ride in as Knobs.
    let frozen_imports: Vec<(String, String, String)> = gens_pwi
        .iter()
        .map(|(pid, wt, inst)| (wt.clone(), inst.clone(), pid.clone()))
        .collect();
    let inputs = tools::NpnrBindInputs {
        chipdb: &env.chipdb,
        xdc: &xdc,
        combined_in: &combined_in,
        here: &here_s,
        part: &part,
        cwd_bind: format!("{}/{BIND}", env.cwd.display()),
        knobs: &knobs,
        frozen_imports: &frozen_imports,
    };
    let (npnr_cmd, npnr_env) = match engine {
        tools::Engine::Legacy => tools::npnr_bind_composition(&inputs),
        tools::Engine::Himbaechel => tools::npnr_bind_composition_hb(&inputs),
    };

    // the remaining steps, composed at plan time so --print-plan pins them all
    let bitgen_script = tools::bitgen_script(&part)?;
    Ok(BindPlan {
        top,
        part,
        xdc,
        parts,
        gbd,
        knobs,
        engine,
        freeze_argvs,
        verify_argv,
        npnr_cmd,
        npnr_env,
        combined_in,
        synth_cmd,
        synth_src,
        bitgen_script,
    })
}

pub fn plan_as_json(p: &BindPlan) -> Value {
    let mut v = plan_as_json_common(p);
    // named only off the default (legacy) engine
    if p.engine != tools::Engine::Legacy {
        v["engine"] = json!(p.engine.as_str());
    }
    v
}

fn plan_as_json_common(p: &BindPlan) -> Value {
    json!({
        "top": p.top, "part": p.part, "xdc": p.xdc, "combined_in": p.combined_in,
        "bind_mode": p.knobs.mode().as_str(),
        "knobs": {
            "reuse_routing": p.knobs.reuse_routing,
            "native_import": true, "faithful_reuse": p.knobs.faithful_reuse,
            "const_freeze": p.knobs.const_freeze, "fuzzy_hops": p.knobs.fuzzy_hops,
            "freq": p.knobs.freq,
            "dump_state": p.knobs.dump_state, "confine_rest": p.knobs.confine_rest,
            "no_glue_cache": p.knobs.no_glue_cache,
            "replay_conflict": p.knobs.replay_conflict,
        },
        "glue": {"synth_cmd": p.synth_cmd, "synth_src": p.synth_src},
        "freeze": Value::Object(p.freeze_argvs.iter().map(|(pid, a)| (pid.clone(), json!(a))).collect()),
        "verify_argv": p.verify_argv,
        "npnr_cmd": p.npnr_cmd,
        "npnr_env": Value::Object(p.npnr_env.iter().map(|(k, v)| (k.clone(), json!(v))).collect()),
        "bitgen_script": p.bitgen_script,
    })
}

fn py(what: &str, argv: &[String], chipdb: &str) -> Result<(), String> {
    runner::Cmd::new("python3")
        .args(argv.iter().cloned())
        .env("SHORTSHIFT_ARCH_CHIPDB", chipdb)
        .run_step(what)
}

/// The full bind. `print_plan` short-circuits after composition (no side effects at all).
pub fn run_bind(
    root: &Path,
    cwd: &Path,
    plan_path: &str,
    part: Option<&str>,
    print_plan: bool,
) -> Result<i32, String> {
    let env = BindEnv::new(root, cwd, plan_path, part)?;
    let plan: Value = serde_json::from_slice(
        &std::fs::read(plan_path).map_err(|e| format!("cannot read plan {plan_path}: {e}"))?,
    )
    .map_err(|e| format!("bad plan: {e}"))?;

    let bplan = compose(&env, &plan)?;
    // sstore.toml: the store-root override.
    let cfg = crate::exec::config::Config::load(root, cwd)?;
    if print_plan {
        println!(
            "{}",
            serde_json::to_string_pretty(&plan_as_json(&bplan)).unwrap()
        );
        return Ok(0);
    }

    std::fs::create_dir_all(BIND).map_err(|e| e.to_string())?;
    let t_all = now();
    let mut doc = BindStatsDoc {
        core: BindStats::default(),
        extras: Map::new(),
    };
    doc.extras.insert("top".into(), json!(bplan.top));
    doc.extras.insert(
        "partitions".into(),
        json!(bplan
            .parts
            .iter()
            .map(|p| p["partition_id"].clone())
            .collect::<Vec<_>>()),
    );
    let mut steps = Map::new();
    let npnr_host = env.npnr_host.clone();
    doc.core.toolchain = BindToolchain {
        chipdb: env.chipdb.clone(),
        chipdb_sha256: sha256_file(&env.chipdb).unwrap_or_default(),
        opensstore_image: env.img.clone(),
        // "" on failure keeps the record shape
        opensstore_image_id: if let Some(id) = crate::exec::runtime::in_image_id() {
            id.to_string()
        } else if crate::exec::runtime::current().bulk().is_native() {
            crate::exec::runtime::current()
                .release_manifest
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "native".to_string())
        } else {
            runner::docker_image_id(&env.img).unwrap_or_default()
        },
        release_manifest_sha256: crate::exec::runtime::current()
            .release_manifest
            .as_ref()
            .and_then(|p| spec::sha256_file(p).ok()),
        nextpnr: match &npnr_host {
            Some(b) => BindNextpnr {
                mode: "host".into(),
                bin: Some(b.clone()),
                sha256: Some(sha256_file(b).unwrap_or_default()),
            },
            None => BindNextpnr {
                mode: "image".into(),
                bin: None,
                sha256: None,
            },
        },
    };
    doc.extras.insert("engine".into(), json!("sstore")); // the one additive field

    // ── 0. open each gen's obit: hash-verify every member (hard error) ─────────────────────
    let mut obit_dirs: Map<String, Value> = Map::new();
    let mut obit_stats = Map::new();
    for p in &bplan.parts {
        let pid = p["partition_id"].as_str().unwrap_or_default();
        let ob = format!("{}/{pid}.obit", bplan.gbd.replace("{partition_id}", pid));
        if !Path::new(&ob).is_dir() {
            return Err(format!(
                "{pid}: {ob} not found — build the gens first (make opensstore-obits; \
                 opensstore-bind does this itself)."
            ));
        }
        let man: Value = serde_json::from_slice(
            &std::fs::read(format!("{ob}/obit_manifest.json"))
                .map_err(|e| format!("{pid}: obit_manifest.json unreadable: {e}"))?,
        )
        .map_err(|e| format!("{pid}: bad obit manifest: {e}"))?;
        for (name, want) in man["members"].as_object().into_iter().flatten() {
            let got = spec::sha256_file(Path::new(&format!("{ob}/{name}")))
                .map_err(|e| format!("{pid}:{name}: {e}"))?;
            if Some(got.as_str()) != want.as_str() {
                return Err(format!("obit member hash mismatch: {pid}:{name}"));
            }
        }
        // manifest v2 stamps spec_address; v1 obits carried content_address. bind_stats
        // keeps the "content_address" KEY (schema compat) valued with whichever identity
        // the manifest carries: the gen's cache identity.
        let identity = man
            .get("spec_address")
            .cloned()
            .unwrap_or_else(|| man["content_address"].clone());
        let preflight = std::fs::read(format!("{ob}/preflight.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or(Value::Null);
        obit_stats.insert(
            pid.to_string(),
            json!({"content_address": identity, "spec_address": man.get("spec_address"),
                   "members": man["members"], "preflight": preflight}),
        );
        obit_dirs.insert(pid.to_string(), Value::String(ob));
    }
    doc.extras.insert("obit".into(), Value::Object(obit_stats));

    // Gen impl_ids for the bind key — the Merkle edge: each obit's impl_id is the same
    // content hash the store computes at publish (ALL obit files, incl. its manifest), so a
    // store-materialized obit's id equals its store entry's, and an out-of-store obit
    // (SPLIT_NO_GEN_CACHE) still gets a well-defined id.
    let mut gen_impl_ids: Vec<String> = Vec::new();
    for dir in obit_dirs.values() {
        let members = crate::store::dir_members(Path::new(dir.as_str().unwrap()))?;
        gen_impl_ids.push(crate::store::impl_id_of(&members));
    }

    // Selection provenance. The floorplan CONTENT record is MANDATORY: bind_stats must
    // always say which floorplan placed the gens (BindStats.floorplan is required), so a
    // bind without a readable selections record is a hard error — resolve writes it on
    // every gens/bind run.
    let sel_bytes = std::fs::read("build/sstore_selections.json").map_err(|e| {
        format!(
            "bind requires build/sstore_selections.json (written by `sstore resolve`) — \
             it carries the mandatory floorplan content record: {e}"
        )
    })?;
    let sel: Value = serde_json::from_slice(&sel_bytes)
        .map_err(|e| format!("unreadable build/sstore_selections.json: {e}"))?;
    let fp = sel.get("floorplan").cloned().ok_or(
        "build/sstore_selections.json carries no floorplan record — stale resolve output \
         (pre-content-key); re-run resolve",
    )?;
    let fp_record = fp.clone();
    // typed core AND verbatim forward: compose() overwrites the typed serialization with
    // the forwarded bytes (vintage-stable) after asserting content_key agreement
    doc.core.floorplan = serde_json::from_value::<FloorplanRecord>(fp.clone())
        .map_err(|e| format!("selections floorplan record does not match FloorplanRecord: {e}"))?;
    doc.extras.insert("floorplan".into(), fp);
    doc.extras.insert("gen_selection".into(), sel.clone());

    steps.insert("dump".into(), json!(0.0));

    // ── Materialize slang-elaborated glue JSON + compatibility artifacts ───────────
    glue::emit_bind_top().map_err(|e| format!("emit_bind_top: {e}"))?;
    let gen_sources_ok = json!("ok");

    // ── glue Action key (needed for the bind key too, so computed pre-container).
    // ONE definition in pipeline/glue.rs, shared with the standalone `sstore glue` stage.
    let image_id = glue::glue_image_id(&env.img);
    let key = glue::glue_action_key(&bplan.synth_cmd, &bplan.synth_src, image_id.as_deref())?;

    let store_root = crate::exec::config::resolve_store_root(None, &cfg, &env.cwd);

    // ── the BIND key: exact hash over the bind's complete input set,
    // sorted child gen impl_ids (the Merkle edge), the glue Action key, the top xdc and
    // plan BYTES, the arch (nextpnr sha / chipdb sha / image id), and every output-affecting
    // mode knob. Every bind publishes its artifacts under this key.
    let xdc_sha = sha256_file(&bplan.xdc)
        .ok_or_else(|| format!("top xdc {} unreadable (bind key input)", bplan.xdc))?;
    let plan_sha = sha256_file(&env.plan_path)
        .ok_or_else(|| format!("plan {} unreadable (bind key input)", env.plan_path))?;
    let bind_key = bind_action_key(
        &gen_impl_ids,
        &key,
        &xdc_sha,
        &plan_sha,
        env.npnr_host.as_deref().and_then(sha256_file).as_deref(),
        &sha256_file(&env.chipdb).unwrap_or_default(),
        image_id.as_deref().unwrap_or(""),
        &bind_key_knobs(&bplan.knobs, std::env::vars()),
    );
    doc.core.bind_action_key = bind_key.clone();
    let bind_pkg_dir = store_root.join("actions").join("bind").join(&bind_key);

    // The package must preserve the ROUTED design + the exact floorplan it solved under,
    // so the vault can reconstruct a bind without the wipeable build tree. Stage the
    // floorplan snapshot NOW — both the success package and any failure record pick it up
    // from there. Best effort (provenance, never fails the bind), but a miss is loud.
    if let Err(e) = stage_floorplan_snapshot(&fp_record, &plan_sha) {
        println!("[sstore bind] WARNING: floorplan snapshot not staged: {e}");
    }

    // ── FROM_CACHE (opt-in): a key HIT does NOT skip the solve by DEFAULT (runtime rows
    // must never be fabricated by a cache hit). SPLIT_BIND_FROM_CACHE=1 materializes the
    // published package instead, and bind_stats carries from_cache=true + the ORIGINAL
    // run's numbers untouched (never fabricate fresh timings).
    if env_flag("SPLIT_BIND_FROM_CACHE", "") {
        if bind_pkg_dir.join("manifest.json").is_file() {
            materialize_cached_bind(&bind_pkg_dir, Path::new(BIND))?;
            let mut cached_stats: Map<String, Value> = serde_json::from_slice(
                &std::fs::read(format!("{BIND}/bind_stats.json")).map_err(|e| e.to_string())?,
            )
            .map_err(|e| format!("cached bind_stats unreadable: {e}"))?;
            cached_stats.insert("from_cache".into(), json!(true));
            cached_stats.insert("bind_action_key".into(), json!(bind_key));
            let sv = Value::Object(cached_stats);
            std::fs::write(
                format!("{BIND}/bind_stats.json"),
                serde_json::to_vec_pretty(&sv).unwrap(),
            )
            .map_err(|e| e.to_string())?;
            println!(
                "[sstore bind] FROM_CACHE hit {}… -> materialized package (no solve; stats \
                 carry the ORIGINAL run's numbers, from_cache=true)",
                &bind_key[..16]
            );
            return Ok(0);
        }
        println!(
            "[sstore bind] FROM_CACHE requested but no package for {}… — solving fresh",
            &bind_key[..16]
        );
    }

    // ── warm container (after the cache branch: a FROM_CACHE hit never pays the startup) ──
    let container = runner::WarmContainer::start(&env.root, &env.prjxray, &env.workdir, &env.img)?;

    // ── glue synth as an EXACT-KEY Action (pipeline/glue.rs; a prior `sstore glue`
    // makes this a HIT on cold binds too) ────
    let t = now();
    let cached = glue::ensure_glue(
        &store_root,
        bplan.knobs.no_glue_cache,
        &key,
        &bplan.synth_cmd,
        &|cmd| container.sh("glue synth", cmd),
    )?;
    doc.extras.insert("glue_cached".into(), json!(cached));

    // ── prepare native imports: nextpnr imports each frozen partition directly beside
    // the slang-elaborated glue design.
    for (label, argv) in &bplan.freeze_argvs {
        let what = match bplan.engine {
            tools::Engine::Legacy => format!("freeze_gen {label}"),
            tools::Engine::Himbaechel => format!("{label}_gen"),
        };
        py(&what, argv, &env.chipdb)?;
    }
    if bplan.engine != tools::Engine::Legacy {
        doc.extras
            .insert("nextpnr_engine".into(), json!(bplan.engine.as_str()));
    }
    doc.extras.insert("native_import".into(), json!(true));
    let import_prep_s = round2(t.elapsed().as_secs_f64());
    steps.insert("import_prep".into(), json!(import_prep_s));
    // Compatibility alias for collectors that predate the native-only import step name.
    steps.insert("combine".into(), json!(import_prep_s));
    // frozen_import is CONSTANT true (collector-compat field); bind_mode carries the
    // two-mode name.
    doc.extras.insert("frozen_import".into(), json!(true));
    doc.core.bind_mode = bplan.knobs.mode();
    doc.extras
        .insert("replay_conflict".into(), json!(bplan.knobs.replay_conflict));
    // ── knob export: EVERY resolved internal knob in one block, keyed and non-keyed
    // alike. The key projection is reused verbatim, plus the deliberately-unkeyed knobs.
    let mut knobs_export = knobs_key_projection(&bplan.knobs);
    if let Value::Object(m) = &mut knobs_export {
        m.insert("bind_mode".into(), json!(bplan.knobs.mode().as_str()));
        // NOT keyed: read-only hook / cache policy
        m.insert("dump_state".into(), json!(bplan.knobs.dump_state));
        m.insert("no_glue_cache".into(), json!(bplan.knobs.no_glue_cache));
    }
    doc.extras.insert("knobs".into(), knobs_export);
    // confinement_margin: what the selected gens were ACTUALLY built under, read from
    // each impl's store record — never this process's env, which says nothing about how
    // cached gens were built.
    // uniform -> that value; disagreeing gens -> "mixed" (per-gen truth stays in the
    // records); no record (pre-export impls) -> null, shown as unknown, never guessed.
    let margins: Vec<Option<String>> = sel["partitions"]
        .as_object()
        .map(|parts| {
            parts
                .values()
                .filter_map(|s| {
                    let (spec, imp) = (s["spec_address"].as_str()?, s["impl_id"].as_str()?);
                    Some(
                        std::fs::read(store_root.join(spec).join(imp).join("impl.json"))
                            .ok()
                            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                            .and_then(|r| r["route_confine_margin"].as_str().map(String::from)),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let uniq: std::collections::BTreeSet<_> = margins.iter().flatten().cloned().collect();
    let any_unknown = margins.is_empty() || margins.iter().any(Option::is_none);
    doc.extras.insert(
        "confinement_margin".into(),
        if any_unknown {
            Value::Null // any pre-export impl ⇒ unknown beats implying (never guess)
        } else if uniq.len() == 1 {
            json!(uniq.into_iter().next().unwrap())
        } else {
            json!("mixed") // all recorded, and they genuinely differ
        },
    );

    // ── the one nextpnr pass ─────────────────────────────────────────────────────────────
    if bplan.knobs.reuse_routing {
        doc.extras.insert("reuse_routing".into(), json!(true));
    }
    if let Some(h) = &bplan.knobs.fuzzy_hops {
        doc.extras.insert(
            "fuzzy_hops".into(),
            json!(h
                .parse::<i64>()
                .map_err(|e| format!("bad SPLIT_BIND_FUZZY_HOPS: {e}"))?),
        );
        let bw = env_nonempty("SPLIT_FUZZY_BREAKAWAY").unwrap_or_else(|| "0.5".into());
        doc.extras.insert(
            "fuzzy_breakaway".into(),
            json!(bw
                .parse::<f64>()
                .map_err(|e| format!("bad SPLIT_FUZZY_BREAKAWAY: {e}"))?),
        );
    }
    if let Some(f) = &bplan.knobs.freq {
        doc.extras.insert(
            "target_freq_mhz".into(),
            json!(f
                .parse::<f64>()
                .map_err(|e| format!("bad SPLIT_BIND_FREQ: {e}"))?),
        );
    }
    if let Some(cr) = bplan.knobs.confine_rest {
        doc.extras.insert("confine_rest".into(), json!(cr.as_str()));
    }
    // single-slot hygiene: stale sidecars from an earlier MODE must not be folded into this
    // run's report.
    let _ = std::fs::remove_file(format!("{BIND}/fuzzy_rebind.json"));

    let t = now();
    let route_out = format!("{BIND}/bind_route.out");
    let _ = std::fs::remove_file(&route_out);
    // same for the routed design: a stale copy must never be packaged as THIS solve's
    let _ = std::fs::remove_file(format!("{BIND}/bind_routed.json"));
    let mut npnr_env = bplan.npnr_env.clone();
    npnr_env.push(("SHORTSHIFT_ARCH_CHIPDB".into(), env.chipdb.clone()));
    npnr_env.push((
        "SHORTSHIFT_ARCH_CHIPDB_SHA256".into(),
        spec::sha256_file(Path::new(&env.chipdb)).map_err(|e| e.to_string())?,
    ));
    let rc = run_npnr(&env, &container, &bplan.npnr_cmd, &npnr_env, &route_out)?;
    steps.insert("nextpnr".into(), json!(round2(t.elapsed().as_secs_f64())));
    let log = std::fs::read_to_string(&route_out).unwrap_or_default();
    doc.core.fmax_mhz = crate::parse::route_log_fmax(&log).as_f64();
    doc.extras.insert(
        "routing_replay".into(),
        crate::parse::routing_replay(
            &log,
            bplan.knobs.reuse_routing,
            if rc == 0 { "complete" } else { "failed" },
        ),
    );
    if bplan.engine == tools::Engine::Himbaechel {
        // what -o preplaced / -o prerouted held of the gens
        doc.extras
            .insert("replay".into(), crate::parse::hb_replay(&log));
    }
    doc.extras.insert("cells_locked".into(), Value::Null);
    doc.extras.insert("lock_mode".into(), Value::Null);
    if let Ok(bytes) = std::fs::read(format!("{BIND}/fuzzy_rebind.json")) {
        if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
            doc.core.fuzzy_rebind = Some(v);
        }
    }
    steps.insert("gen_sources".into(), gen_sources_ok.clone());
    if rc != 0 {
        doc.extras
            .insert("failure".into(), crate::parse::nextpnr_failure(&log, rc));
        doc.write(&steps, &t_all, "failed")?;
        // failed SOLVES leave a durable record too (the diagnostics would otherwise vanish
        // with the next build wipe). Sibling namespace (actions/bind-failures/<key>/<epoch_ms>/):
        // the success slot stays a pure atomic-rename target.
        match publish_bind_failure(&store_root, Path::new(BIND), &bind_key, "nextpnr") {
            Ok(dir) => println!("[sstore bind] failure record -> {}", dir.display()),
            Err(e) => println!("[sstore bind] WARNING: failure record not published: {e}"),
        }
        println!("nextpnr FAILED; see {route_out}");
        return Ok(1);
    }

    // Native import has no intermediate combined netlist, so verify nextpnr's written
    // packed design instead. Advisory only: a fast structural tripwire; hardware remains the
    // functional gate. (himbaechel: no verify_argv; the replay counts say what was held)
    if let Some(v) = bplan.verify_argv.as_ref() {
        if let Ok((false, code)) = runner::Cmd::new("python3")
            .args(v.iter().cloned())
            .run_streamed()
        {
            println!(
                "[sstore bind] WARNING: native verify_combined flagged structural issues \
                 (rc={code:?}); HIL is the gate but inspect before trusting the bitstream."
            );
        }
    }

    // cells_locked/lock_mode: always null, kept for bind_stats schema symmetry.
    doc.extras.insert("cells_locked".into(), Value::Null);
    doc.extras.insert("lock_mode".into(), Value::Null);
    // ── fasm2frames + bitgen ────────────────────────────────────────────────────────────
    // COMPILE EVERYTHING AS 50t — bind.bit is uniformly 50t-headered in the store. The
    // Basys3 die's 35t-ness is a flash-time property, adapted at the ONE flash boundary
    // (the IDCODE word is patched on a temp copy); the HIL guard accepts patch(member).
    let t = now();
    if let Err(e) = container.sh("bitgen", &bplan.bitgen_script) {
        steps.insert("bitgen".into(), Value::Null);
        doc.extras.insert(
            "failure".into(),
            json!({"stage": "bitgen", "kind": "step_error", "detail": e}),
        );
        doc.write(&steps, &t_all, "failed")?;
        match publish_bind_failure(&store_root, Path::new(BIND), &bind_key, "bitgen") {
            Ok(dir) => println!("[sstore bind] failure record -> {}", dir.display()),
            Err(e) => println!("[sstore bind] WARNING: failure record not published: {e}"),
        }
        return Ok(1);
    }
    steps.insert("bitgen".into(), json!(round2(t.elapsed().as_secs_f64())));

    steps.insert("gen_sources".into(), gen_sources_ok);
    let stats_v = doc.write(&steps, &t_all, "complete")?;

    // ── publish EVERY bind as a keyed package: build/opensstore-bind/ stays the live
    // human-facing slot, but the artifacts become durably addressable.
    // .bit is run-nonced (header timestamp), so the package is the ONLY stable address for
    // a specific bitstream. First-write-wins on an existing key: same inputs, same solve.
    // bind_routed.json is a member so the routed design survives a build/ wipe (render,
    // post-hoc timing). floorplan.resolved.json + floorplan.provenance.json pin the exact
    // floorplan the solve placed under (provenance re-verifies the content key).
    let mut members: Vec<(String, String)> = [
        "bind.fasm",
        "bind.bit",
        "bind_stats.json",
        "bind_top.v",
        "glue_source.json",
        "bind_route.out",
        "bind_routed.json",
        "floorplan.resolved.json",
        "floorplan.provenance.json",
    ]
    .iter()
    .map(|n| (n.to_string(), format!("{BIND}/{n}")))
    .collect();
    if bplan.engine == tools::Engine::Himbaechel {
        // what the solve was told to hold of the gens, and what it refused
        let mut replay = vec![tools::HB_PREPLACED, tools::HB_PREPLACED_WHY];
        if bplan.knobs.reuse_routing {
            replay.push(tools::HB_PREROUTED);
        }
        for path in replay {
            let name = Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            members.push((name, path.to_string()));
        }
    }
    if let Some(ds) = &bplan.knobs.dump_state {
        // the state dump rides along only when the run produced it
        let base = Path::new(ds)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "bind_state.json".into());
        members.push((base, ds.clone()));
    }
    match publish_bind_package(&store_root, &bind_key, &members) {
        Ok((dir, true)) => println!(
            "[sstore bind] published package {}… -> {}",
            &bind_key[..16],
            dir.display()
        ),
        Ok((dir, false)) => {
            // The key already had a package (first-write-wins: same inputs ⇒ same solve,
            // and the fasm IS byte-identical) — but bind.bit is RUN-NONCED, so this run's
            // fresh header differs from the package member and the HIL sha guard would
            // refuse every flight after a key's first solve. Realign the LIVE slot's
            // bind.bit to the package member: byte-equivalent fabric, package-addressed
            // nonce. bind_stats keeps THIS run's fresh runtime numbers.
            match std::fs::copy(dir.join("bind.bit"), format!("{BIND}/bind.bit")) {
                Ok(_) => println!(
                    "[sstore bind] package {}… pre-existing — live bind.bit realigned to the package member (fasm identical; .bit differs only in the run nonce)",
                    &bind_key[..16]
                ),
                Err(e) => println!(
                    "[sstore bind] WARNING: could not realign bind.bit to package {}…: {e}",
                    &bind_key[..16]
                ),
            }
        }
        // publish is provenance, not the build product — warn loudly, never fail the bind
        Err(e) => println!("[sstore bind] WARNING: bind package publish failed: {e}"),
    }

    println!("[sstore bind] DONE {:#}", &stats_v);
    Ok(0)
}

// ── the bind Action: key + package ──────────────────────────────────────────────────

/// Env the bind reads that cannot change its output: the cache lookup, diagnostics, GUI,
/// and engine plumbing paths. A name ending in `_` matches as a prefix.
const AMBIENT_UNKEYED: &[&str] = &[
    "SPLIT_BIND_FROM_CACHE",
    "SPLIT_DUMP_OUT",
    "SPLIT_DUMP_OVERUSE",
    "SPLIT_REUSE_DIAG",
    "SPLIT_GUI_",
    "SPLIT_OVERUSE_TRACE_",
    "SPLIT_DIR",
    "SPLIT_BIND_PY",
    "SPLIT_BIND_PART",
    "SPLIT_BIND_FUZZY_OUT",
    "SPLIT_BIND_CONFINE_CACHE",
    "SPLIT_FLOORPLAN_JSON",
    "SPLIT_NO_GEN_CACHE",
    "SPLIT_MONOFP_",
    "BOUNDARY_GEN_BUILD_DIR",
    "BOUNDARY_ROLE",
    "BOUNDARY_IFACE",
];

/// Non-empty `SPLIT_*`/`BOUNDARY_*` env outside the knob table. The fork nextpnr and the
/// bind hooks read these directly, so each one is key material; a name missing from
/// `AMBIENT_UNKEYED` costs a cache miss, never a wrong package.
pub fn ambient_env_projection(vars: impl IntoIterator<Item = (String, String)>) -> Value {
    let unkeyed = |k: &str| {
        AMBIENT_UNKEYED.iter().any(|p| {
            if p.ends_with('_') {
                k.starts_with(p)
            } else {
                k == *p
            }
        })
    };
    let m: std::collections::BTreeMap<String, Value> = vars
        .into_iter()
        .filter(|(k, v)| {
            (k.starts_with("SPLIT_") || k.starts_with("BOUNDARY_"))
                && !v.is_empty()
                && opensstore_contract::knob_by_env(k).is_none()
                && !opensstore_contract::DEPRECATED_ENVS
                    .iter()
                    .any(|(d, _)| d == k)
                && !unkeyed(k)
        })
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    json!(m)
}

/// The bind key's knob material. `ambient_env` is present only when non-empty, so keys
/// without ambient env are unchanged.
pub fn bind_key_knobs(k: &Knobs, vars: impl IntoIterator<Item = (String, String)>) -> Value {
    let mut v = knobs_key_projection(k);
    let ambient = ambient_env_projection(vars);
    if ambient.as_object().is_some_and(|m| !m.is_empty()) {
        v["ambient_env"] = ambient;
    }
    v
}

/// Project the OUTPUT-AFFECTING knobs into the key. NOT keyed: DUMP_STATE and
/// NO_GLUE_CACHE (read-only hook / cache policy — both bit-identical by doctrine),
/// FROM_CACHE (the lookup itself). fuzzy_breakaway rides only when fuzzy is on (default
/// "0.5"). All strings/bools/null — no floats in key material.
pub fn knobs_key_projection(k: &Knobs) -> Value {
    json!({
        "reuse_routing": k.reuse_routing,
        // CONSTANT true (frozen import unconditional): keeps every
        // default-path key byte-identical.
        "frozen_import": true,
        "native_import": true,
        "faithful_reuse": k.faithful_reuse,
        "const_freeze": k.const_freeze,
        "fuzzy_hops": k.fuzzy_hops,
        "fuzzy_breakaway": k.fuzzy_hops.as_ref().map(|_| {
            std::env::var("SPLIT_FUZZY_BREAKAWAY").unwrap_or_else(|_| "0.5".into())
        }),
        // CONSTANT false: an accepted no-op knob, kept for key bytes.
        "ff_only": false,
        "freq": k.freq,
        "confine_rest": k.confine_rest,
        // cross-gen replay-collision policy — output-affecting
        "replay_conflict": k.replay_conflict,
        // NOT keyed: the flash part (every store bind.bit is uniformly 50t and the flash
        // boundary owns the die adaptation, so there is no per-part package variant).
    })
}

/// The bind's exact key: canonical hash over the complete input set. Child gen impl_ids are
/// SORTED — the key must not depend on partition iteration order (the Merkle edge is a set).
#[allow(clippy::too_many_arguments)]
pub fn bind_action_key(
    gen_impl_ids: &[String],
    glue_key: &str,
    xdc_sha256: &str,
    plan_sha256: &str,
    nextpnr_sha256: Option<&str>,
    chipdb_sha256: &str,
    image_id: &str,
    knobs: &Value,
) -> String {
    let mut ids: Vec<&String> = gen_impl_ids.iter().collect();
    ids.sort();
    crate::spec::canonical_hash(&json!({
        "schema": 1,
        "gen_impl_ids": ids,
        "glue_key": glue_key,
        "xdc_sha256": xdc_sha256,
        "plan_sha256": plan_sha256,
        "nextpnr_sha256": nextpnr_sha256,
        "chipdb_sha256": chipdb_sha256,
        "image_id": image_id,
        "knobs": knobs,
    }))
}

/// Stage the resolved-floorplan snapshot into the live bind slot:
/// `floorplan.resolved.json` = the exact bytes of the floorplan the gens were resolved
/// against (path + content_key from the selections record), `floorplan.provenance.json` =
/// where it came from and whether the bytes still match the recorded content key (the file
/// could have been edited between resolve and bind — never assume, re-verify).
/// Both then ride the bind package (and any failure record) as ordinary file members.
fn stage_floorplan_snapshot(fp_record: &Value, plan_sha256: &str) -> Result<(), String> {
    let path = fp_record
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("selections floorplan record has no path")?;
    let recorded_key = fp_record
        .get("content_key")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    std::fs::copy(path, format!("{BIND}/floorplan.resolved.json"))
        .map_err(|e| format!("cannot snapshot floorplan {path}: {e}"))?;
    let fresh = spec::floorplan_content_record(Path::new(path))
        .map_err(|e| format!("floorplan {path} content key: {e}"))?;
    let verified = fresh.content_key == recorded_key;
    if !verified {
        println!(
            "[sstore bind] WARNING: floorplan {path} bytes changed since resolve \
             (content_key {} != selected {}) — snapshot marked unverified",
            &fresh.content_key[..16.min(fresh.content_key.len())],
            &recorded_key[..16.min(recorded_key.len())]
        );
    }
    let prov = json!({
        "schema": 1,
        "content_key": recorded_key,
        "content_key_packaged": fresh.content_key,
        "verified": verified,
        "source_path": path,
        // from the record when the selections carried one, else this re-read's
        // resolution — recorded, never guessed
        "name": fp_record.get("name").and_then(|v| v.as_str()).map(String::from)
            .or(fresh.name.clone()),
        "plan_sha256": plan_sha256,
    });
    std::fs::write(
        format!("{BIND}/floorplan.provenance.json"),
        serde_json::to_vec_pretty(&prov).unwrap(),
    )
    .map_err(|e| e.to_string())
}

/// Publish a durable record of a FAILED solve under
/// `.sstore/actions/bind-failures/<bind_key>/<epoch_ms>/` — diagnostics + light inputs
/// only (the gen artifacts are already store-addressed by the impl_ids inside the
/// packaged bind_stats). A SIBLING namespace, not a subdir of the success key:
/// `actions/bind/<key>` must stay a pure atomic-rename target (a pre-created subdir would
/// break first-write-wins AND the tmp→final rename). Attempt-stamped ⇒ append-only.
pub fn publish_bind_failure(
    store_root: &Path,
    bind_dir: &Path,
    bind_key: &str,
    stage: &str,
) -> Result<PathBuf, String> {
    let epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let ns = store_root
        .join("actions")
        .join("bind-failures")
        .join(bind_key);
    let mut sources: Vec<(String, crate::store::MemberSource)> = Vec::new();
    for n in [
        "bind_route.out",
        "bind_stats.json",
        "bind_top.v",
        "glue_source.json",
        "floorplan.resolved.json",
        "floorplan.provenance.json",
    ] {
        let src = bind_dir.join(n);
        if src.is_file() {
            sources.push((
                n.to_string(),
                crate::store::MemberSource::File { src, sha: None },
            ));
        }
    }
    let record = json!({
        "schema": 1,
        "kind": "bind_failure",
        "stage": stage,
        "bind_action_key": bind_key,
        "epoch_ms": epoch_ms,
    });
    sources.push((
        "failure.json".into(),
        crate::store::MemberSource::Bytes(serde_json::to_vec_pretty(&record).unwrap()),
    ));
    let mut extra = Map::new();
    extra.insert("bind_action_key".into(), json!(bind_key));
    extra.insert("stage".into(), json!(stage));
    let (dir, _created) = crate::store::publish_package(
        store_root,
        &ns,
        &epoch_ms.to_string(),
        &sources,
        extra,
        &[],
        "bind failure record",
    )?;
    Ok(dir)
}

/// Publish the bind package atomically under `.sstore/actions/bind/<key>/` with a manifest
/// of member sha256s. An existing key is left untouched (same inputs ⇒ same solve); the
/// returned bool says whether THIS call created the package (false = pre-existing — the
/// caller realigns the live bind.bit to the package member, see run_bind).
pub fn publish_bind_package(
    store_root: &Path,
    key: &str,
    members: &[(String, String)], // (member name, source path)
) -> Result<(PathBuf, bool), String> {
    let ns = store_root.join("actions").join("bind");
    if ns.join(key).is_dir() {
        return Ok((ns.join(key), false)); // first-write-wins: same inputs ⇒ same solve
    }
    let sources: Vec<(String, crate::store::MemberSource)> = members
        .iter()
        .map(|(name, src)| {
            (
                name.clone(),
                crate::store::MemberSource::File {
                    src: PathBuf::from(src),
                    sha: None,
                },
            )
        })
        .collect();
    let mut extra = Map::new();
    extra.insert("bind_action_key".into(), json!(key));
    crate::store::publish_package(store_root, &ns, key, &sources, extra, &[], "bind package")
}

/// Materialize a published bind package into the live slot: verify every member's sha
/// against the manifest FIRST (a corrupt package refuses loudly), then copy members in.
pub fn materialize_cached_bind(pkg_dir: &Path, bind_dir: &Path) -> Result<Vec<String>, String> {
    let members = crate::store::read_verified_manifest(pkg_dir, "bind package")?;
    std::fs::create_dir_all(bind_dir).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for name in members.keys() {
        std::fs::copy(pkg_dir.join(name), bind_dir.join(name))
            .map_err(|e| format!("materialize {name}: {e}"))?;
        names.push(name.clone());
    }
    Ok(names)
}

/// Host binary with env-extended argv when available, else the warm container with host
/// repo paths in args/env mapped to /repo (and SPLIT_/BOUNDARY_ env forwarded).
/// stdout+stderr both land in `out`.
fn run_npnr(
    env: &BindEnv,
    container: &runner::WarmContainer,
    args: &[String],
    extra_env: &[(String, String)],
    out: &str,
) -> Result<i32, String> {
    if let Some(bin) = &env.npnr_host {
        let mut cmd = runner::Cmd::new(bin)
            .args(args.iter().cloned())
            .envs(extra_env);
        if let Some(home) = &crate::exec::runtime::current().nextpnr().python_home {
            cmd = cmd.env("PYTHONHOME", home);
        }
        let code = cmd
            .run_to_file(Path::new(out))
            .map_err(|er| format!("cannot spawn nextpnr: {er}"))?;
        return Ok(code.unwrap_or(1));
    }
    // in-image fallback: docker exec with mapped paths + forwarded SPLIT_/BOUNDARY_ env
    let mut envs: Vec<(String, String)> = extra_env.to_vec();
    for (k, v) in std::env::vars() {
        if (k.starts_with("SPLIT_") || k.starts_with("BOUNDARY_"))
            && !envs.iter().any(|(ek, _)| ek == &k)
        {
            envs.push((k, v));
        }
    }
    let mapped_envs: Vec<(String, String)> = envs
        .iter()
        .map(|(k, v)| (k.clone(), env.repo_map(v)))
        .collect();
    let mut argv: Vec<String> = vec![env.engine.image_binary().into()];
    argv.extend(args.iter().map(|a| env.repo_map(a)));
    let code = container
        .exec_to_file(&mapped_envs, &argv, Path::new(out))
        .map_err(|e| format!("cannot docker exec nextpnr: {e}"))?;
    Ok(code.unwrap_or(1))
}

#[cfg(test)]
#[path = "../tests/pipeline_bind_tests.rs"]
mod tests;
