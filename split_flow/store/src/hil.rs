//! hil.rs — HIL verdicts as store provenance.
//!
//! `sstore hil record` appends to an append-only `hil.json` sidecar (a JSON array, the
//! oracle.json pattern) in the measured BIND package: {verdict, board, host, date,
//! test_cmd, flashed_bit_sha256, package_bit_sha256, idcode_patched, bind_action_key}.
//! THE GUARD that makes a record meaningful: `bind.bit` is run-nonced (header timestamp),
//! so the package member sha is the ONLY stable address for a flashed bitstream — the
//! record is written only when the given bit's sha equals the package's `bind.bit` member
//! sha OR the sha of its flash-boundary IDCODE patch (bits are compiled 50t;
//! mega_tester.idcode patches a temp copy at flash time — the SAME equivalence table,
//! tools/mega-tester/mega_tester/idcode_equiv.json, drives both sides). Any other delta
//! refuses loudly and records NOTHING (a verdict attached to unknown bytes would poison
//! the store).
//!
//! A FAIL verdict is as recordable as a PASS: the store must not remember only successes.
//! Gen-level "flown in N passing binds" is a QUERY over bind packages
//! (`sstore hil list --gen-impl`), never denormalized onto gen impls.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::spec;

const BIND: &str = "build/opensstore-bind";

pub struct RecordArgs {
    pub store_root: PathBuf,
    /// repo root — locates the shared IDCODE equivalence table (one source of truth
    /// with the python flash boundary).
    pub repo_root: PathBuf,
    /// bind_action_key; None = read it from the live slot's bind_stats.json.
    pub key: Option<String>,
    pub verdict: String, // "PASS" | "FAIL"
    pub board: String,
    /// where the board was physically attached (the remote-HIL branch passes
    /// SHORTSHIFT_BOARD_HOST; local flights default to this hostname).
    pub board_host: Option<String>,
    /// the bitstream that was actually flashed (its sha must match the package member).
    pub bit_path: PathBuf,
    pub test_cmd: String,
}

/// Record one flight. Returns a human line on success.
pub fn record(a: &RecordArgs) -> Result<String, String> {
    if a.verdict != "PASS" && a.verdict != "FAIL" {
        return Err(format!(
            "verdict must be PASS or FAIL, got {:?} (a FAIL is recorded just like a PASS)",
            a.verdict
        ));
    }
    let key = match &a.key {
        Some(k) => k.clone(),
        None => {
            let stats: Value = serde_json::from_slice(
                &std::fs::read(format!("{BIND}/bind_stats.json"))
                    .map_err(|e| format!("no {BIND}/bind_stats.json (and no --key): {e}"))?,
            )
            .map_err(|e| format!("bad bind_stats.json: {e}"))?;
            stats
                .get("bind_action_key")
                .and_then(|v| v.as_str())
                .ok_or("bind_stats.json has no bind_action_key (stale build? rebuild)")?
                .to_string()
        }
    };
    let pkg_dir = a.store_root.join("actions").join("bind").join(&key);
    let man: Value =
        serde_json::from_slice(&std::fs::read(pkg_dir.join("manifest.json")).map_err(|e| {
            format!(
                "bind package {}… not found under {}: {e}",
                &key[..16],
                pkg_dir.display()
            )
        })?)
        .map_err(|e| format!("bad bind package manifest: {e}"))?;

    // ── THE sha guard: the given bit must BE the package's bind.bit — either verbatim
    // or through the flash boundary's IDCODE patch: the same equivalence
    // table the mega-tester applies is replayed here on the MEMBER bytes, so the
    // physically-flashed sha is known exactly. Any other delta refuses.
    let want = man["members"]
        .get("bind.bit")
        .and_then(|v| v.as_str())
        .ok_or("bind package manifest has no bind.bit member")?;
    let given = spec::sha256_file(&a.bit_path)
        .map_err(|e| format!("flashed bit {} unreadable: {e}", a.bit_path.display()))?;
    let member_bytes = std::fs::read(pkg_dir.join("bind.bit"))
        .map_err(|e| format!("package bind.bit unreadable: {e}"))?;
    // sha of patch(member), when an equivalence applies (None = member flies verbatim)
    let patched = idcode_patched_bytes(&a.repo_root, &member_bytes)?;
    let patched_sha = patched.as_deref().map(spec::sha256_bytes);
    let (flashed, idcode_patched) = if given == want {
        // given the artifact itself: the flash boundary patches iff an equivalence
        // applies, so the physically-flashed sha is the patched one when it exists.
        match &patched_sha {
            Some(ps) => (ps.clone(), true),
            None => (given.clone(), false),
        }
    } else if patched_sha.as_deref() == Some(given.as_str()) {
        // given an already-patched copy
        (given.clone(), true)
    } else {
        return Err(format!(
            "flashed bit sha {}… matches neither package {}…'s bind.bit member {}… nor \
             its flash-boundary IDCODE patch{} — REFUSING to record (bind.bit is \
             run-nonced; a verdict on unknown bytes would poison the store). \
             Rebuild/materialize so the flashed artifact matches a published package.",
            &given[..16],
            &key[..16],
            &want[..16],
            patched_sha
                .as_deref()
                .map(|p| format!(" ({}…)", &p[..16]))
                .unwrap_or_else(|| " (no equivalence applies)".into()),
        ));
    };

    let host = match &a.board_host {
        Some(h) => h.clone(),
        None => crate::exec::runner::hostname().unwrap_or_else(|| "?".into()),
    };
    let rec = json!({
        "schema": 1,
        "verdict": a.verdict,
        "board": a.board,
        "host": host,
        "date": date_utc(),
        "timestamp": unix_now(),
        "test_cmd": a.test_cmd,
        // the bytes that physically hit the die vs the store artifact:
        // idcode_patched says the flash boundary rewrote the IDCODE word between them.
        "flashed_bit_sha256": flashed,
        "package_bit_sha256": want,
        "idcode_patched": idcode_patched,
        "bind_action_key": key,
        "sstore_version": env!("CARGO_PKG_VERSION"),
    });
    let appended = append_hil_sidecar(&pkg_dir, &rec)?;
    Ok(format!(
        "[sstore hil] {} {} on {} ({}) -> package {}… ({})",
        a.verdict,
        a.board,
        host_of(&rec),
        rec["date"].as_str().unwrap_or("?"),
        &key[..16],
        if appended {
            "recorded"
        } else {
            "already recorded — identical flight signature"
        },
    ))
}

