//! Unit tests for `pipeline_bind.rs`.

use super::*;
// Knobs/BindMode/env_flag live at the pipeline root (shared with tools).
use crate::pipeline::{env_flag, BindMode, Knobs};

fn base_knobs() -> Knobs {
    Knobs {
        reuse_routing: true,
        faithful_reuse: false,
        const_freeze: true,
        fuzzy_hops: None,
        freq: None,
        dump_state: None,
        confine_rest: None,
        no_glue_cache: false,
        replay_conflict: "sever-all".into(),
    }
}

#[test]
fn bind_mode_is_two_valued_since_docs_177() {
    let mut k = base_knobs();
    assert_eq!(k.mode(), BindMode::RoutingReuse);
    assert_eq!(k.mode().as_str(), "routing-reuse");
    k.reuse_routing = false; // frozen placement, routing from scratch
    assert_eq!(k.mode(), BindMode::PlacementOnly);
    assert_eq!(k.mode().as_str(), "placement-only");
}

fn key_with(k: &Knobs, ids: &[&str]) -> String {
    bind_action_key(
        &ids.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        "chk",
        "xdc",
        "plan",
        Some("npnr"),
        "chipdb",
        "img",
        &knobs_key_projection(k),
    )
}

#[test]
fn bind_key_is_impl_id_order_independent_but_content_sensitive() {
    let k = base_knobs();
    assert_eq!(
        key_with(&k, &["b", "a"]),
        key_with(&k, &["a", "b"]),
        "the Merkle edge is a SET — partition iteration order must not move the key"
    );
    assert_ne!(key_with(&k, &["a", "b"]), key_with(&k, &["a", "c"]));
    // every non-knob input moves the key
    let base = key_with(&k, &["a"]);
    let ids = vec!["a".to_string()];
    let kp = knobs_key_projection(&k);
    assert_ne!(
        base,
        bind_action_key(
            &ids,
            "OTHER",
            "xdc",
            "plan",
            Some("npnr"),
            "chipdb",
            "img",
            &kp
        )
    );
    assert_ne!(
        base,
        bind_action_key(
            &ids,
            "chk",
            "OTHER",
            "plan",
            Some("npnr"),
            "chipdb",
            "img",
            &kp
        )
    );
    assert_ne!(
        base,
        bind_action_key(
            &ids,
            "chk",
            "xdc",
            "OTHER",
            Some("npnr"),
            "chipdb",
            "img",
            &kp
        )
    );
    assert_ne!(
        base,
        bind_action_key(&ids, "chk", "xdc", "plan", None, "chipdb", "img", &kp)
    );
    assert_ne!(
        base,
        bind_action_key(
            &ids,
            "chk",
            "xdc",
            "plan",
            Some("npnr"),
            "OTHER",
            "img",
            &kp
        )
    );
    assert_ne!(
        base,
        bind_action_key(
            &ids,
            "chk",
            "xdc",
            "plan",
            Some("npnr"),
            "chipdb",
            "OTHER",
            &kp
        )
    );
}

#[test]
fn bind_key_is_sensitive_to_every_output_affecting_knob() {
    let base = key_with(&base_knobs(), &["a"]);
    let mut variants: Vec<Knobs> = Vec::new();
    let mut k = base_knobs();
    k.reuse_routing = false;
    variants.push(k);
    let mut k = base_knobs();
    k.faithful_reuse = true;
    variants.push(k);
    let mut k = base_knobs();
    k.const_freeze = false;
    variants.push(k);
    let mut k = base_knobs();
    k.fuzzy_hops = Some("2".into());
    variants.push(k);
    let mut k = base_knobs();
    k.freq = Some("48".into());
    variants.push(k);
    let mut k = base_knobs();
    k.confine_rest = Some(opensstore_contract::RestConfinement::Interspersed);
    variants.push(k);
    let mut seen = std::collections::HashSet::new();
    seen.insert(base.clone());
    for (i, v) in variants.iter().enumerate() {
        let key = key_with(v, &["a"]);
        assert_ne!(key, base, "knob variant #{i} must move the bind key");
        assert!(
            seen.insert(key),
            "knob variant #{i} collided with another variant"
        );
    }
    // NOT keyed by doctrine: dump_state (read-only hook) and no_glue_cache (policy)
    let mut k = base_knobs();
    k.dump_state = Some("x.json".into());
    k.no_glue_cache = true;
    // dump_state adds package members but must not re-key the solve
    assert_eq!(key_with(&k, &["a"]), base);
}

#[test]
fn knobs_key_projection_covers_exactly_the_tables_keyed_bind_knobs() {
    // the contract table is the ONE definition of keyed-ness: every Keyed bind knob
    // appears in the projection under its table name; every Unkeyed one does not.
    // A table/projection drift fails HERE instead of silently rotating bind keys.
    let mut k = base_knobs();
    k.fuzzy_hops = Some("2".into()); // so fuzzy_breakaway is emitted too
    let proj = knobs_key_projection(&k);
    let fields = proj.as_object().unwrap();
    for def in opensstore_contract::KNOBS {
        if def.scope != opensstore_contract::KnobScope::Bind {
            continue;
        }
        match def.keyed {
            opensstore_contract::Keyed::Keyed => assert!(
                fields.contains_key(def.name),
                "keyed knob {} missing from knobs_key_projection",
                def.name
            ),
            opensstore_contract::Keyed::Unkeyed => assert!(
                !fields.contains_key(def.name),
                "unkeyed knob {} leaked into knobs_key_projection",
                def.name
            ),
            opensstore_contract::Keyed::Recorded => {}
        }
    }
}

