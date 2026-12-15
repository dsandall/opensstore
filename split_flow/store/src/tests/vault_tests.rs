//! vault_tests — the adapter's env→option-point derivation and the records
//! `sstore vault point` returns.

use super::*;
use serde_json::json;

fn no_env(_: &str) -> Option<String> {
    None
}

fn env_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn point_from(pairs: &[(&str, &str)]) -> Result<OpensstoreOptions, String> {
    let set = env_of(pairs);
    bind_point(
        &Env {
            set: &set,
            process: &no_env,
        },
        None,
    )
}

#[test]
fn default_env_is_reuse_routing() {
    let o = point_from(&[]).unwrap();
    assert_eq!(o.canonical()["bind_style"], "routing-reuse");
}

#[test]
fn knob_env_maps_to_points_and_incoherence_errors() {
    let o = point_from(&[("SPLIT_BIND_REUSE_ROUTING", "0")]).unwrap();
    assert_eq!(o.canonical()["bind_style"], "placement-only");
    let o = point_from(&[
        ("SPLIT_BIND_REUSE_ROUTING", "1"),
        ("SPLIT_BIND_FUZZY_HOPS", "2"),
    ])
    .unwrap();
    assert_eq!(o.canonical()["bind_style"], "fuzzy-routing");
    assert_eq!(o.canonical()["breakaway"], "0.5"); // the table default
    let err = point_from(&[
        ("SPLIT_BIND_REUSE_ROUTING", "0"),
        ("SPLIT_BIND_FUZZY_HOPS", "2"),
    ])
    .unwrap_err();
    assert!(err.contains("incoherent"), "{err}");
}

#[test]
fn the_point_env_wins_over_the_process_env() {
    let set = env_of(&[("SPLIT_BIND_REUSE_ROUTING", "0")]);
    let process = |k: &str| (k == "SPLIT_BIND_REUSE_ROUTING").then(|| "1".to_string());
    let o = bind_point(
        &Env {
            set: &set,
            process: &process,
        },
        None,
    )
    .unwrap();
    assert_eq!(o.canonical()["bind_style"], "placement-only");
}

/// The collect points' environments are pinned: moving these is a deliberate dataset change.
#[test]
fn point_envs_are_byte_identical_to_the_pre_table_wiring() {
    let none = BTreeMap::new();
    let env = |label: &str| point_env(label, &none, &no_env).unwrap();
    assert_eq!(
        env("routing-reuse"),
        env_of(&[("SPLIT_BIND_REUSE_ROUTING", "1")])
    );
    assert_eq!(
        env("placement-only"),
        env_of(&[("SPLIT_BIND_REUSE_ROUTING", "0")])
    );
    assert_eq!(
        env("fuzzy-routing"),
        env_of(&[
            ("SPLIT_BIND_REUSE_ROUTING", "1"),
            ("SPLIT_BIND_FUZZY_HOPS", "2"),
            ("SPLIT_FUZZY_BREAKAWAY", "0.5"),
        ])
    );
    assert!(env("monolithic").is_empty());
    assert_eq!(
        env("mono-fp"),
        env_of(&[("SPLIT_BIND_CONFINE_REST", "interspersed")])
    );
    let fz = point_from(&[
        ("SPLIT_BIND_REUSE_ROUTING", "1"),
        ("SPLIT_BIND_FUZZY_HOPS", "2"),
        ("SPLIT_FUZZY_BREAKAWAY", "0.5"),
    ])
    .unwrap()
    .canonical();
    assert_eq!(
        (fz["num_hops"].as_str(), fz["breakaway"].as_str()),
        (Some("2"), Some("0.5"))
    );
}

#[test]
fn custom_knobs_ride_bind_points_only() {
    let knobs = env_of(&[("freq", "48")]);
    let e = point_env("routing-reuse", &knobs, &no_env).unwrap();
    assert_eq!(e.get("SPLIT_BIND_FREQ").map(String::as_str), Some("48"));
    assert!(point_env("monolithic", &knobs, &no_env)
        .unwrap_err()
        .contains("--only"));
    assert!(point_env("routing-reuse", &env_of(&[("bogus", "1")]), &no_env).is_err());
    assert!(point_env("cold-bind", &BTreeMap::new(), &no_env)
        .unwrap_err()
        .contains("valid"));
}