fn host_of(rec: &Value) -> String {
    rec["host"].as_str().unwrap_or("?").to_string()
}

/// Replay the flash boundary's IDCODE patch on `bits`: if the bitstream's
/// IDCODE matches an equivalence source in the SHARED table
/// (tools/mega-tester/mega_tester/idcode_equiv.json — one source of truth with
/// mega_tester.idcode), return the patched bytes (IDCODE word + equal-length ascii part
/// string); None when no equivalence applies (the bit flies verbatim). A missing/broken
/// table is an error — guessing here would let unknown bytes into the record.
fn idcode_patched_bytes(repo_root: &Path, bits: &[u8]) -> Result<Option<Vec<u8>>, String> {
    // the scrape lives in parse.rs; only the table decision stays here
    let Some((word_off, idcode)) = crate::parse::find_idcode(bits) else {
        return Ok(None); // no IDCODE write — nothing the flash boundary would patch
    };

    let table_path = repo_root.join("tools/mega-tester/mega_tester/idcode_equiv.json");
    let table: Value = serde_json::from_slice(&std::fs::read(&table_path).map_err(|e| {
        format!(
            "IDCODE equivalence table {} unreadable: {e}",
            table_path.display()
        )
    })?)
    .map_err(|e| format!("bad IDCODE equivalence table: {e}"))?;

    for eq in table["equivalences"].as_array().into_iter().flatten() {
        if eq["from_idcode"].as_str() != Some(idcode.as_str()) {
            continue;
        }
        let to = eq["to_idcode"]
            .as_str()
            .ok_or("equivalence missing to_idcode")?;
        let from_part = eq["from_part"]
            .as_str()
            .ok_or("equivalence missing from_part")?;
        let to_part = eq["to_part"]
            .as_str()
            .ok_or("equivalence missing to_part")?;
        if to.len() != 8 || from_part.len() != to_part.len() {
            return Err("IDCODE equivalence table invalid (idcode/part lengths)".into());
        }
        let mut out = bits.to_vec();
        for (k, byte) in (0..8)
            .step_by(2)
            .map(|j| u8::from_str_radix(&to[j..j + 2], 16))
            .enumerate()
        {
            out[word_off + k] = byte.map_err(|e| format!("bad to_idcode hex: {e}"))?;
        }
        // equal-length ascii part-string replace, everywhere it appears (cosmetic header)
        let (src, dst) = (from_part.as_bytes(), to_part.as_bytes());
        let mut j = 0;
        while j + src.len() <= out.len() {
            if &out[j..j + src.len()] == src {
                out[j..j + src.len()].copy_from_slice(dst);
                j += src.len();
            } else {
                j += 1;
            }
        }
        return Ok(Some(out));
    }
    Ok(None)
}