#[test]
fn bind_package_publish_and_materialize_round_trip() {
    let td = std::env::temp_dir().join(format!("sstore-bindpkg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    let src = td.join("bindslot");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("bind.fasm"), b"fasm-bytes").unwrap();
    std::fs::write(src.join("bind.bit"), b"bit-bytes-with-nonce").unwrap();
    let members: Vec<(String, String)> = ["bind.fasm", "bind.bit"]
        .iter()
        .map(|n| (n.to_string(), src.join(n).to_string_lossy().into_owned()))
        .collect();
    let root = td.join("store");
    let key = "k".repeat(64);
    let (pkg, created) = publish_bind_package(&root, &key, &members).unwrap();
    assert!(created);
    assert!(pkg.join("manifest.json").is_file());
    // idempotent republish (first-write-wins) — reported as pre-existing so the
    // caller knows to realign the live run-nonced bind.bit
    let (_, created2) = publish_bind_package(&root, &key, &members).unwrap();
    assert!(!created2);

    // materialize into a fresh live slot: byte-identical members
    let slot = td.join("live");
    let names = materialize_cached_bind(&pkg, &slot).unwrap();
    assert!(names.contains(&"bind.fasm".to_string()));
    assert_eq!(
        std::fs::read(slot.join("bind.bit")).unwrap(),
        b"bit-bytes-with-nonce"
    );

    // a corrupt package member REFUSES (nothing half-materialized silently)
    std::fs::write(pkg.join("bind.fasm"), b"tampered").unwrap();
    let err = materialize_cached_bind(&pkg, &td.join("live2")).unwrap_err();
    assert!(err.contains("corrupt"), "{err}");
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn bind_failure_record_publish() {
    let td = std::env::temp_dir().join(format!("sstore-bindfail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    let slot = td.join("bindslot");
    std::fs::create_dir_all(&slot).unwrap();
    // present diagnostics are packaged; absent ones (e.g. no floorplan snapshot) are
    // skipped, never fabricated
    std::fs::write(slot.join("bind_route.out"), b"ERROR: unroutable arvalid").unwrap();
    std::fs::write(slot.join("bind_stats.json"), b"{\"status\":\"failed\"}").unwrap();
    let root = td.join("store");
    let key = "f".repeat(64);
    let dir = publish_bind_failure(&root, &slot, &key, "nextpnr").unwrap();
    // sibling namespace: the success slot actions/bind/<key> stays untouched (atomic-
    // rename target) — failures live under actions/bind-failures/<key>/<epoch_ms>/
    assert!(dir.starts_with(root.join("actions").join("bind-failures").join(&key)));
    assert!(!root.join("actions").join("bind").join(&key).exists());
    let man: Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(man["bind_action_key"], key.as_str());
    assert_eq!(man["stage"], "nextpnr");
    let members = man["members"].as_object().unwrap();
    assert!(members.contains_key("bind_route.out"));
    assert!(members.contains_key("failure.json"));
    assert!(!members.contains_key("floorplan.resolved.json")); // absent input ⇒ no member
    let rec: Value =
        serde_json::from_slice(&std::fs::read(dir.join("failure.json")).unwrap()).unwrap();
    assert_eq!(rec["stage"], "nextpnr");
    assert_eq!(rec["bind_action_key"], key.as_str());
    // a second failed attempt appends (epoch-stamped history), never overwrites
    std::thread::sleep(std::time::Duration::from_millis(2));
    let dir2 = publish_bind_failure(&root, &slot, &key, "nextpnr").unwrap();
    assert_ne!(dir, dir2);
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn env_flag_matches_split_util_semantics() {
    // unset / "" / "0" = off, else on; the DEFAULT string follows the same rule
    std::env::remove_var("SSTORE_TEST_FLAG_X");
    assert!(!env_flag("SSTORE_TEST_FLAG_X", ""));
    assert!(env_flag("SSTORE_TEST_FLAG_X", "1"));
    std::env::set_var("SSTORE_TEST_FLAG_X", "0");
    assert!(!env_flag("SSTORE_TEST_FLAG_X", "1"));
    std::env::set_var("SSTORE_TEST_FLAG_X", "yes");
    assert!(env_flag("SSTORE_TEST_FLAG_X", ""));
    std::env::remove_var("SSTORE_TEST_FLAG_X");
}

// ── contract-3 two-siding: BindStatsDoc golden equivalence ──────────────────────────────
// Fixtures are REAL emitted artifacts (success: axi_stream_test; failure: an axil_x2
// native_import failure record with no knobs block and a floorplan without `name`). The
// doc must reproduce them key-for-key, value-exact — null-vs-absent included (serde_json
// Value equality is order-insensitive).

fn golden_round_trip(golden: &str) {
    let orig: Value = serde_json::from_str(golden).unwrap();
    let core: opensstore_contract::BindStats = serde_json::from_value(orig.clone()).unwrap();
    let Value::Object(core_ser) = serde_json::to_value(&core).unwrap() else {
        panic!("core not an object");
    };
    // extras = everything the typed core does not serialize, plus the verbatim floorplan
    // forward (mirrors run_bind's split)
    let mut extras = Map::new();
    for (k, v) in orig.as_object().unwrap() {
        if k == "floorplan" || !core_ser.contains_key(k) {
            extras.insert(k.clone(), v.clone());
        }
    }
    let doc = BindStatsDoc { core, extras };
    assert_eq!(doc.compose().unwrap(), orig);
}

#[test]
fn bind_stats_doc_reproduces_golden_success() {
    golden_round_trip(include_str!("fixtures/golden_bind_stats_success.json"));
}

#[test]
fn bind_stats_doc_reproduces_golden_failure_vintage() {
    golden_round_trip(include_str!("fixtures/golden_bind_stats_failure.json"));
}

#[test]
fn bind_stats_doc_hard_errors_on_two_sided_key() {
    let mut doc = BindStatsDoc {
        core: BindStats::default(),
        extras: Map::new(),
    };
    doc.extras.insert("status".into(), json!("shadow"));
    let err = doc.compose().unwrap_err();
    assert!(err.contains("both sides"), "{err}");
}

#[test]
fn bind_stats_doc_hard_errors_on_floorplan_forward_mismatch() {
    let mut doc = BindStatsDoc {
        core: BindStats::default(),
        extras: Map::new(),
    };
    doc.core.floorplan.content_key = "aa".into();
    doc.extras
        .insert("floorplan".into(), json!({"content_key": "bb"}));
    let err = doc.compose().unwrap_err();
    assert!(err.contains("content_key mismatch"), "{err}");
}

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn ambient_env_enters_the_bind_key() {
    let k = base_knobs();
    let key = |env: &[(&str, &str)]| {
        bind_action_key(
            &["a".to_string()],
            "chk",
            "xdc",
            "plan",
            Some("npnr"),
            "chipdb",
            "img",
            &bind_key_knobs(&k, vars(env)),
        )
    };
    let bare = key(&[]);
    assert_eq!(
        bare,
        key_with(&k, &["a"]),
        "no ambient env leaves the key unchanged"
    );
    assert_ne!(bare, key(&[("SPLIT_REUSE_PENALTY", "3")]));
    assert_ne!(bare, key(&[("SPLIT_SOFT_RESV", "1")]));
    assert_ne!(
        key(&[("SPLIT_SOFT_RESV", "1")]),
        key(&[("SPLIT_SOFT_RESV", "0")])
    );
}

#[test]
fn ambient_env_skips_table_knobs_diagnostics_and_empty_values() {
    let a = ambient_env_projection(vars(&[
        ("SPLIT_BIND_REUSE_ROUTING", "0"),
        ("SPLIT_BIND_DUMP_STATE", "/tmp/x"),
        ("SPLIT_BIND_FROZEN_IMPORT", "1"),
        ("SPLIT_BIND_FROM_CACHE", "1"),
        ("SPLIT_GUI_PREP", "1"),
        ("SPLIT_FLOORPLAN_JSON", "/some/path.json"),
        ("SPLIT_GEN_SYNTH_FLAGS", ""),
        ("PATH", "/usr/bin"),
        ("SPLIT_BIND_REST_MARGIN", "2"),
    ]));
    assert_eq!(a, json!({"SPLIT_BIND_REST_MARGIN": "2"}));
}

#[test]
fn bind_part_is_the_callers_and_must_agree_with_the_plan() {
    let plan = json!({"part": "xc7a50tcpg236-1"});
    // make's PART wins; a plan naming the same device agrees
    assert_eq!(
        resolve_part(Some("xc7a50tcpg236-1"), Some(&plan)).unwrap(),
        "xc7a50tcpg236-1"
    );
    // no --part: the plan's part, else the Basys3 default
    assert_eq!(resolve_part(None, Some(&plan)).unwrap(), "xc7a50tcpg236-1");
    assert_eq!(resolve_part(None, Some(&json!({}))).unwrap(), DEFAULT_PART);
    assert_eq!(resolve_part(None, None).unwrap(), DEFAULT_PART);
    // a plan without a part takes the caller's
    assert_eq!(
        resolve_part(Some("xc7a100tcsg324-1"), Some(&json!({}))).unwrap(),
        "xc7a100tcsg324-1"
    );
    // a plan naming another device is refused (its gens would compile for the caller's)
    let err = resolve_part(Some("xc7a100tcsg324-1"), Some(&plan)).unwrap_err();
    assert!(
        err.contains("xc7a50tcpg236-1") && err.contains("xc7a100tcsg324-1"),
        "{err}"
    );
}