#[test]
fn engine_knob_echo_confirms_or_refuses() {
    let opts = OpensstoreOptions::from_flat(&env_of(&[
        ("mode", "bind-only"),
        ("bind_style", "routing-reuse"),
        ("knob.freq", "48"),
        ("knob.const_freeze", "1"),
    ]))
    .unwrap();
    let good = json!({"freq": "48", "const_freeze": true, "reuse_routing": true});
    verify_engine_knob_echo(&opts.mode, &good).unwrap();
    let overridden = json!({"freq": "48", "const_freeze": false});
    let err = verify_engine_knob_echo(&opts.mode, &overridden).unwrap_err();
    assert!(err.contains("const_freeze") && err.contains("lie"), "{err}");
    let err = verify_engine_knob_echo(&opts.mode, &Value::Null).unwrap_err();
    assert!(err.contains("absent"), "{err}");
    let stock = OpensstoreOptions::from_flat(&env_of(&[
        ("mode", "bind-only"),
        ("bind_style", "routing-reuse"),
    ]))
    .unwrap();
    verify_engine_knob_echo(&stock.mode, &Value::Null).unwrap();
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sstore-vault-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn image() -> Identity {
    Identity::Image {
        image_id: "sha256:img".into(),
        nextpnr_sha256: "np".into(),
        chipdb_sha256: "db".into(),
        engine: None,
    }
}

#[test]
fn mono_records_the_image_as_identity_and_its_fasm() {
    let p = scratch("mono");
    std::fs::create_dir_all(p.join("build/opensstore")).unwrap();
    std::fs::write(p.join("build/opensstore/top.fasm"), "x").unwrap();
    let knobs = BTreeMap::new();
    let mut req = PointRequest {
        flow: "mono",
        project: &p,
        top: "top",
        floorplan: None,
        fp_scope: None,
        point: Some("monolithic"),
        knobs: &knobs,
        attest: false,
        identity: image(),
    };
    let predicted = point(&req, &no_env).unwrap();
    assert_eq!(predicted.options, json!({"mode": "monolithic"}));
    assert_eq!(
        predicted.canonical_runtime_config(),
        json!({"toolchain": "opensstore", "nextpnr_mode": "container",
               "nextpnr_sha256": "in-image", "image_id": "sha256:img", "chipdb_sha256": "db"})
    );
    assert!(predicted.oracle.is_none());
    req.attest = true;
    let attested = point(&req, &no_env).unwrap();
    assert_eq!(attested.options, predicted.options);
    assert_eq!(
        attested.extra["fasm_sha256"],
        json!(svelab::sha256_bytes(b"x"))
    );
    assert_eq!(attested.oracle.unwrap().dir, "build/opensstore");
    assert_eq!(attested.evidence, ["build/opensstore/top_routed.json"]);
}

#[test]
fn a_named_point_must_build_with_its_own_flow() {
    let p = scratch("flow");
    let knobs = BTreeMap::new();
    let req = PointRequest {
        flow: "bind",
        project: &p,
        top: "top",
        floorplan: None,
        fp_scope: None,
        point: Some("monolithic"),
        knobs: &knobs,
        attest: false,
        identity: image(),
    };
    assert!(point(&req, &no_env).unwrap_err().contains("--flow mono"));
}

#[test]
fn a_named_bind_point_refuses_an_overriding_environment() {
    let opts = point_from(&[("SPLIT_BIND_FUZZY_HOPS", "2")]).unwrap();
    assert!(check_label(Some("routing-reuse"), &opts)
        .unwrap_err()
        .contains("overrides"));
    check_label(Some("fuzzy-routing"), &opts).unwrap();
}

#[test]
fn bind_attest_refuses_a_contradicting_bind_stats() {
    let p = scratch("bind");
    std::fs::create_dir_all(p.join("build/opensstore-bind")).unwrap();
    let stats = json!({
        "bind_mode": "placement-only",
        "bind_action_key": "k",
        "toolchain": {"nextpnr": {"mode": "host", "sha256": "np"},
                      "opensstore_image_id": "sha256:img", "chipdb_sha256": "db"},
        "floorplan": {"content_key": "fpkey", "path": "fp.json"},
    });
    std::fs::write(
        p.join("build/opensstore-bind/bind_stats.json"),
        serde_json::to_vec(&stats).unwrap(),
    )
    .unwrap();
    let knobs = BTreeMap::new();
    let mut req = PointRequest {
        flow: "bind",
        project: &p,
        top: "top",
        floorplan: None,
        fp_scope: None,
        point: Some("routing-reuse"),
        knobs: &knobs,
        attest: true,
        identity: image(),
    };
    assert!(point(&req, &no_env).unwrap_err().contains("lie"));
    req.point = Some("placement-only");
    let r = point(&req, &no_env).unwrap();
    assert_eq!(
        r.options,
        json!({"mode": "bind-only", "bind_style": "placement-only", "floorplan": "fpkey"})
    );
    assert_eq!(r.runtime_config["image_id"], json!("sha256:img"));
    assert_eq!(r.artifact_key.as_deref(), Some("k"));
    assert_eq!(r.oracle.unwrap().dir, ".sstore/actions/bind/k");
    assert_eq!(r.env, env_of(&[("SPLIT_BIND_REUSE_ROUTING", "0")]));
}

#[test]
fn a_himbaechel_image_names_its_engine_in_the_runtime_config() {
    let p = scratch("mono-hb");
    let knobs = BTreeMap::new();
    let req = PointRequest {
        flow: "mono",
        project: &p,
        top: "top",
        floorplan: None,
        fp_scope: None,
        point: Some("monolithic"),
        knobs: &knobs,
        attest: false,
        identity: Identity::Image {
            image_id: "sha256:img".into(),
            nextpnr_sha256: "np".into(),
            chipdb_sha256: "db".into(),
            engine: Some("himbaechel".into()),
        },
    };
    let rc = point(&req, &no_env).unwrap().canonical_runtime_config();
    assert_eq!(rc["engine"], json!("himbaechel"));
    // the legacy identity stays byte-identical (no engine field), so its build ids hold
    let legacy = PointRequest {
        identity: image(),
        ..req
    };
    assert!(point(&legacy, &no_env)
        .unwrap()
        .canonical_runtime_config()
        .get("engine")
        .is_none());
}
