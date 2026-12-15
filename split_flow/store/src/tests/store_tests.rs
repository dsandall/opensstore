//! Unit tests for `store.rs`.

use super::*;
use serde_json::json;

fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sstore-store-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Publish `files` through the SHIPPING entry point — the one cli.rs calls — so the
/// atomic/idempotent assertions cover the real path.
fn publish_from(
    root: &Path,
    addr: &str,
    impl_id: &str,
    files: &[(&str, &[u8])],
    rec: &Value,
) -> Result<PathBuf, String> {
    let src = tempdir();
    let mut members = std::collections::BTreeMap::new();
    for (name, bytes) in files {
        std::fs::write(src.join(name), bytes).unwrap();
        members.insert(
            name.to_string(),
            crate::spec::sha256_file(&src.join(name)).unwrap(),
        );
    }
    publish_impl_from_dir(root, addr, impl_id, &src, &members, rec)
}

#[test]
fn publish_is_atomic_and_idempotent_and_queryable() {
    let root = tempdir();
    let addr = "a".repeat(64);
    let files: &[(&str, &[u8])] = &[("routed.json", b"payload")];
    let rec = json!({"impl_id": "impl0", "seed": null, "timestamp": 10});
    assert!(list_impl_dirs(&root, &addr).is_empty());
    let d = publish_from(&root, &addr, "impl0", files, &rec).unwrap();
    assert!(d.is_dir());
    assert_eq!(list_impl_dirs(&root, &addr).len(), 1);
    // republish is a no-op (idempotent): still one entry, no leftover .tmp
    publish_from(&root, &addr, "impl0", files, &rec).unwrap();
    assert_eq!(list_impl_dirs(&root, &addr).len(), 1);
    assert!(!spec_dir(&root, &addr).join(".impl0.tmp").exists());
    verify_integrity(&d).unwrap();
}

#[test]
fn integrity_catches_corruption_and_dir_mismatch() {
    let root = tempdir();
    let addr = "b".repeat(64);
    let files: &[(&str, &[u8])] = &[("m.bin", b"good")];
    let rec = json!({"impl_id": "impl0"});
    let d = publish_from(&root, &addr, "impl0", files, &rec).unwrap();
    // corrupt a member
    std::fs::write(d.join("m.bin"), b"tampered").unwrap();
    assert!(verify_integrity(&d).is_err());

    // manifest recorded-address vs dirname mismatch: move the spec dir to a new name.
    let root2 = tempdir();
    let _d2 = publish_from(&root2, &addr, "impl0", files, &rec).unwrap();
    let wrong = root2.join("c".repeat(64));
    std::fs::rename(spec_dir(&root2, &addr), &wrong).unwrap();
    let moved_impl = wrong.join("impl0");
    assert!(
        verify_integrity(&moved_impl).is_err(),
        "dirname mismatch must fail"
    );
}

#[test]
fn publish_from_dir_then_materialize_round_trips() {
    let root = tempdir();
    let obit = tempdir().join("genA.obit");
    std::fs::create_dir_all(&obit).unwrap();
    std::fs::write(obit.join("obit_manifest.json"), b"{\"v\":1}").unwrap();
    std::fs::write(obit.join("routed.json"), b"netlist-bytes").unwrap();
    let members = dir_members(&obit).unwrap();
    let impl_id = impl_id_of(&members);
    let addr = "d".repeat(64);
    let rec = json!({"impl_id": impl_id, "timestamp": 5});
    let entry = publish_impl_from_dir(&root, &addr, &impl_id, &obit, &members, &rec).unwrap();
    verify_integrity(&entry).unwrap();

    // materialize into a fresh slot (with stale content to replace) and compare bytes
    let dest = tempdir().join("build").join("genA.obit");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("stale.txt"), b"old").unwrap();
    materialize(&entry, &dest).unwrap();
    assert!(
        !dest.join("stale.txt").exists(),
        "materialize must REPLACE the slot"
    );
    assert!(
        !dest.join("impl.json").exists(),
        "store records must not leak into the obit"
    );
    assert!(!dest.join("manifest.json").exists());
    assert_eq!(
        dir_members(&dest).unwrap(),
        members,
        "byte-identical round-trip"
    );
    // impl_id is content-derived: identical members ⇒ identical id (idempotent republish)
    assert_eq!(impl_id_of(&dir_members(&dest).unwrap()), impl_id);
}

