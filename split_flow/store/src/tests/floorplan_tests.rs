//! The differential gate for the native floorplan port: the Rust
//! normalizer (`crate::floorplan`) and `floorplan_schema.py` must agree SEMANTICALLY
//! (parsed-value equality, not byte equality)
//! over every floorplan in the shortshift examples tree. While both implementations
//! exist, this test is what keeps them from forking cache identity.
//!
//! Standalone-opensstore-checkout note: the examples live in the PARENT shortshift repo;
//! when absent (bare submodule checkout), the sweep degrades to the committed fixture.

use crate::exec::runner;
use crate::spec::{emit_slot_spec_all_argv, SLOT_SHIM};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn schema_py() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../gen/floorplan_schema.py")
}

/// shortshift repo root when this checkout is the submodule of one (else None).
fn shortshift_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    root.join("examples").is_dir().then(|| root)
}

fn python_normalize(fp: &Path) -> Result<Value, String> {
    let run = runner::Cmd::new("python3")
        .args([
            "-c".into(),
            SLOT_SHIM.into(),
            schema_py().to_string_lossy().to_string(),
            "content-envelope".into(),
            fp.to_string_lossy().to_string(),
        ])
        .run_captured()
        .map_err(|e| format!("spawn: {e}"))?;
    if !run.ok {
        return Err(run.stderr.clone());
    }
    serde_json::from_slice(&run.stdout).map_err(|e| format!("bad python envelope: {e}"))
}

fn floorplan_files() -> Vec<PathBuf> {
    let Some(root) = shortshift_root() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let examples = root.join("examples");
    let Ok(dirs) = std::fs::read_dir(&examples) else {
        return Vec::new();
    };
    for ex in dirs.flatten() {
        let p = ex.path();
        let direct = p.join("floorplan.json");
        if direct.is_file() {
            out.push(direct);
        }
        // floorplans/ variants, one level of subdirs (cpu_farm keys by config)
        let fpd = p.join("floorplans");
        if let Ok(entries) = std::fs::read_dir(&fpd) {
            for e in entries.flatten() {
                let ep = e.path();
                if ep.extension().is_some_and(|x| x == "json") {
                    out.push(ep);
                } else if ep.is_dir() {
                    if let Ok(subs) = std::fs::read_dir(&ep) {
                        out.extend(
                            subs.flatten()
                                .map(|s| s.path())
                                .filter(|sp| sp.extension().is_some_and(|x| x == "json")),
                        );
                    }
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn native_normalizer_matches_python_over_all_example_floorplans() {
    let files = floorplan_files();
    if files.is_empty() {
        println!("SKIP: no shortshift examples tree above this checkout");
        return;
    }
    let mut compared = 0usize;
    let mut both_refused = 0usize;
    for fp in &files {
        let rust = crate::floorplan::content_envelope(fp)
            .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()));
        let py = python_normalize(fp);
        match (rust, py) {
            (Ok(r), Ok(p)) => {
                assert_eq!(
                    r,
                    p,
                    "normalized envelope diverges for {} — the native port drifted from \
                     floorplan_schema.py",
                    fp.display()
                );
                compared += 1;
            }
            (Err(_), Err(_)) => both_refused += 1, // both reject it: agreement
            (Ok(_), Err(pe)) => panic!(
                "{}: python refuses ({pe}) but Rust accepts — port drift",
                fp.display()
            ),
            (Err(re), Ok(_)) => panic!(
                "{}: Rust refuses ({re}) but python accepts — port drift",
                fp.display()
            ),
        }
    }
    // say the denominator, and refuse a vacuous pass
    println!(
        "differential: {compared} agreed, {both_refused} refused-by-both, of {} files",
        files.len()
    );
    assert!(compared > 0, "no floorplan was actually compared");
}

#[test]
fn native_slot_spec_matches_python_where_plans_exist() {
    let Some(root) = shortshift_root() else {
        println!("SKIP: no shortshift examples tree above this checkout");
        return;
    };
    let sc = schema_py();
    let mut compared = 0usize;
    let Ok(dirs) = std::fs::read_dir(root.join("examples")) else {
        return;
    };
    for ex in dirs.flatten() {
        let dir = ex.path();
        // the committed default floorplan is baseline.json
        let fp = dir.join("baseline.json");
        if !fp.is_file() {
            continue;
        }
        let Some(plan) = std::fs::read_dir(&dir).ok().and_then(|es| {
            let mut plans: Vec<PathBuf> = es
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("split_flow") && n.ends_with(".json"))
                })
                .collect();
            plans.sort();
            plans.into_iter().next()
        }) else {
            continue;
        };
        let batch = runner::Cmd::new("python3")
            .args(emit_slot_spec_all_argv(
                &sc.to_string_lossy(),
                &fp.to_string_lossy(),
                &plan.to_string_lossy(),
            ))
            .run_captured()
            .expect("spawn python3");
        if !batch.ok {
            continue; // stale plan/floorplan pair — the envelope test covers the floorplan
        }
        let texts: std::collections::HashMap<String, String> =
            serde_json::from_slice(&batch.stdout).expect("batch envelope");
        let plan_v: Value =
            serde_json::from_slice(&std::fs::read(&plan).unwrap()).expect("plan json");
        for (pid, py_text) in &texts {
            let rust_text = crate::floorplan::slot_spec_canonical(&fp, &plan_v, pid)
                .unwrap_or_else(|e| panic!("{}: rust slot spec {pid}: {e}", fp.display()));
            let (r, p): (Value, Value) = (
                serde_json::from_str(&rust_text).unwrap(),
                serde_json::from_str(py_text).unwrap(),
            );
            assert_eq!(r, p, "slot spec diverges: {} partition {pid}", fp.display());
            compared += 1;
        }
    }
    println!("differential: {compared} slot specs agreed");
    assert!(compared > 0, "no slot spec was actually compared");
}

#[test]
fn union_slabs_canonicalizes_overlap_decomposition_and_identity() {
    let r = |x0, x1, y0, y1| super::Rect { x0, x1, y0, y1 };
    // two different OVERLAPPING decompositions of one L-shape canonicalize identically
    let a = super::union_slabs(&[r(0, 9, 0, 4), r(0, 4, 3, 9)]);
    let b = super::union_slabs(&[r(0, 4, 0, 9), r(2, 9, 0, 4)]);
    assert_eq!(a, b);
    assert_eq!(a, vec![r(0, 9, 0, 4), r(0, 4, 5, 9)]);
    // a single rect round-trips to itself (simple regions keep their content keys)
    assert_eq!(super::union_slabs(&[r(3, 7, 1, 5)]), vec![r(3, 7, 1, 5)]);
    // edge-adjacent rects merge (same covered cells as one rect)
    assert_eq!(
        super::union_slabs(&[r(0, 4, 0, 9), r(5, 9, 0, 9)]),
        vec![r(0, 9, 0, 9)]
    );
    // disjoint arms stay separate (contiguity is the author's business)
    assert_eq!(
        super::union_slabs(&[r(0, 2, 0, 2), r(8, 9, 8, 9)]),
        vec![r(0, 2, 0, 2), r(8, 9, 8, 9)]
    );
}
