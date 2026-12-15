//! Unit tests for `hil.rs`.

use super::*;

fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sstore-hil-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture_pkg(root: &Path, key: &str, bit: &[u8]) -> PathBuf {
    let pkg = root.join("actions").join("bind").join(key);
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("bind.bit"), bit).unwrap();
    let sha = spec::sha256_bytes(bit);
    std::fs::write(
        pkg.join("manifest.json"),
        serde_json::to_vec(&json!({"bind_action_key": key, "members": {"bind.bit": sha}})).unwrap(),
    )
    .unwrap();
    pkg
}

fn args(root: &Path, key: &str, bit: &Path, verdict: &str) -> RecordArgs {
    RecordArgs {
        store_root: root.to_path_buf(),
        // fixture bits carry no IDCODE write, so the table is never consulted here;
        // the patched-path tests below build their own table under a fake repo root.
        repo_root: root.to_path_buf(),
        key: Some(key.to_string()),
        verdict: verdict.into(),
        board: "basys3".into(),
        board_host: Some("test-host".into()),
        bit_path: bit.to_path_buf(),
        test_cmd: "test.py --bitstream x".into(),
    }
}

#[test]
fn sha_guard_refuses_and_records_nothing() {
    let td = tempdir();
    let key = "k".repeat(64);
    let pkg = fixture_pkg(&td, &key, b"the-flashed-bytes");
    let wrong = td.join("other.bit");
    std::fs::write(&wrong, b"DIFFERENT-nonce-bytes").unwrap();
    let err = record(&args(&td, &key, &wrong, "PASS")).unwrap_err();
    assert!(err.contains("REFUSING"), "{err}");
    assert!(
        !pkg.join("hil.json").exists(),
        "a refused record must write NOTHING"
    );
}

#[test]
fn pass_and_fail_both_record_and_appends_preserve_history() {
    let td = tempdir();
    let key = "k".repeat(64);
    let pkg = fixture_pkg(&td, &key, b"bits-v1");
    let bit = pkg.join("bind.bit");
    // FAIL first (failures are provenance too), then a PASS appends
    record(&args(&td, &key, &bit, "FAIL")).unwrap();
    record(&args(&td, &key, &bit, "PASS")).unwrap();
    let arr: Vec<Value> =
        serde_json::from_slice(&std::fs::read(pkg.join("hil.json")).unwrap()).unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["verdict"], json!("FAIL"));
    assert_eq!(arr[1]["verdict"], json!("PASS"));
    assert_eq!(arr[1]["board"], json!("basys3"));
    assert_eq!(arr[1]["host"], json!("test-host"));
    // identical flight signature -> idempotent skip (no duplicate entry)
    let msg = record(&args(&td, &key, &bit, "PASS")).unwrap();
    assert!(msg.contains("already recorded"), "{msg}");
    let arr: Vec<Value> =
        serde_json::from_slice(&std::fs::read(pkg.join("hil.json")).unwrap()).unwrap();
    assert_eq!(arr.len(), 2, "same flight signature must not duplicate");
    // a bad verdict token is rejected outright
    assert!(record(&args(&td, &key, &bit, "MAYBE")).is_err());
}

/// A minimal 50t-style fixture bit + the shared-table shape.
fn fixture_bit_50t() -> Vec<u8> {
    let mut bits = b"head xc7a50tcpg236-1 head".to_vec();
    bits.extend_from_slice(&crate::parse::IDCODE_CMD);
    bits.extend_from_slice(&[0x03, 0x62, 0xc0, 0x93]);
    bits.extend_from_slice(b"fabric-words");
    bits
}

fn fixture_repo_with_table() -> PathBuf {
    let repo = tempdir();
    let dir = repo.join("tools/mega-tester/mega_tester");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("idcode_equiv.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "boards": {"basys3": {"die_idcode": "0362d093"}},
            "equivalences": [{
                "from_idcode": "0362c093", "to_idcode": "0362d093",
                "from_part": "xc7a50tcpg236-1", "to_part": "xc7a35tcpg236-1",
            }],
        }))
        .unwrap(),
    )
    .unwrap();
    repo
}