/// Append to the hil.json sidecar array (append-only: existing entries are never
/// rewritten). A record with an identical FLIGHT SIGNATURE (verdict, flashed sha, board,
/// host, test_cmd) to an existing entry is skipped — re-running the same passing test on
/// the same bytes adds no information; a changed verdict (or bytes/board/host) is a NEW
/// fact and appends. Returns whether a new entry landed.
pub fn append_hil_sidecar(pkg_dir: &Path, rec: &Value) -> Result<bool, String> {
    let path = pkg_dir.join("hil.json");
    let mut arr: Vec<Value> = match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| format!("existing sidecar {} is not valid JSON: {e}", path.display()))?,
        Err(_) => Vec::new(),
    };
    let sig = |r: &Value| {
        (
            r["verdict"].as_str().map(String::from),
            r["flashed_bit_sha256"].as_str().map(String::from),
            r["board"].as_str().map(String::from),
            r["host"].as_str().map(String::from),
            r["test_cmd"].as_str().map(String::from),
        )
    };
    if arr.iter().any(|r| sig(r) == sig(rec)) {
        return Ok(false);
    }
    arr.push(rec.clone());
    let tmp = pkg_dir.join(".hil.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Array(arr)).unwrap())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(true)
}

/// `sstore hil list [--gen-impl <impl_id>]`: verdicts across the bind-package store with
/// denominators; with --gen-impl, the DERIVED flight history of one gen impl (the
/// passing binds whose recorded gen_selection contained it — a query, never denormalized).
pub fn list(store_root: &Path, gen_impl: Option<&str>) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    let ns = store_root.join("actions").join("bind");
    let mut total = 0usize;
    let mut with_verdicts = 0usize;
    let mut gen_hits: Vec<String> = Vec::new();
    let mut gen_scanned = 0usize;

    let mut pkgs: Vec<PathBuf> = std::fs::read_dir(&ns)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    pkgs.sort();
    for pkg in &pkgs {
        total += 1;
        let key = pkg
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let verdicts: Vec<Value> = std::fs::read(pkg.join("hil.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // the gen containment question reads the package's OWN bind_stats member
        // (gen_selection impl_ids, recorded at solve time).
        let contained: Vec<String> = std::fs::read(pkg.join("bind_stats.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|s| {
                s.get("gen_selection")?
                    .get("partitions")?
                    .as_object()
                    .map(|m| {
                        m.values()
                            .filter_map(|p| {
                                p.get("impl_id").and_then(|i| i.as_str()).map(String::from)
                            })
                            .collect()
                    })
            })
            .unwrap_or_default();

        if let Some(want) = gen_impl {
            if contained.iter().any(|i| i == want) {
                gen_scanned += 1;
                for v in &verdicts {
                    if v["verdict"].as_str() == Some("PASS") {
                        gen_hits.push(format!(
                            "    PASS in bind {}… ({} on {}, {})",
                            &key[..16],
                            v["board"].as_str().unwrap_or("?"),
                            v["host"].as_str().unwrap_or("?"),
                            v["date"].as_str().unwrap_or("?")
                        ));
                    }
                }
            }
            continue;
        }
        if verdicts.is_empty() {
            continue;
        }
        with_verdicts += 1;
        let _ = writeln!(out, "[sstore hil] package {}…", &key[..16]);
        for v in &verdicts {
            let _ = writeln!(
                out,
                "    {} {} on {} ({})  bit={}…  cmd: {}",
                v["verdict"].as_str().unwrap_or("?"),
                v["board"].as_str().unwrap_or("?"),
                v["host"].as_str().unwrap_or("?"),
                v["date"].as_str().unwrap_or("?"),
                v["flashed_bit_sha256"]
                    .as_str()
                    .map(|s| &s[..16])
                    .unwrap_or("?"),
                v["test_cmd"].as_str().unwrap_or("?"),
            );
        }
    }
    match gen_impl {
        Some(want) => {
            for line in &gen_hits {
                let _ = writeln!(out, "{line}");
            }
            let _ = writeln!(
                out,
                "[sstore hil] gen impl {}…: flown in {} passing bind(s) \
                 ({} bind package(s) contained it, {} package(s) in store)",
                &want[..16.min(want.len())],
                gen_hits.len(),
                gen_scanned,
                total
            );
        }
        None => {
            let _ = writeln!(
                out,
                "[sstore hil] {} of {} bind package(s) carry verdicts",
                with_verdicts, total
            );
        }
    }
    Ok(out)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn date_utc() -> String {
    // reuse the oracle's chrono-free date derivation
    crate::pipeline::oracle::date_utc_from(unix_now() as u64)
}

#[cfg(test)]
#[path = "tests/hil_tests.rs"]
mod tests;
