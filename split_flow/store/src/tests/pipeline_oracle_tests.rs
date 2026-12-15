//! Unit tests for `pipeline_oracle.rs`.

use super::*;

fn shas(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect()
}

#[test]
fn oracle_key_is_sensitive_to_every_input() {
    let t = json!({"kind": "bind", "bind_action_key": "B"});
    let a = shas(&[("bind.fasm", "f1"), ("bind_top.v", "t1")]);
    let base = oracle_action_key(&t, &a, "jar", "2025.2", "10.0", None);
    // target identity
    let t2 = json!({"kind": "bind", "bind_action_key": "OTHER"});
    assert_ne!(
        base,
        oracle_action_key(&t2, &a, "jar", "2025.2", "10.0", None)
    );
    // a consumed artifact's bytes
    let a2 = shas(&[("bind.fasm", "OTHER"), ("bind_top.v", "t1")]);
    assert_ne!(
        base,
        oracle_action_key(&t, &a2, "jar", "2025.2", "10.0", None)
    );
    // RapidWright bridge (silent-routing-drop class)
    assert_ne!(
        base,
        oracle_action_key(&t, &a, "OTHER", "2025.2", "10.0", None)
    );
    // Vivado version
    assert_ne!(
        base,
        oracle_action_key(&t, &a, "jar", "OTHER", "10.0", None)
    );
    // requested period (slack/fmax are functions of it)
    assert_ne!(
        base,
        oracle_action_key(&t, &a, "jar", "2025.2", "12.0", None)
    );
}

#[test]
fn oracle_data_joins_the_key_only_when_present() {
    let t = json!({"kind": "artifact", "top": "top"});
    let a = shas(&[("top.fasm", "f1")]);
    // without oracle data the key is the pre-part key, byte for byte (xc7a50t readings
    // keep their keys)
    let legacy = spec::canonical_hash(&json!({
        "schema": 1, "target": t, "artifact_shas": a, "rapidwright_jar_sha256": "jar",
        "vivado_version": "2025.2", "period_ns": "10.0",
    }));
    assert_eq!(
        oracle_action_key(&t, &a, "jar", "2025.2", "10.0", None),
        legacy
    );
    let od = json!({"part": "xc7a100tcsg324-1", "conn_db_sha256": "c",
                    "rapidwright_device_sha256": "r"});
    let k = oracle_action_key(&t, &a, "jar", "2025.2", "10.0", Some(&od));
    assert_ne!(k, legacy);
    for (field, v) in [
        ("part", "xc7a100tcsg324-2"),
        ("conn_db_sha256", "x"),
        ("rapidwright_device_sha256", "x"),
    ] {
        let mut o = od.clone();
        o[field] = json!(v);
        assert_ne!(
            k,
            oracle_action_key(&t, &a, "jar", "2025.2", "10.0", Some(&o)),
            "{field}"
        );
    }
}