#[test]
fn republish_same_bytes_under_new_seed_merges_seed_list() {
    let root = tempdir();
    let obit = tempdir().join("g.obit");
    std::fs::create_dir_all(&obit).unwrap();
    std::fs::write(obit.join("m.bin"), b"identical-output").unwrap();
    let members = dir_members(&obit).unwrap();
    let impl_id = impl_id_of(&members);
    let addr = "f".repeat(64);
    // built unseeded first, then seed "7" converged to the same bytes
    publish_impl_from_dir(
        &root,
        &addr,
        &impl_id,
        &obit,
        &members,
        &json!({"impl_id": impl_id, "seeds": [null]}),
    )
    .unwrap();
    let entry = publish_impl_from_dir(
        &root,
        &addr,
        &impl_id,
        &obit,
        &members,
        &json!({"impl_id": impl_id, "seeds": ["7"]}),
    )
    .unwrap();
    let rec: Value =
        serde_json::from_slice(&std::fs::read(entry.join("impl.json")).unwrap()).unwrap();
    assert_eq!(
        rec["seeds"],
        json!([null, "7"]),
        "a seed that reproduced existing bytes must be merged, not dropped"
    );
    // idempotent: same seed again does not duplicate
    publish_impl_from_dir(
        &root,
        &addr,
        &impl_id,
        &obit,
        &members,
        &json!({"impl_id": impl_id, "seeds": ["7"]}),
    )
    .unwrap();
    let rec: Value =
        serde_json::from_slice(&std::fs::read(entry.join("impl.json")).unwrap()).unwrap();
    assert_eq!(rec["seeds"], json!([null, "7"]));
}

#[test]
fn dedup_hardlinks_within_store_and_materializes_independent_files() {
    use std::os::unix::fs::MetadataExt;
    let root = tempdir();
    // two obits with a byte-identical large member
    let mk_obit = |tag: &str, unique: &[u8]| {
        let o = tempdir().join(format!("{tag}.obit"));
        std::fs::create_dir_all(&o).unwrap();
        std::fs::write(o.join("large-member.bin"), b"identical-big-member").unwrap();
        std::fs::write(o.join("routed.json"), unique).unwrap();
        o
    };
    let o1 = mk_obit("a", b"routing-one");
    let o2 = mk_obit("b", b"routing-two");
    let addr1 = "1".repeat(64);
    let addr2 = "2".repeat(64);
    let m1 = dir_members(&o1).unwrap();
    let m2 = dir_members(&o2).unwrap();
    let e1 = publish_impl_from_dir(
        &root,
        &addr1,
        &impl_id_of(&m1),
        &o1,
        &m1,
        &json!({"impl_id": "x", "timestamp": 1}),
    )
    .unwrap();
    let e2 = publish_impl_from_dir(
        &root,
        &addr2,
        &impl_id_of(&m2),
        &o2,
        &m2,
        &json!({"impl_id": "y", "timestamp": 1}),
    )
    .unwrap();
    // the identical member shares ONE inode across both impls + the CAS (nlink >= 3)
    let ino1 = e1.join("large-member.bin").metadata().unwrap().ino();
    let ino2 = e2.join("large-member.bin").metadata().unwrap().ino();
    assert_eq!(ino1, ino2, "byte-identical members must be hardlinked");
    assert!(e1.join("large-member.bin").metadata().unwrap().nlink() >= 3);
    // integrity still verifies (hardlinks are content-transparent)
    verify_integrity(&e1).unwrap();
    verify_integrity(&e2).unwrap();

    // MATERIALIZATION INDEPENDENCE: the build-slot copy must be a fresh inode; editing
    // it must not touch the store or the sibling impl.
    let dest = tempdir().join("build").join("a.obit");
    materialize(&e1, &dest).unwrap();
    let mat = dest.join("large-member.bin");
    assert_ne!(
        mat.metadata().unwrap().ino(),
        ino1,
        "materialized file must be a copy"
    );
    std::fs::write(&mat, b"BUILD-SIDE MUTATION").unwrap();
    assert_eq!(
        std::fs::read(e1.join("large-member.bin")).unwrap(),
        b"identical-big-member",
        "store bytes must survive a build-side edit"
    );
    verify_integrity(&e2).unwrap();
}

