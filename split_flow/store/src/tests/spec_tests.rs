//! Unit tests for `spec.rs`.

use super::*;

#[test]
fn normpath_matches_posix() {
    assert_eq!(normpath("a//b"), "a/b");
    assert_eq!(normpath("a/b/"), "a/b");
    assert_eq!(normpath("a/./b"), "a/b");
    assert_eq!(normpath("a/foo/../b"), "a/b");
    assert_eq!(normpath("../riscv-otter/x.sv"), "../riscv-otter/x.sv");
    assert_eq!(normpath(""), ".");
    assert_eq!(normpath("/a/b"), "/a/b");
    assert_eq!(normpath("./x.v"), "x.v");
}

#[test]
fn corridor_reservation_moves_the_address_only_when_set() {
    let base = json!({"schema": 6, "hdl": {}, "slot": "s", "arch": {}});
    let mut unset = base.clone();
    apply_corridor(&mut unset, None);
    assert_eq!(
        canonical_hash(&unset),
        canonical_hash(&base),
        "unset must leave the address untouched (no invalidation of existing entries)"
    );
    let mut set = base.clone();
    apply_corridor(&mut set, Some("2"));
    assert_ne!(canonical_hash(&set), canonical_hash(&base));
    let mut set3 = base.clone();
    apply_corridor(&mut set3, Some("3"));
    assert_ne!(
        canonical_hash(&set3),
        canonical_hash(&set),
        "depth is part of the contract"
    );
}

#[test]
fn dirname_matches_posix() {
    assert_eq!(dirname("a/b"), "a");
    assert_eq!(dirname("a"), "");
    assert_eq!(dirname("/a"), "/");
    assert_eq!(dirname("a/b/"), "a/b");
}

#[test]
fn scanner_finds_include_and_readmem() {
    let (inc, mem) = {
        let td = tempdir();
        let f = td.join("c.v");
        std::fs::write(
            &f,
            "`include \"cfg.vh\"\ninitial $readmemh( \"img.mem\", m);\n",
        )
        .unwrap();
        scan_refs(f.to_str().unwrap())
    };
    assert_eq!(inc, vec!["cfg.vh".to_string()]);
    assert_eq!(mem, vec!["img.mem".to_string()]);
}

#[test]
fn closure_is_transitive_and_flags_unresolved() {
    let td = tempdir();
    std::fs::write(td.join("c.vh"), "`define Z 1\n").unwrap();
    std::fs::write(td.join("b.vh"), "`include \"c.vh\"\n").unwrap();
    std::fs::write(
        td.join("core.v"),
        "`include \"b.vh\"\n`include \"missing.vh\"\nmodule core; endmodule\n",
    )
    .unwrap();
    let core = td.join("core.v").to_string_lossy().to_string();
    let c = source_closure(&[core.clone()], &[]);
    let names: std::collections::HashSet<String> = c
        .closure
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(names.contains("core.v") && names.contains("b.vh") && names.contains("c.vh"));
    assert_eq!(c.unresolved, vec!["missing.vh".to_string()]);
}

#[test]
fn hdl_memo_hits_on_same_closure_and_misses_on_edit() {
    let td = tempdir();
    let core = td.join("core.v");
    std::fs::write(&core, "module core; endmodule\n").unwrap();
    let src = vec![core.to_string_lossy().to_string()];
    let memo = td.join("memo");
    let c = source_closure(&src, &[]);
    let mut shas = Map::new();
    for f in &c.closure {
        shas.insert(f.clone(), json!(sha256_file(Path::new(f)).unwrap()));
    }
    let k1 = memo_key("core", &src, &shas, &BTreeMap::new());
    assert!(memo_lookup(&memo, &k1).is_none());
    memo_store(&memo, &k1, "fakehash");
    assert_eq!(memo_lookup(&memo, &k1).as_deref(), Some("fakehash"));
    // a source edit changes the closure shas → a different memo key (no stale hit)
    std::fs::write(&core, "module core; wire w; endmodule\n").unwrap();
    let mut shas2 = Map::new();
    for f in &c.closure {
        shas2.insert(f.clone(), json!(sha256_file(Path::new(f)).unwrap()));
    }
    let k2 = memo_key("core", &src, &shas2, &BTreeMap::new());
    assert_ne!(
        k1, k2,
        "edited closure must not reuse the memoized netlist hash"
    );
    assert!(memo_lookup(&memo, &k2).is_none());
}

