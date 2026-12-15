//! Unit tests for `pipeline_frontend.rs`.

use super::*;

fn shas(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect()
}

#[test]
fn key_is_sensitive_to_every_input() {
    let base = frontend_key("plansha", "top", &shas(&[("a.v", "h1")]), "img", "tool");
    // plan bytes
    assert_ne!(
        base,
        frontend_key("OTHER", "top", &shas(&[("a.v", "h1")]), "img", "tool")
    );
    // TOP
    assert_ne!(
        base,
        frontend_key("plansha", "OTHER", &shas(&[("a.v", "h1")]), "img", "tool")
    );
    // a source's content (closure sha)
    assert_ne!(
        base,
        frontend_key("plansha", "top", &shas(&[("a.v", "OTHER")]), "img", "tool")
    );
    // a new source file in the closure
    assert_ne!(
        base,
        frontend_key(
            "plansha",
            "top",
            &shas(&[("a.v", "h1"), ("b.v", "h2")]),
            "img",
            "tool"
        )
    );
    // image id
    assert_ne!(
        base,
        frontend_key("plansha", "top", &shas(&[("a.v", "h1")]), "OTHER", "tool")
    );
    // Python transformer / wrapper generator bytes
    assert_ne!(
        base,
        frontend_key("plansha", "top", &shas(&[("a.v", "h1")]), "img", "OTHER")
    );
}

#[test]
fn key_is_closure_order_independent() {
    // the closure map is canonicalized (sorted) — insertion order must not move the key.
    let mut m1 = Map::new();
    m1.insert("a.v".into(), json!("h1"));
    m1.insert("b.v".into(), json!("h2"));
    let mut m2 = Map::new();
    m2.insert("b.v".into(), json!("h2"));
    m2.insert("a.v".into(), json!("h1"));
    assert_eq!(
        frontend_key("p", "t", &m1, "i", "tool"),
        frontend_key("p", "t", &m2, "i", "tool")
    );
}

#[test]
fn publish_then_materialize_round_trips_to_the_layout() {
    let td = std::env::temp_dir().join(format!("sstore-frontend-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    let stage = td.join("stage");
    std::fs::create_dir_all(stage.join("build/opensstore-genA")).unwrap();
    std::fs::write(stage.join("build/resolved.json"), b"resolved-bytes").unwrap();
    std::fs::write(
        stage.join("build/opensstore-genA/genA_wrapper.v"),
        b"wrapper-bytes",
    )
    .unwrap();
    let members = vec![
        Member {
            name: "module_gen_frontend.resolved.json".into(),
            src: stage
                .join("build/resolved.json")
                .to_string_lossy()
                .into_owned(),
            dest_rel: "module_gen_frontend.resolved.json".into(),
        },
        Member {
            name: "wrapper.genA.v".into(),
            src: stage
                .join("build/opensstore-genA/genA_wrapper.v")
                .to_string_lossy()
                .into_owned(),
            dest_rel: "opensstore-genA/genA_wrapper.v".into(),
        },
    ];
    let root = td.join("store");
    let key = "k".repeat(64);
    let pkg = publish_frontend_package(&root, &key, &members).unwrap();
    assert!(pkg.join("manifest.json").is_file());
    // idempotent republish (first-write-wins)
    publish_frontend_package(&root, &key, &members).unwrap();

    // materialize into a fresh build/ and check bytes land at the recorded layout paths
    let build = td.join("live-build");
    let dests = materialize_frontend(&pkg, &build).unwrap();
    assert!(dests.contains(&"opensstore-genA/genA_wrapper.v".to_string()));
    assert_eq!(
        std::fs::read(build.join("module_gen_frontend.resolved.json")).unwrap(),
        b"resolved-bytes"
    );
    assert_eq!(
        std::fs::read(build.join("opensstore-genA/genA_wrapper.v")).unwrap(),
        b"wrapper-bytes"
    );

    // a corrupt package member REFUSES (nothing half-materialized)
    std::fs::write(pkg.join("wrapper.genA.v"), b"tampered").unwrap();
    let err = materialize_frontend(&pkg, &td.join("live2")).unwrap_err();
    assert!(err.contains("corrupt"), "{err}");
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn standalone_elaborations_dedupe_by_module_sources_and_params() {
    let plan = json!({
        "top": "top",
        "design_sources": ["top.v", "g.v"],
        "partitions": [
            {"partition_id": "a", "module": "g", "source": "g.v"},
            {"partition_id": "b", "module": "g", "source": "g.v"},
            {"partition_id": "c", "module": "g", "source": "g.v", "params": {"SEED": 3}},
            {"partition_id": "d", "module": "g", "source": ["g.v"], "params": {"SEED": "3"}},
        ],
    });
    let pv = parse_plan(&plan).unwrap();
    let groups: Vec<(Vec<String>, usize)> = pv
        .standalone
        .iter()
        .map(|s| (s.pids.clone(), s.params.len()))
        .collect();
    assert_eq!(
        groups,
        vec![
            (vec!["a".to_string(), "b".to_string()], 0),
            (vec!["c".to_string(), "d".to_string()], 1),
        ]
    );
    let bad = json!({"top": "t", "design_sources": ["t.v"],
        "partitions": [{"partition_id": "a", "source": "g.v", "params": {"X": "8'hFF"}}]});
    assert!(parse_plan(&bad).is_err());
}