#[test]
fn purge_plan_is_honest_and_apply_sweeps_cas() {
    let root = tempdir();
    let cwd = tempdir();
    let obit = tempdir().join("g.obit");
    std::fs::create_dir_all(&obit).unwrap();
    std::fs::write(obit.join("m.bin"), b"purge-me-bytes").unwrap();
    let members = dir_members(&obit).unwrap();
    let old_id = impl_id_of(&members);
    let addr = "3".repeat(64);
    // an OLD impl (timestamp 1000) and a NEW one under another spec
    publish_impl_from_dir(
        &root,
        &addr,
        &old_id,
        &obit,
        &members,
        &json!({"impl_id": old_id, "timestamp": 1000}),
    )
    .unwrap();
    let obit2 = tempdir().join("h.obit");
    std::fs::create_dir_all(&obit2).unwrap();
    std::fs::write(obit2.join("m.bin"), b"keep-me").unwrap();
    let m2 = dir_members(&obit2).unwrap();
    let new_id = impl_id_of(&m2);
    let addr2 = "4".repeat(64);
    publish_impl_from_dir(
        &root,
        &addr2,
        &new_id,
        &obit2,
        &m2,
        &json!({"impl_id": new_id,
                                  "timestamp": super::unix_now_secs()}),
    )
    .unwrap();

    // dry plan: only the old impl qualifies at 30d; denominators are the full store
    let (plan, had_lock) = purge_plan(&root, &cwd, 30);
    assert!(!had_lock);
    assert_eq!((plan.impls.len(), plan.impl_total), (1, 2));
    assert!(plan.impls[0].path.ends_with(&old_id));
    assert_eq!(plan.impls[0].age_basis, "impl.json timestamp");

    // a lockfile pinning the old impl keeps it
    std::fs::write(
        cwd.join("sstore.lock"),
        serde_json::to_vec(&json!({"gen_impl_ids": [old_id]})).unwrap(),
    )
    .unwrap();
    let (plan_locked, had_lock) = purge_plan(&root, &cwd, 30);
    assert!(had_lock);
    assert_eq!(plan_locked.impls.len(), 0);
    assert_eq!(plan_locked.locked_kept, 1);
    std::fs::remove_file(cwd.join("sstore.lock")).unwrap();

    // apply: the old impl goes; its now-unreferenced CAS blob is swept; the kept
    // impl's blob (nlink 2: impl + cas) survives.
    let (plan, _) = purge_plan(&root, &cwd, 30);
    let (dirs, blobs, blob_bytes) = purge_apply(&root, &plan).unwrap();
    assert_eq!((dirs, blobs), (1, 1));
    assert_eq!(blob_bytes, b"purge-me-bytes".len() as u64);
    assert!(!spec_dir(&root, &addr).join(&old_id).exists());
    verify_integrity(&spec_dir(&root, &addr2).join(&new_id)).unwrap();
}

#[test]
fn materialize_refuses_corrupt_impl() {
    let root = tempdir();
    let obit = tempdir().join("g.obit");
    std::fs::create_dir_all(&obit).unwrap();
    std::fs::write(obit.join("m.bin"), b"good").unwrap();
    let members = dir_members(&obit).unwrap();
    let impl_id = impl_id_of(&members);
    let addr = "e".repeat(64);
    let entry = publish_impl_from_dir(
        &root,
        &addr,
        &impl_id,
        &obit,
        &members,
        &json!({"impl_id": impl_id}),
    )
    .unwrap();
    std::fs::write(entry.join("m.bin"), b"tampered").unwrap();
    let dest = tempdir().join("g.obit");
    let err = materialize(&entry, &dest).unwrap_err();
    assert!(
        err.contains("mismatch"),
        "corruption must refuse loudly: {err}"
    );
    assert!(
        !dest.exists(),
        "nothing may be materialized from a corrupt entry"
    );
}