#[test]
fn strip_netlist_drops_src_and_creator() {
    // top-level creator is popped by compute (see below); strip_netlist removes every `src`.
    let mut v = json!({
        "creator": "yosys 0.56",
        "modules": {
            "m": {
                "src": "foo.v:1.1-2.2",
                "cells": {"c": {"type": "LUT2", "src": "bar.v:9"}}
            }
        }
    });
    // creator is removed at the top by compute_spec's flow; here assert src stripping.
    v.as_object_mut().unwrap().remove("creator");
    svelab::strip_netlist(&mut v); // moved to the shared crate; pinned here too (spec addresses)
    assert!(v["modules"]["m"].get("src").is_none());
    assert!(v["modules"]["m"]["cells"]["c"].get("src").is_none());
    assert_eq!(v["modules"]["m"]["cells"]["c"]["type"], json!("LUT2"));
}

#[test]
fn canonical_hash_is_key_order_independent() {
    let a = json!({"b": 1, "a": 2, "c": [3, 4]});
    let b = json!({"c": [3, 4], "a": 2, "b": 1});
    assert_eq!(canonical_hash(&a), canonical_hash(&b));
}

#[test]
fn canonical_api_sorts_and_keeps_iface() {
    let ports = vec![
        json!({"name": "z", "role": "launch", "direction": "output", "width": 4}),
        json!({"name": "a", "role": "clock", "direction": "input", "width": 1, "iface": "bus"}),
    ];
    let api = canonical_api(&ports);
    assert_eq!(api[0]["name"], json!("a"));
    assert_eq!(api[0]["iface"], json!("bus"));
    assert_eq!(api[1]["name"], json!("z"));
}

fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sstore-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The spec-side composition pins. Byte-for-byte, because the yosys
/// command determines ast.json and ast.json IS the sv-elab netlist hash — a character here
/// rotates every gen spec address.
#[test]
fn spec_composition_strings_verbatim() {
    assert_eq!(
        // the composer lives in the shared svelab crate; the pin stays HERE too because a
        // character in this string rotates every gen spec address of THIS store.
        svelab::lower_cmd("core.v", "core", "--timescale 1ns/1ns --relax-enum-conversions"),
        "yosys -q -l /out/y.log -p 'read_slang core.v --top core --timescale 1ns/1ns --relax-enum-conversions; write_json /out/ast.json'"
    );
    assert_eq!(
        emit_slot_spec_argv("/r/gen/floorplan_schema.py", "fp.json", "genA", "plan.json")[3..],
        [
            "emit-slot-spec".to_string(),
            "--floorplan".into(),
            "fp.json".into(),
            "--partition".into(),
            "genA".into(),
            "--plan".into(),
            "plan.json".into()
        ]
    );
}

#[test]
fn undeclared_params_leave_the_memo_key_unchanged() {
    let mut closure = Map::new();
    closure.insert("g.v".into(), json!("h"));
    let srcs = vec!["g.v".to_string()];
    let none = BTreeMap::new();
    assert_eq!(
        memo_key("g", &srcs, &closure, &none),
        canonical_hash(&memo_material("g", &srcs, &closure)),
        "a gen without params keeps its pre-params memo key"
    );
    let mut seed3 = BTreeMap::new();
    seed3.insert("SEED".to_string(), "3".to_string());
    let mut seed7 = BTreeMap::new();
    seed7.insert("SEED".to_string(), "7".to_string());
    assert_ne!(
        memo_key("g", &srcs, &closure, &none),
        memo_key("g", &srcs, &closure, &seed3)
    );
    assert_ne!(
        memo_key("g", &srcs, &closure, &seed3),
        memo_key("g", &srcs, &closure, &seed7)
    );
}
