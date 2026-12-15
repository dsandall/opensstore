//! The Vivado-STA oracle as a memoized exact-key Action.
//!
//! Wraps the `tools/vivado_sta/run_sta.sh` pipeline (fasm2bels → RapidWright
//! PhysicalNetlistToDcp → host Vivado STA) in the store's Action pattern:
//! key = {measured package identity, the exact artifact member shas consumed, the
//! RapidWright bridge jar sha (PINNED 2022.2.1 — ≥2024 silently drops ALL routing and
//! times an unrouted netlist), the Vivado version string, the requested period}.
//! Output package under `.sstore/actions/oracle/<key>/`; write-back = an APPEND-ONLY
//! `oracle.json` sidecar in the measured bind package / gen impl dir (impl.json and the
//! manifest are NEVER rewritten — the sidecar sits outside the member manifest, so obit
//! round-trips and package materialization stay byte-identical).
//!
//! Every record carries a FIDELITY CLASS (see the `CLASS_*` constants), the artifact shas
//! it measured, the bridge/vivado provenance, host and date. A bare fmax without its tier is
//! unrepresentable. The oracle fmax is the ONLY citable fmax; nextpnr estimates stay
//! provenance-only.
//!
//! WHERE IT RUNS: on the Vivado host; the fasm2bels/RapidWright containers can exist
//! anywhere. `sstore oracle` therefore either runs on that host, or is pointed at a runner
//! that gets there — the key/package/sidecar layer is deliberately host-agnostic (pure file
//! ops + hashes) and the record stores `hostname` + `runner`. A test/mock runner produces
//! test fixtures only; it is visibly recorded as a non-default runner — never fake an
//! oracle number into the store.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use crate::exec::runner;
use crate::spec;

const BIND: &str = "build/opensstore-bind";

/// fidelity tiers. The class is a property of (design resource classes ×
/// reconstruction outcome), not of the slack number:
///   lut-faithful — LUT/FF/carry only; reconstruction + STA fully faithful.
///   otter-sound  — BRAM/DSP/LUTRAM class; STA reproduces on nextpnr's real routing
///                  (DSP class CLOSED) but the strict bitgen round-trip is still
///                  blocked by the two LUTRAM dialect gaps — fmax citable WITH this tier.
///   cpu-blocked  — the reconstruction itself failed (fasm2bels / RapidWright stage): the
///                  design hits a dialect gap; there is NO trustworthy number (fmax null).
///   failed       — the Vivado stage failed (possibly transient: license, crash). NOT
///                  memoized — a transient failure must not become a permanent cache entry.
pub const CLASS_LUT_FAITHFUL: &str = "lut-faithful";
pub const CLASS_OTTER_SOUND: &str = "otter-sound";
pub const CLASS_CPU_BLOCKED: &str = "cpu-blocked";
pub const CLASS_FAILED: &str = "failed";

/// Classify a SUCCESSFUL STA run from the measured FASM's resource classes: BRAM (RAMB),
/// DSP (DSP48), or LUTRAM (SLICEM LUT.RAM) features demote full
/// faithfulness to otter-sound; a pure LUT/FF/carry fabric is lut-faithful.
pub fn classify_success(fasm_text: &str) -> (&'static str, Vec<String>) {
    let mut basis = Vec::new();
    for line in fasm_text.lines() {
        if basis.len() >= 3 {
            break; // one witness per class is enough; keep the record small
        }
        let witness = |b: &mut Vec<String>, tag: &str| {
            if !b.iter().any(|x| x.starts_with(tag)) {
                b.push(format!(
                    "{tag}: {}",
                    line.split_whitespace().next().unwrap_or("")
                ));
            }
        };
        if line.contains("RAMB18") || line.contains("RAMB36") {
            witness(&mut basis, "bram");
        } else if line.contains("DSP48") || line.contains(".DSP_") {
            witness(&mut basis, "dsp");
        } else if line.contains("LUT.RAM") {
            witness(&mut basis, "lutram");
        }
    }
    if basis.is_empty() {
        (
            CLASS_LUT_FAITHFUL,
            vec!["fasm has LUT/FF/carry features only".into()],
        )
    } else {
        (CLASS_OTTER_SOUND, basis)
    }
}