#[test]
fn oracle_data_identity_hashes_and_checks_the_files() {
    let td = std::env::temp_dir().join(format!("sstore-oracle-od-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    std::fs::create_dir_all(td.join("rapidwright")).unwrap();
    std::fs::write(td.join("conn.db"), b"conn").unwrap();
    std::fs::write(td.join("rapidwright/xc7a100t_db.dat"), b"rw").unwrap();
    let c = spec::sha256_file(&td.join("conn.db")).unwrap();
    let r = spec::sha256_file(&td.join("rapidwright/xc7a100t_db.dat")).unwrap();
    let ident = |csha: &str| {
        json!({
            "schema": 1, "part": "xc7a100tcsg324-1", "family": "artix7", "die": "xc7a100t",
            "conn_db": "conn.db", "conn_db_sha256": csha,
            "rapidwright_device": "rapidwright/xc7a100t_db.dat", "rapidwright_device_sha256": r,
            "sta_image_id": "sha256:x",
        })
    };
    std::fs::write(td.join("identity.json"), ident(&c).to_string()).unwrap();
    assert_eq!(
        oracle_data_identity(&td).unwrap(),
        json!({"part": "xc7a100tcsg324-1", "conn_db_sha256": c, "rapidwright_device_sha256": r})
    );
    std::fs::write(td.join("identity.json"), ident("stale").to_string()).unwrap();
    assert!(oracle_data_identity(&td).unwrap_err().contains("conn.db"));
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn classify_matches_docs148_tiers() {
    let (c, basis) = classify_success("TILE.SLICEL_X0.ALUT.INIT[63:0]=1\nTILE.CARRY4\n");
    assert_eq!(c, CLASS_LUT_FAITHFUL);
    assert!(!basis.is_empty(), "the class must carry its basis");
    let (c, basis) = classify_success("X.RAMB36_Y0.INIT_A=0\n");
    assert_eq!(c, CLASS_OTTER_SOUND);
    assert!(basis[0].starts_with("bram"));
    let (c, _) = classify_success("T.DSP48_Y0.AREG_0\n");
    assert_eq!(c, CLASS_OTTER_SOUND);
    let (c, basis) = classify_success("T.SLICEM_X0.ALUT.RAM 1\n");
    assert_eq!(c, CLASS_OTTER_SOUND);
    assert!(basis[0].starts_with("lutram"));
}

#[test]
fn sidecar_append_is_idempotent_and_never_rewrites() {
    let td = std::env::temp_dir().join(format!("sstore-oracle-sc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    std::fs::create_dir_all(&td).unwrap();
    // the measured package's existing files must be untouched by the write-back
    std::fs::write(td.join("impl.json"), b"{\"orig\":1}").unwrap();
    let r1 = json!({"oracle_action_key": "k1", "fidelity_class": "lut-faithful"});
    let r2 = json!({"oracle_action_key": "k2", "fidelity_class": "otter-sound"});
    append_sidecar(&td, &r1).unwrap();
    append_sidecar(&td, &r1).unwrap(); // idempotent — no duplicate
    append_sidecar(&td, &r2).unwrap(); // append-only — k1 preserved
    let arr: Vec<Value> =
        serde_json::from_slice(&std::fs::read(td.join("oracle.json")).unwrap()).unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["oracle_action_key"], json!("k1"));
    assert_eq!(arr[1]["oracle_action_key"], json!("k2"));
    assert_eq!(
        std::fs::read(td.join("impl.json")).unwrap(),
        b"{\"orig\":1}",
        "originals never rewritten"
    );
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn every_record_carries_a_fidelity_class() {
    // the record constructor makes a class-less record unrepresentable; pin the shape.
    let env = OracleEnv {
        cwd: PathBuf::from("/r/examples/x"),
        store_root: PathBuf::from("/r/examples/x/.sstore"),
        runner: PathBuf::from("/r/tools/vivado_sta/run_sta.sh"),
        rapidwright_jar: PathBuf::from("/r/rw.jar"),
        vivado_version: "2025.2".into(),
        vivado_bin: None,
        host_pin: None,
        period_ns: "10.0".into(),
        oracle_data: None,
    };
    let rec = record(
        "k",
        &json!({"kind": "bind", "bind_action_key": "b"}),
        &Map::new(),
        "jar",
        None,
        &env,
        CLASS_OTTER_SOUND,
        &["dsp: X".into()],
        Some((1.5, Some(0.1), Some(117.65))),
        "2026-07-11",
        &json!("host-a"),
    );
    assert_eq!(rec["fidelity_class"], json!("otter-sound"));
    assert_eq!(rec["clocks"][0]["fmax_mhz"], json!(117.65));
    assert!(rec["fidelity_basis"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false));
    // a blocked record has the class AND a null fmax — never a bare number either way
    let rec = record(
        "k",
        &json!({}),
        &Map::new(),
        "jar",
        None,
        &env,
        CLASS_CPU_BLOCKED,
        &["fasm2bels rc=2".into()],
        None,
        "2026-07-11",
        &json!("host-a"),
    );
    assert_eq!(rec["fidelity_class"], json!("cpu-blocked"));
    assert_eq!(rec["clocks"][0]["fmax_mhz"], Value::Null);
}

// ── run_oracle end-to-end with a MOCK runner ────────────────────────────────────────────────
// These drive the HOST-AGNOSTIC layer (no Vivado needed) with a runner
// honoring run_sta.sh's exit-code/output contract. The mock writes into a throwaway fixture
// store only, and its path lands in every record's `runner` field, so a mocked record is
// visibly non-default. run_oracle reads the live bind slot via RELATIVE paths, so
// these tests serialize on a cwd lock and chdir into the fixture.

static CWD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Chdir {
    prev: PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Chdir {
    fn into(dir: &Path) -> Chdir {
        let guard = CWD_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir).unwrap();
        Chdir {
            prev,
            _guard: guard,
        }
    }
}

impl Drop for Chdir {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev);
    }
}

fn sha_file(p: &Path) -> String {
    crate::spec::sha256_file(p).unwrap()
}

const BIND_KEY_C: char = 'b';

/// The live bind slot + its published package (live == package bytes) + a fake pinned jar.
fn oracle_fixture(tag: &str, fasm: &str) -> (PathBuf, String) {
    let key = BIND_KEY_C.to_string().repeat(64);
    let d = std::env::temp_dir().join(format!("sstore-oracle-e2e-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let bind = d.join("build/opensstore-bind");
    std::fs::create_dir_all(&bind).unwrap();
    std::fs::write(bind.join("bind.fasm"), fasm).unwrap();
    std::fs::write(bind.join("bind_top.v"), "module fixture_top(); endmodule\n").unwrap();
    std::fs::write(
        bind.join("bind_stats.json"),
        serde_json::to_vec(&json!({"bind_action_key": key, "top": "fixture_top"})).unwrap(),
    )
    .unwrap();
    let pkg = d.join(".sstore/actions/bind").join(&key);
    std::fs::create_dir_all(&pkg).unwrap();
    let mut members = Map::new();
    for name in ["bind.fasm", "bind_top.v"] {
        std::fs::copy(bind.join(name), pkg.join(name)).unwrap();
        members.insert(name.into(), json!(sha_file(&pkg.join(name))));
    }
    std::fs::write(
        pkg.join("manifest.json"),
        serde_json::to_vec(&json!({"bind_action_key": key, "members": members})).unwrap(),
    )
    .unwrap();
    // must never be rewritten by the sidecar append
    std::fs::write(pkg.join("impl-era-file.json"), "{\"orig\": true}").unwrap();
    std::fs::write(d.join("rw.jar"), b"fake-rapidwright-2022.2.1").unwrap();
    (d, key)
}

/// A runner honoring run_sta.sh's contract: `mode` "ok" writes <ex>_slack.json (setup 2.0
/// ⇒ fmax 1000/(10-2) = 125 MHz) and exits 0; a numeric mode just exits with that code.
fn mock_runner(d: &Path, name: &str, mode: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let r = d.join(name);
    let body = if mode == "ok" {
        "#!/usr/bin/env bash\nEX=\"$1\"; PERIOD=\"$2\"\nD=build/opensstore-bind\n\
         echo '{\"setup_slack_ns\": 2.0, \"hold_slack_ns\": 0.1, \"clk_period_ns\": '\"$PERIOD\"'}' > \"$D/${EX}_slack.json\"\n\
         echo 'mock summary' > \"$D/${EX}_summary.rpt\"\necho 'mock vivado log' > \"$D/vivado_sta.log\"\nexit 0\n"
            .to_string()
    } else {
        format!("#!/usr/bin/env bash\nexit {mode}\n")
    };
    std::fs::write(&r, body).unwrap();
    let mut perm = std::fs::metadata(&r).unwrap().permissions();
    perm.set_mode(perm.mode() | 0o111);
    std::fs::set_permissions(&r, perm).unwrap();
    r
}

fn oracle_env(d: &Path, runner: &Path) -> OracleEnv {
    OracleEnv {
        cwd: d.to_path_buf(),
        store_root: d.join(".sstore"),
        runner: runner.to_path_buf(),
        rapidwright_jar: d.join("rw.jar"),
        vivado_version: "2025.2".into(),
        vivado_bin: None,
        host_pin: None,
        period_ns: "10".into(),
        oracle_data: None,
    }
}

#[test]
fn mocked_run_publishes_package_and_sidecar_then_hits() {
    let (d, key) = oracle_fixture("run", "TILE.SLICEL_X0.ALUT.INIT[63:0]=1\n");
    let _cwd = Chdir::into(&d);
    let runner = mock_runner(&d, "mock_ok.sh", "ok");
    assert_eq!(
        run_oracle(&oracle_env(&d, &runner), false, false, None).unwrap(),
        0
    );
    // exactly one oracle package, record carries class + fmax + the visible mock runner
    let pkgs: Vec<_> = std::fs::read_dir(d.join(".sstore/actions/oracle"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(pkgs.len(), 1);
    let rec: Value =
        serde_json::from_slice(&std::fs::read(pkgs[0].join("oracle.json")).unwrap()).unwrap();
    assert_eq!(rec["fidelity_class"], json!("lut-faithful"));
    assert!((rec["clocks"][0]["fmax_mhz"].as_f64().unwrap() - 125.0).abs() < 0.01);
    assert!(rec["runner"].as_str().unwrap().ends_with("mock_ok.sh"));
    assert_eq!(
        rec["rapidwright_jar_sha256"],
        json!(sha_file(&d.join("rw.jar")))
    );
    let man: Value =
        serde_json::from_slice(&std::fs::read(pkgs[0].join("manifest.json")).unwrap()).unwrap();
    assert!(man["members"].get("slack.json").is_some());
    assert!(man["members"].get("oracle.json").is_some());
    // sidecar appended to the measured bind package; impl-era files untouched
    let pkg = d.join(".sstore/actions/bind").join(&key);
    let side: Vec<Value> =
        serde_json::from_slice(&std::fs::read(pkg.join("oracle.json")).unwrap()).unwrap();
    assert_eq!(side.len(), 1);
    assert_eq!(side[0]["oracle_action_key"], rec["oracle_action_key"]);
    assert_eq!(
        std::fs::read(pkg.join("impl-era-file.json")).unwrap(),
        b"{\"orig\": true}"
    );
    // second run: HIT — a would-fail runner is never invoked, sidecar not duplicated
    let runner2 = mock_runner(&d, "mock_fail.sh", "4");
    assert_eq!(
        run_oracle(&oracle_env(&d, &runner2), false, false, None).unwrap(),
        0
    );
    let side: Vec<Value> =
        serde_json::from_slice(&std::fs::read(pkg.join("oracle.json")).unwrap()).unwrap();
    assert_eq!(side.len(), 1, "HIT must not duplicate the sidecar entry");
}

#[test]
fn reconstruction_failure_memoizes_cpu_blocked_vivado_failure_does_not() {
    // rc=2 (fasm2bels): DETERMINISTIC reconstruction failure — memoize an honest
    // cpu-blocked record with NO number
    let (d, key) = oracle_fixture("rc2", "TILE.SLICEL_X0.ALUT.INIT[63:0]=1\n");
    {
        let _cwd = Chdir::into(&d);
        let runner = mock_runner(&d, "mock_rc2.sh", "2");
        assert_eq!(
            run_oracle(&oracle_env(&d, &runner), false, false, None).unwrap(),
            0
        );
        let pkgs: Vec<_> = std::fs::read_dir(d.join(".sstore/actions/oracle"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(pkgs.len(), 1);
        let rec: Value =
            serde_json::from_slice(&std::fs::read(pkgs[0].join("oracle.json")).unwrap()).unwrap();
        assert_eq!(rec["fidelity_class"], json!("cpu-blocked"));
        assert_eq!(rec["clocks"][0]["fmax_mhz"], Value::Null);
        let side: Vec<Value> = serde_json::from_slice(
            &std::fs::read(
                d.join(".sstore/actions/bind")
                    .join(&key)
                    .join("oracle.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(side[0]["fidelity_class"], json!("cpu-blocked"));
    }
    // rc=4 (Vivado stage, possibly transient): NOT memoized — hard error, no package
    let (d, _key) = oracle_fixture("rc4", "TILE.SLICEL_X0.ALUT.INIT[63:0]=1\n");
    let _cwd = Chdir::into(&d);
    let runner = mock_runner(&d, "mock_rc4.sh", "4");
    let err = run_oracle(&oracle_env(&d, &runner), false, false, None).unwrap_err();
    assert!(err.contains("NOT memoized"), "{err}");
    let published = std::fs::read_dir(d.join(".sstore/actions/oracle"))
        .map(|rd| rd.count())
        .unwrap_or(0);
    assert_eq!(
        published, 0,
        "a transient Vivado failure must NOT be memoized"
    );
}

#[test]
fn live_slot_divergence_refuses() {
    let (d, _key) = oracle_fixture("diverge", "TILE.SLICEL_X0.ALUT.INIT[63:0]=1\n");
    let _cwd = Chdir::into(&d);
    std::fs::write(
        d.join("build/opensstore-bind/bind.fasm"),
        "TILE.DIVERGED 1\n",
    )
    .unwrap();
    let runner = mock_runner(&d, "mock_ok.sh", "ok");
    let err = run_oracle(&oracle_env(&d, &runner), false, false, None).unwrap_err();
    assert!(err.contains("diverged"), "{err}");
}

#[test]
fn host_pin_mismatch_refuses_loudly() {
    let (d, _key) = oracle_fixture("hostpin", "TILE.SLICEL_X0.ALUT.INIT[63:0]=1\n");
    let _cwd = Chdir::into(&d);
    let runner = mock_runner(&d, "mock_ok.sh", "ok");
    let mut env = oracle_env(&d, &runner);
    env.host_pin = Some("definitely-not-this-host".into());
    let err = run_oracle(&env, false, false, None).unwrap_err();
    assert!(err.contains("pinned to host"), "{err}");
    // refused BEFORE any run: nothing published, no sidecar
    assert!(!d.join(".sstore/actions/oracle").exists());
}