#[test]
fn idcode_patch_rewrites_word_and_part_string_only() {
    let repo = fixture_repo_with_table();
    let bits = fixture_bit_50t();
    let out = idcode_patched_bytes(&repo, &bits)
        .unwrap()
        .expect("equivalence applies");
    assert_eq!(out.len(), bits.len(), "patch must never shift bytes");
    let i = out
        .windows(4)
        .position(|w| w == crate::parse::IDCODE_CMD)
        .unwrap();
    assert_eq!(&out[i + 4..i + 8], &[0x03, 0x62, 0xd0, 0x93]);
    assert!(out.windows(15).any(|w| w == b"xc7a35tcpg236-1"));
    assert!(!out.windows(15).any(|w| w == b"xc7a50tcpg236-1"));
    // fabric words untouched
    assert!(out.ends_with(b"fabric-words"));
    // an unknown IDCODE gets NO patch (never blind-patch arbitrary parts)
    let mut other = bits.clone();
    let j = other
        .windows(4)
        .position(|w| w == crate::parse::IDCODE_CMD)
        .unwrap();
    other[j + 4..j + 8].copy_from_slice(&[0x01, 0x23, 0x45, 0x67]);
    assert!(idcode_patched_bytes(&repo, &other).unwrap().is_none());
    // no IDCODE write at all -> None without touching the table
    assert!(idcode_patched_bytes(&repo, b"no command here")
        .unwrap()
        .is_none());
}

#[test]
fn guard_accepts_patched_flash_and_records_idcode_patched() {
    let repo = fixture_repo_with_table();
    let key = "k".repeat(64);
    let pkg = fixture_pkg(&repo, &key, &fixture_bit_50t());
    let bit = pkg.join("bind.bit");
    let mut a = args(&repo, &key, &bit, "PASS");
    a.repo_root = repo.clone();
    record(&a).unwrap();
    let arr: Vec<Value> =
        serde_json::from_slice(&std::fs::read(pkg.join("hil.json")).unwrap()).unwrap();
    let rec = &arr[0];
    assert_eq!(rec["idcode_patched"], json!(true));
    let member_sha = spec::sha256_bytes(&fixture_bit_50t());
    assert_eq!(
        rec["package_bit_sha256"].as_str(),
        Some(member_sha.as_str())
    );
    // flashed sha = sha(patch(member)) — what physically hit the die
    let patched = idcode_patched_bytes(&repo, &fixture_bit_50t())
        .unwrap()
        .unwrap();
    assert_eq!(
        rec["flashed_bit_sha256"].as_str(),
        Some(spec::sha256_bytes(&patched).as_str())
    );
    // an already-patched copy is also accepted, idempotent
    let pre = repo.join("exp_patched.bit");
    std::fs::write(&pre, &patched).unwrap();
    let mut a2 = args(&repo, &key, &pre, "PASS");
    a2.repo_root = repo.clone();
    let msg = record(&a2).unwrap();
    assert!(msg.contains("already recorded"), "{msg}");
    // unknown bytes still refuse
    let bad = repo.join("bad.bit");
    std::fs::write(&bad, b"garbage").unwrap();
    let mut a3 = args(&repo, &key, &bad, "PASS");
    a3.repo_root = repo.clone();
    let err = record(&a3).unwrap_err();
    assert!(err.contains("REFUSING"), "{err}");
}

/// `hil list` — denominators over the package store, and a gen impl's flight
/// history DERIVED from each package's own bind_stats gen_selection (a query, never
/// denormalized).
#[test]
fn list_reports_denominators_and_derived_gen_flight_history() {
    let td = tempdir();
    let key = "c".repeat(64);
    let pkg = fixture_pkg(&td, &key, b"nonced-bitstream-bytes");
    let gen_impl = "9".repeat(64);
    // the package's own bind_stats member carries which gen impls it flew
    std::fs::write(
        pkg.join("bind_stats.json"),
        serde_json::to_vec(&json!({
            "bind_action_key": key,
            "gen_selection": {"partitions": {"genA": {"impl_id": gen_impl}}},
        }))
        .unwrap(),
    )
    .unwrap();
    // a second package with no verdicts keeps the denominator honest
    fixture_pkg(&td, &"d".repeat(64), b"other-bits");

    record(&args(&td, &key, &pkg.join("bind.bit"), "FAIL")).unwrap();
    record(&args(&td, &key, &pkg.join("bind.bit"), "PASS")).unwrap();

    let out = list(&td, None).unwrap();
    assert!(
        out.contains("1 of 2 bind package(s) carry verdicts"),
        "{out}"
    );
    assert!(out.contains("PASS basys3 on test-host"), "{out}");
    assert!(out.contains("FAIL basys3 on test-host"), "{out}");

    // flight history of the flown impl: derived from the packages' bind_stats
    let out = list(&td, Some(&gen_impl)).unwrap();
    assert!(out.contains("flown in 1 passing bind(s)"), "{out}");
    assert!(
        out.contains("1 bind package(s) contained it, 2 package(s) in store"),
        "{out}"
    );
    // an impl no package flew: zero hits, full denominators still reported
    let out = list(&td, Some(&"0".repeat(64))).unwrap();
    assert!(out.contains("flown in 0 passing bind(s)"), "{out}");
    assert!(
        out.contains("0 bind package(s) contained it, 2 package(s) in store"),
        "{out}"
    );
}