/// The oracle's exact key. `target` identifies WHAT was measured (bind_action_key or gen
/// impl_id — the Merkle identity), `artifact_shas` the exact member bytes the pipeline
/// consumed, plus the two tool identities whose drift silently changes the answer
/// and the requested period (slack/fmax are functions of it). All strings — no floats in
/// key material.
///
/// `oracle_data` is the part's oracle data (`oracle_data_identity`) for any part other
/// than the xc7a50t, whose data is baked into the STA image. Absent, the field is omitted,
/// so xc7a50t keys stay byte-identical.
pub fn oracle_action_key(
    target: &Value,
    artifact_shas: &Map<String, Value>,
    rapidwright_jar_sha256: &str,
    vivado_version: &str,
    period_ns: &str,
    oracle_data: Option<&Value>,
) -> String {
    let mut k = json!({
        "schema": 1,
        "target": target,
        "artifact_shas": artifact_shas,
        "rapidwright_jar_sha256": rapidwright_jar_sha256,
        "vivado_version": vivado_version,
        "period_ns": period_ns,
    });
    if let Some(od) = oracle_data {
        k["oracle_data"] = od.clone();
    }
    spec::canonical_hash(&k)
}

/// The key material of an oracle-data package (shortshift's `Dockerfile.oracle-data`):
/// `{part, conn_db_sha256, rapidwright_device_sha256}`, with both files hashed here and
/// checked against the package's `identity.json` (a mismatch is a hard error, never a
/// silent key).
pub fn oracle_data_identity(dir: &Path) -> Result<Value, String> {
    let path = dir.join("identity.json");
    let ident: Value = serde_json::from_slice(
        &std::fs::read(&path).map_err(|e| format!("oracle data {}: {e}", path.display()))?,
    )
    .map_err(|e| format!("bad {}: {e}", path.display()))?;
    let field = |k: &str| {
        ident
            .get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{} has no {k}", path.display()))
    };
    let mut out = json!({"part": field("part")?});
    for (file, sha) in [
        ("conn_db", "conn_db_sha256"),
        ("rapidwright_device", "rapidwright_device_sha256"),
    ] {
        let f = dir.join(field(file)?);
        let got = spec::sha256_file(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        if got != field(sha)? {
            return Err(format!(
                "oracle data {}: sha256 {got} != identity.json's {}",
                f.display(),
                field(sha)?
            ));
        }
        out[sha] = json!(got);
    }
    Ok(out)
}

/// Inputs resolved once per invocation by the CLI (CLI flags > sstore.toml [oracle] >
/// repo defaults).
pub struct OracleEnv {
    pub cwd: PathBuf,
    /// the resolved store root (CLI/--store > [store].root > <cwd>/.sstore).
    pub store_root: PathBuf,
    /// the runner script: argv = [runner, example, period]; contract = run_sta.sh's
    /// (exit 0 + writes build/opensstore-bind/<example>_slack.json; exit 2/3 =
    /// reconstruction failure, 4 = Vivado stage failure).
    pub runner: PathBuf,
    /// the RapidWright bridge jar the runner will use — PINNED 2022.2.1; its sha is key
    /// material. Missing file = hard error (never a silent key omission).
    pub rapidwright_jar: PathBuf,
    /// declared Vivado version string (key material). The runner's log is the ground truth;
    /// the record stores this declared value — a wrong declaration is a wrong key, so it is
    /// a REQUIRED, explicit input rather than a probed default.
    pub vivado_version: String,
    /// [oracle].vivado_bin — exported to the runner as VIVADO_BIN when set.
    pub vivado_bin: Option<PathBuf>,
    /// [oracle].host — where the oracle may run (the Vivado host); a
    /// mismatching hostname refuses loudly BEFORE spending container/Vivado time.
    pub host_pin: Option<String>,
    pub period_ns: String,
    /// an oracle-data package for a part other than the xc7a50t (`--oracle-data`); its
    /// identity joins the key, and the runner gets it as STA_ORACLE_DATA.
    pub oracle_data: Option<PathBuf>,
}

impl OracleEnv {
    pub fn example(&self) -> String {
        self.cwd
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// A NON-PACKAGE measured target: any nextpnr-produced FASM in a build dir (the mono
/// `build/opensstore` slot, an openxc7 `build/openxc7` slot, …). The reading keys on the
/// artifact sha directly — there is no store package to attribute it to, so there is no
/// sidecar; the caller (the shortshift vault) owns linking the reading to its build.
pub struct ArtifactTarget {
    /// build dir relative to the example (e.g. "build/opensstore").
    pub dir: String,
    /// FASM file name inside `dir` (e.g. "top.fasm").
    pub fasm: String,
    /// the design top the reconstruction is driven with (run_sta.sh STA_TOP).
    pub top: String,
    /// output-file naming prefix inside `dir` (run_sta.sh STA_PREFIX; e.g. "mono").
    pub prefix: String,
}

/// Run (or HIT) the oracle. Default target = the LIVE bind slot, attributed to its
/// published bind package (sidecar appended there). With `artifact`, measure a bare
/// nextpnr FASM instead (no package, no sidecar). Returns exit code.
pub fn run_oracle(
    env: &OracleEnv,
    print_key: bool,
    force: bool,
    artifact: Option<&ArtifactTarget>,
) -> Result<i32, String> {
    let store_root = env.store_root.clone();
    // Per-target measured bundle: (dir, fasm name, target id, artifact shas, sidecar
    // package dir, extra runner env, output-file prefix, human label).
    let (dir, fasm_name, target, artifact_shas, sidecar_pkg, runner_envs, prefix, label);
    match artifact {
        Some(a) => {
            let fasm_path = format!("{}/{}", a.dir, a.fasm);
            let sha = spec::sha256_file(Path::new(&fasm_path))
                .map_err(|e| format!("artifact {fasm_path} unreadable — build it first: {e}"))?;
            let mut shas = Map::new();
            shas.insert(a.fasm.clone(), Value::String(sha));
            // STA_DIR is relative under build/ in run_sta.sh's contract
            let sta_dir = a.dir.strip_prefix("build/").ok_or_else(|| {
                format!(
                    "artifact dir {} must live under build/ (compiler zone)",
                    a.dir
                )
            })?;
            dir = a.dir.clone();
            fasm_name = a.fasm.clone();
            target = json!({"kind": "artifact", "top": a.top});
            artifact_shas = shas;
            sidecar_pkg = None;
            runner_envs = vec![
                ("STA_DIR".to_string(), sta_dir.to_string()),
                ("STA_FASM".to_string(), a.fasm.clone()),
                ("STA_TOP".to_string(), a.top.clone()),
                ("STA_PREFIX".to_string(), a.prefix.clone()),
            ];
            prefix = a.prefix.clone();
            label = format!("artifact {}/{}", a.dir, a.fasm);
        }
        None => {
            // ── identify the measured package: the live slot's bind_stats carries the
            // bind_action_key every solve records. The live slot is what the
            // runner measures, so its artifact bytes must MATCH the package's.
            let stats: Value =
                serde_json::from_slice(&std::fs::read(format!("{BIND}/bind_stats.json")).map_err(
                    |e| format!("no {BIND}/bind_stats.json — build the bind first: {e}"),
                )?)
                .map_err(|e| format!("bad bind_stats.json: {e}"))?;
            let bind_key = stats
                .get("bind_action_key")
                .and_then(|v| v.as_str())
                .ok_or("bind_stats.json has no bind_action_key (stale build? rebuild)")?
                .to_string();
            let pkg_dir = store_root.join("actions").join("bind").join(&bind_key);
            if !pkg_dir.join("manifest.json").is_file() {
                return Err(format!(
                    "bind package {}… not found under {} — the oracle measures PUBLISHED \
                     packages (rebuild so the bind publishes)",
                    &bind_key[..16],
                    pkg_dir.display()
                ));
            }
            let man: Value = serde_json::from_slice(
                &std::fs::read(pkg_dir.join("manifest.json")).map_err(|e| e.to_string())?,
            )
            .map_err(|e| format!("bad bind package manifest: {e}"))?;

            // the artifact members the STA pipeline consumes: bind.fasm (the P&R being
            // timed) and bind_top.v (the top-module name the reconstruction is driven with)
            let mut shas = Map::new();
            for name in ["bind.fasm", "bind_top.v"] {
                let want = man["members"]
                    .get(name)
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("bind package manifest missing member {name}"))?;
                let live = spec::sha256_file(Path::new(&format!("{BIND}/{name}")))
                    .map_err(|e| format!("live {BIND}/{name} unreadable: {e}"))?;
                if live != want {
                    return Err(format!(
                        "live {BIND}/{name} diverged from bind package {}… (live {} != pkg {}) — \
                         rebuild or FROM_CACHE-materialize before running the oracle",
                        &bind_key[..16],
                        &live[..16],
                        &want[..16]
                    ));
                }
                shas.insert(name.into(), Value::String(live));
            }
            dir = BIND.to_string();
            fasm_name = "bind.fasm".to_string();
            target = json!({"kind": "bind", "bind_action_key": bind_key});
            artifact_shas = shas;
            sidecar_pkg = Some(pkg_dir);
            // the measured package's own top drives the reconstruction; the runner's
            // Makefile-scrape fallback must never be reached from here.
            let top = stats
                .get("top")
                .and_then(|v| v.as_str())
                .ok_or("bind_stats.json has no top (stale build? rebuild)")?
                .to_string();
            runner_envs = vec![("STA_TOP".to_string(), top)];
            prefix = "bind".to_string();
            label = format!("bind package {}…", &bind_key[..16]);
        }
    }

    let _ = &prefix; // used by the members list below
                     // ── tool identities (key material; missing = hard error, never a silent omission).
    if !env.rapidwright_jar.is_file() {
        return Err(format!(
            "RapidWright jar {} not found — the bridge sha is key material (pin 2022.2.1, \
            : ≥2024 silently drops ALL routing). Point --rapidwright-jar at the \
             pinned jar (tools/vivado_sta/rapidwright-new.jar on the Vivado host).",
            env.rapidwright_jar.display()
        ));
    }
    let jar_sha = spec::sha256_file(&env.rapidwright_jar).map_err(|e| e.to_string())?;
    let oracle_data = env
        .oracle_data
        .as_deref()
        .map(oracle_data_identity)
        .transpose()?;

    let key = oracle_action_key(
        &target,
        &artifact_shas,
        &jar_sha,
        &env.vivado_version,
        &env.period_ns,
        oracle_data.as_ref(),
    );

    if print_key {
        let mut shown = json!({
            "oracle_action_key": key,
            "target": target,
            "artifact_shas": artifact_shas,
            "rapidwright_jar_sha256": jar_sha,
            "vivado_version": env.vivado_version,
            "period_ns": env.period_ns,
        });
        if let Some(od) = &oracle_data {
            shown["oracle_data"] = od.clone();
        }
        println!("{}", serde_json::to_string_pretty(&shown).unwrap());
        return Ok(0);
    }

    // ── HIT: the memoized record (unless --force re-measures, e.g. after a fasm2bels
    // image fix — the image id is recorded but deliberately unkeyed).
    let action_dir = store_root.join("actions").join("oracle").join(&key);
    if action_dir.join("oracle.json").is_file() && !force {
        let rec: Value = serde_json::from_slice(
            &std::fs::read(action_dir.join("oracle.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("bad cached oracle.json: {e}"))?;
        println!(
            "[sstore oracle] HIT {}… class={} fmax={} (measured {} on {})",
            &key[..16],
            rec["fidelity_class"].as_str().unwrap_or("?"),
            rec["clocks"][0]["fmax_mhz"],
            rec["date"].as_str().unwrap_or("?"),
            rec["hostname"].as_str().unwrap_or("?"),
        );
        // sidecar may be missing if the package predates the record (or was re-published)
        if let Some(pkg) = &sidecar_pkg {
            append_sidecar(pkg, &rec)?;
        }
        return Ok(0);
    }

    // ── host pin ([oracle].host, sstore.toml): the pipeline needs the host with Vivado —
    // refuse loudly BEFORE spending container/Vivado time elsewhere.
    if let Some(want) = &env.host_pin {
        let here = hostname().as_str().unwrap_or("?").to_string();
        if &here != want {
            return Err(format!(
                "oracle is pinned to host '{want}' (sstore.toml [oracle].host) but this is \
                 '{here}' — run `sstore oracle` there (Vivado lives on it), or ship the bind \
                 package over and run against the same store"
            ));
        }
    }

    // ── MISS: run the pipeline. The runner owns containers + Vivado; we judge
    // by exit status and read its slack JSON.
    let example = env.example();
    println!(
        "[sstore oracle] MISS {}… -> runner {} {} {}",
        &key[..16],
        env.runner.display(),
        example,
        env.period_ns
    );
    let mut envs: Vec<(String, String)> = runner_envs.clone();
    if let Some(od) = &env.oracle_data {
        // run_sta.sh takes the part and its files from the package
        let abs = std::fs::canonicalize(od).map_err(|e| format!("{}: {e}", od.display()))?;
        envs.push(("STA_ORACLE_DATA".into(), abs.to_string_lossy().into_owned()));
    }
    if let Some(vb) = &env.vivado_bin {
        // [oracle].vivado_bin rides into the runner as VIVADO_BIN (run_sta.sh's knob)
        envs.push(("VIVADO_BIN".into(), vb.to_string_lossy().into_owned()));
    }
    let rc = match runner::Cmd::new("bash")
        .args([
            env.runner.to_string_lossy().into_owned(),
            example.clone(),
            env.period_ns.clone(),
        ])
        .envs(&envs)
        .run_streamed()
    {
        Ok((true, _)) => 0,
        Ok((false, code)) => code.unwrap_or(1),
        Err(e) => return Err(format!("cannot spawn oracle runner: {e}")),
    };

    let now_date = date_utc();
    let host = hostname();
    if rc != 0 {
        // run_sta.sh exit codes: 2 = fasm2bels, 3 = RapidWright — DETERMINISTIC
        // reconstruction failures (dialect-gap class) → memoize an honest
        // cpu-blocked record (fmax null). 4 = the Vivado stage (license/crash — possibly
        // transient) → NOT memoized; a rerun must be possible without --force.
        if rc == 2 || rc == 3 {
            let stage = if rc == 2 { "fasm2bels" } else { "rapidwright" };
            let rec = record(
                &key,
                &target,
                &artifact_shas,
                &jar_sha,
                oracle_data.as_ref(),
                env,
                CLASS_CPU_BLOCKED,
                &[format!(
                    "{stage} stage failed (rc={rc}): reconstruction blocked for this design class"
                )],
                None,
                &now_date,
                &host,
            );
            publish_oracle_package(&store_root, &key, &rec, &[])?;
            if let Some(pkg) = &sidecar_pkg {
                append_sidecar(pkg, &rec)?;
            }
            println!(
                "[sstore oracle] class={CLASS_CPU_BLOCKED} (rc={rc}, {stage}) — recorded, NO fmax"
            );
            return Ok(0);
        }
        return Err(format!(
            "oracle runner failed at the Vivado stage (rc={rc}) — class would be \
             '{CLASS_FAILED}'; transient failures are NOT memoized, rerun when Vivado is \
             healthy (see {dir}/vivado_sta.log)"
        ));
    }

    // slack JSON (report_inter_dcp_sta.tcl): {"setup_slack_ns":…, "hold_slack_ns":…, "clk_period_ns":…}
    let slack_path = format!("{dir}/{example}_slack.json");
    let slack: Value = serde_json::from_slice(
        &std::fs::read(&slack_path)
            .map_err(|e| format!("runner exited 0 but {slack_path} missing: {e}"))?,
    )
    .map_err(|e| format!("bad {slack_path}: {e}"))?;
    let setup = slack["setup_slack_ns"]
        .as_f64()
        .ok_or("slack.json missing setup_slack_ns")?;
    let hold = slack["hold_slack_ns"].as_f64();
    let period: f64 = env
        .period_ns
        .parse()
        .map_err(|e| format!("bad period {}: {e}", env.period_ns))?;
    // fmax ≈ 1/(period − setup_slack); slack > period would be nonsense — guard it.
    let denom = period - setup;
    let fmax = if denom > 0.0 {
        Some(1000.0 / denom)
    } else {
        None
    };

    let fasm = std::fs::read_to_string(format!("{dir}/{fasm_name}")).unwrap_or_default();
    let (class, basis) = classify_success(&fasm);

    let mut rec = record(
        &key,
        &target,
        &artifact_shas,
        &jar_sha,
        oracle_data.as_ref(),
        env,
        class,
        &basis,
        Some((setup, hold, fmax)),
        &now_date,
        &host,
    );
    // fasm2bels image id: recorded, deliberately NOT keyed — a bad image becomes a
    // purgeable query, and --force re-measures after a fix.
    if let Some(id) = runner::docker_image_id("opensstore-fasm2bels:bookworm") {
        rec["fasm2bels_image_id"] = json!(id);
    }

    // the STA evidence the run produced — only what actually exists rides the package
    let members: Vec<(String, String)> = [
        ("slack.json", slack_path.clone()),
        ("sta_summary.rpt", format!("{dir}/{example}_summary.rpt")),
        ("vivado_sta.log", format!("{dir}/vivado_sta.log")),
        ("bind_inter.dcp", format!("{dir}/{prefix}_inter.dcp")),
    ]
    .into_iter()
    .filter(|(_, src)| Path::new(src).is_file())
    .map(|(name, src)| (name.to_string(), src))
    .collect();
    publish_oracle_package(&store_root, &key, &rec, &members)?;
    if let Some(pkg) = &sidecar_pkg {
        append_sidecar(pkg, &rec)?;
    }
    println!(
        "[sstore oracle] DONE {}… class={class} fmax={:?} MHz (setup {setup} ns @ {period} ns) — {}",
        &key[..16],
        fmax,
        match &sidecar_pkg {
            Some(_) => format!("sidecar appended to {label}"),
            None => format!("recorded for {label} (no package sidecar — vault-linked)"),
        }
    );
    Ok(0)
}

/// The oracle record — sidecar and package `oracle.json` share this exact shape. A record
/// with no fidelity_class is unrepresentable (the tier IS part of the number).
#[allow(clippy::too_many_arguments)]
fn record(
    key: &str,
    target: &Value,
    artifact_shas: &Map<String, Value>,
    jar_sha: &str,
    oracle_data: Option<&Value>,
    env: &OracleEnv,
    class: &str,
    basis: &[String],
    slacks: Option<(f64, Option<f64>, Option<f64>)>, // (setup, hold, fmax)
    date: &str,
    host: &Value,
) -> Value {
    // per-clock table (the interchange STA defines ONE clock at the BUFG output;
    // the table shape is future-proof for multi-clock designs).
    let clocks = match slacks {
        Some((setup, hold, fmax)) => json!([{
            "name": "clk",
            "period_ns": env.period_ns,
            "setup_slack_ns": setup,
            "hold_slack_ns": hold,
            "fmax_mhz": fmax.map(|f| (f * 100.0).round() / 100.0),
        }]),
        None => json!([{
            "name": "clk", "period_ns": env.period_ns,
            "setup_slack_ns": Value::Null, "hold_slack_ns": Value::Null,
            "fmax_mhz": Value::Null,
        }]),
    };
    let mut rec = json!({
        "schema": 1,
        "oracle_action_key": key,
        "target": target,
        "artifact_shas": artifact_shas,
        "rapidwright_jar_sha256": jar_sha,
        "vivado_version": env.vivado_version,
        "runner": env.runner.to_string_lossy(),
        "clocks": clocks,
        "fidelity_class": class,
        "fidelity_basis": basis,
        "date": date,
        "hostname": host,
        "sstore_version": env!("CARGO_PKG_VERSION"),
    });
    if let Some(od) = oracle_data {
        rec["oracle_data"] = od.clone();
    }
    rec
}

/// Publish the oracle package atomically under `.sstore/actions/oracle/<key>/`.
fn publish_oracle_package(
    store_root: &Path,
    key: &str,
    rec: &Value,
    members: &[(String, String)],
) -> Result<PathBuf, String> {
    let ns = store_root.join("actions").join("oracle");
    if ns.join(key).is_dir() {
        // --force re-measure of the same key: same inputs ⇒ same answer by doctrine, but
        // the re-run's evidence replaces the old (the record carries the new date/host).
        let _ = std::fs::remove_dir_all(ns.join(key));
    }
    let mut sources: Vec<(String, crate::store::MemberSource)> = members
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
    // the record is ALSO a manifested member (unlike a gen impl's impl.json): the oracle
    // package's integrity covers its own verdict bytes.
    sources.push((
        "oracle.json".into(),
        crate::store::MemberSource::Bytes(serde_json::to_vec_pretty(rec).unwrap()),
    ));
    let mut extra = Map::new();
    extra.insert("oracle_action_key".into(), json!(key));
    crate::store::publish_package(store_root, &ns, key, &sources, extra, &[], "oracle package")
        .map(|(dir, _)| dir)
}

/// APPEND-ONLY sidecar write-back: `oracle.json` in the measured package/impl dir is a
/// JSON ARRAY of oracle records. Existing entries are never rewritten; an identical
/// record is skipped (idempotent). impl.json / manifest.json
/// are untouched — the sidecar deliberately lives OUTSIDE the member manifest so integrity
/// verification and materialization ignore it (obit bytes stay round-trip-identical).
pub fn append_sidecar(measured_dir: &Path, rec: &Value) -> Result<(), String> {
    let path = measured_dir.join("oracle.json");
    let mut arr: Vec<Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("existing sidecar {} is not valid JSON: {e}", path.display()))?,
        Err(_) => Vec::new(),
    };
    // Dedup on the WHOLE record, not the key alone: a HIT replaying the memoized record
    // is identical and skips, but a --force re-measure under the same key (e.g. after a
    // fasm2bels fix turned cpu-blocked into a real reading) DIFFERS and must append, or a
    // stale failure entry would shadow the superseding record.
    if arr.iter().any(|r| r == rec) {
        return Ok(()); // already recorded — append-only means no rewrite, not duplicates
    }
    arr.push(rec.clone());
    let tmp = measured_dir.join(".oracle.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Array(arr)).unwrap())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

fn date_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    date_utc_from(secs)
}

/// days since epoch → ISO date (no chrono dep; leap-year exact). Shared with hil.rs.
pub fn date_utc_from(secs: u64) -> String {
    let days = secs / 86400;
    let mut y = 1970i64;
    let mut d = days as i64;
    loop {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if d < len {
            break;
        }
        d -= len;
        y += 1;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0;
    while d >= months[m] {
        d -= months[m];
        m += 1;
    }
    format!("{y:04}-{:02}-{:02}", m + 1, d + 1)
}

fn hostname() -> Value {
    json!(runner::hostname())
}

#[cfg(test)]
#[path = "../tests/pipeline_oracle_tests.rs"]
mod tests;
