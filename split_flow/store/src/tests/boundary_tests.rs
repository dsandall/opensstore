//! Unit tests for `boundary.rs`: tiny hand-written yosys JSON fragments pinning the FDRE
//! tracing and source-scope disambiguation, no yosys/nextpnr/docker.

use super::*;
use serde_json::json;

fn fdre(q: i64, d: i64, src: &str) -> Value {
    json!({"type": "FDRE", "attributes": {"src": src},
           "connections": {"Q": [q], "D": [d]}})
}

fn extract_doc(module: Value) -> Result<Value, String> {
    let td = std::env::temp_dir().join(format!(
        "sstore-boundary-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&td).unwrap();
    let inp = td.join("in.json");
    let out = td.join("logical_boundary.json");
    let _ = std::fs::remove_file(&out);
    std::fs::write(
        &inp,
        serde_json::to_vec(&json!({"modules": {"top": module}})).unwrap(),
    )
    .unwrap();
    extract(&inp, "top", &out, Some("genA"))?;
    Ok(serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap())
}

#[test]
fn direct_output_port_launch_maps_to_fdre_q() {
    let doc = extract_doc(json!({
        "ports": {"out_sig": {"direction": "output", "bits": [10]}},
        "netnames": {"out_sig": {"bits": [10],
            "attributes": {"BOUNDARY": "1", "src": "gen.v:5"}}},
        "cells": {"out_ff": fdre(10, 1, "gen.v:1")},
    }))
    .unwrap();
    assert_eq!(
        doc["entries"],
        json!([{
            "partition_id": "genA", "iface": "default", "signal": "out_sig",
            "designator": "out_sig", "bit": 0, "role": "launch", "fdre_cell": "out_ff",
        }])
    );
    // exact bytes: python json.dumps(indent=2) + trailing newline
    assert_eq!(doc["version"], json!(1));
    assert_eq!(doc["top_module"], json!("top"));
    assert_eq!(doc["partition_id"], json!("genA"));
}

#[test]
fn input_capture_traces_through_ibuf_to_fdre_d() {
    let doc = extract_doc(json!({
        "ports": {"in_sig": {"direction": "input", "bits": [20]}},
        "netnames": {"in_sig": {"bits": [20],
            "attributes": {"BOUNDARY": "1", "src": "gen.v:5"}}},
        "cells": {
            "ibuf": {"type": "IBUF", "connections": {"I": [20], "O": [21]}},
            "cap_ff": fdre(30, 21, "gen.v:1"),
        },
    }))
    .unwrap();
    assert_eq!(doc["entries"][0]["role"], json!("capture"));
    assert_eq!(doc["entries"][0]["fdre_cell"], json!("cap_ff"));
}

/// The annotated net lives in a generated wrapper scope while the backing FDRE is in the
/// source module: an explicit BOUNDARY_ROLE traces against the whole-module index.
#[test]
fn declared_role_uses_unscoped_index_for_generated_wrapper_annotation() {
    let doc = extract_doc(json!({
        "netnames": {"cap": {"bits": [5], "attributes": {
            "BOUNDARY": "1", "BOUNDARY_ROLE": "capture", "BOUNDARY_IFACE": "ctrl",
            "src": "wrapper.v:10"}}},
        "cells": {"cap_ff": fdre(6, 5, "gen.v:1")},
    }))
    .unwrap();
    assert_eq!(doc["entries"][0]["role"], json!("capture"));
    assert_eq!(doc["entries"][0]["iface"], json!("ctrl"));
    assert_eq!(doc["entries"][0]["fdre_cell"], json!("cap_ff"));
}

/// The same bit is Q of one FDRE and D of another in the flattened module — the
/// annotation's source file chooses the intended side.
#[test]
fn source_scope_disambiguates_flattened_instance_roles() {
    let doc = extract_doc(json!({
        "netnames": {"shared": {"bits": [7],
            "attributes": {"BOUNDARY": "1", "src": "producer.v:12"}}},
        "cells": {
            "producer_ff": fdre(7, 1, "producer.v:3"),
            "consumer_ff": fdre(8, 7, "consumer.v:3"),
        },
    }))
    .unwrap();
    assert_eq!(doc["entries"][0]["role"], json!("launch"));
    assert_eq!(doc["entries"][0]["fdre_cell"], json!("producer_ff"));
}

#[test]
fn constant_boundary_net_is_refused() {
    let err = extract_doc(json!({
        "ports": {"bad": {"direction": "output", "bits": ["0"]}},
        "netnames": {"bad": {"bits": ["0"], "attributes": {"BOUNDARY": "1"}}},
        "cells": {},
    }))
    .unwrap_err();
    assert!(err.contains("cannot map to an FDRE"), "{err}");
}

/// Ambiguity is a loud FAIL with the candidate set, never a silent pick.
#[test]
fn multiple_fdre_candidates_fail_with_the_candidate_set() {
    let err = extract_doc(json!({
        "ports": {"out_sig": {"direction": "output", "bits": [10]}},
        "netnames": {"out_sig": {"bits": [10], "attributes": {"BOUNDARY": "1"}}},
        "cells": {"ff_a": fdre(10, 1, "gen.v:1"), "ff_b": fdre(10, 2, "gen.v:2")},
    }))
    .unwrap_err();
    assert!(err.contains("multiple FDRE candidates (2)"), "{err}");
    assert!(err.contains("ff_a") && err.contains("ff_b"), "{err}");
}
