//! store.rs — store layout, atomic publish, query, integrity, purge.
//!
//! Layout (many impls coexist under one spec):
//!   <root>/<spec_address>/<impl_id>/            one impl entry, a directory of loose files
//!   <root>/<spec_address>/<impl_id>/impl.json   the impl record (see resolve::ImplRecord)
//!   <root>/<spec_address>/<impl_id>/manifest.json  member sha256s + recorded spec_address
//!
//! The spec address is the DIRECTORY name; integrity cross-checks the manifest's recorded
//! address against the dir it sits in.

/// The selection policy over what this module stores: store produces impl records,
/// resolve ranks them, and cli.rs wires the two.
pub mod resolve;

use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::spec::sha256_file;

pub fn spec_dir(root: &Path, spec_address: &str) -> PathBuf {
    root.join(spec_address)
}

/// The impl-entry directories under a spec, sorted (deterministic listing regardless of the
/// filesystem's directory order — the policy layer relies on a stable input set).
pub fn list_impl_dirs(root: &Path, spec_address: &str) -> Vec<PathBuf> {
    let d = spec_dir(root, spec_address);
    let mut out: Vec<PathBuf> = match std::fs::read_dir(&d) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join("impl.json").is_file())
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort();
    out
}

/// Read every impl record under a spec. Malformed records are skipped (a half-written entry
/// must never be selectable); the caller sees only well-formed impls. The oracle
/// sidecar (`oracle.json`, an append-only ARRAY of oracle records living beside impl.json —
/// never inside it) is folded in under `"oracle_sidecar"` so the fitness layer can rank
/// oracle-verified impls without a second store walk; impl.json itself is never rewritten.
/// hil.json is DELIBERATELY not folded here: gen impls are recorded-only — a
/// gen's flight history lives on the bind packages that flew it (`sstore hil list
/// --gen-impl`), never as a gen-level rank input.
pub fn read_impls(root: &Path, spec_address: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for dir in list_impl_dirs(root, spec_address) {
        if let Ok(bytes) = std::fs::read(dir.join("impl.json")) {
            if let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) {
                if let Ok(sc) = std::fs::read(dir.join("oracle.json")) {
                    if let Ok(arr) = serde_json::from_slice::<Value>(&sc) {
                        v["oracle_sidecar"] = arr;
                    }
                }
                out.push(v);
            }
        }
    }
    out
}

/// The impl members of a build-produced obit DIRECTORY: {name: sha256} of every regular file.
/// Also the impl_id input: impl_id = canonical hash of this map ("hash of member
/// sha256s") — two builds that produced byte-identical artifacts share an impl_id, so a
/// republish is naturally idempotent.
pub fn dir_members(dir: &Path) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            return Err(format!(
                "obit member {} is not a regular file (obits are flat)",
                p.display()
            ));
        }
        let name = e.file_name().to_string_lossy().into_owned();
        out.insert(name, sha256_file(&p).map_err(|e| e.to_string())?);
    }
    if out.is_empty() {
        return Err(format!("{}: empty obit dir", dir.display()));
    }
    Ok(out)
}

pub fn impl_id_of(members: &std::collections::BTreeMap<String, String>) -> String {
    let map: serde_json::Map<String, Value> = members
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    crate::spec::canonical_hash(&Value::Object(map))
}

// ── content-addressed dedup: hardlink-on-publish ─────────────────────────────────────────────
// Byte-identical members are common across impls. The CAS at
// `<root>/.cas/<sha[..2]>/<sha>` holds one inode per distinct content; publishes hardlink to
// it instead of copying. INVARIANT: hardlinks exist ONLY inside .sstore — build/ files are
// never linked into the store (a later in-place rewrite there would corrupt every link), and
// materialization always fs::copy's OUT into fresh paths, so build/ trees stay independent.

fn cas_path(root: &Path, sha: &str) -> PathBuf {
    root.join(".cas").join(&sha[..2]).join(sha)
}

/// Per-publish dedup accounting (a "deduplicated" claim needs its denominator).
#[derive(Default)]
pub struct DedupStats {
    pub members: usize,
    pub hardlinked: usize,
    pub bytes_total: u64,
    pub bytes_shared: u64,
}

impl DedupStats {
    pub fn report(&self, what: &str) {
        if self.hardlinked > 0 {
            println!(
                "[sstore dedup] {what}: {} of {} members hardlinked ({} of {} bytes shared)",
                self.hardlinked, self.members, self.bytes_shared, self.bytes_total
            );
        }
    }
}

/// Place one member at `dest` (inside the store), deduplicating byte-identical content:
/// a CAS hit hardlinks (no new bytes); a miss copies `src` in and seeds the CAS with a
/// hardlink to the fresh store file. Every failure degrades to a plain copy — dedup is an
/// optimization, never a correctness dependency. Returns whether the member was hardlinked.
pub fn place_member_dedup(
    root: &Path,
    sha: &str,
    src: &Path,
    dest: &Path,
    stats: &mut DedupStats,
) -> Result<(), String> {
    let size = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    stats.members += 1;
    stats.bytes_total += size;
    let cas = cas_path(root, sha);
    if cas.is_file() {
        if std::fs::hard_link(&cas, dest).is_ok() {
            stats.hardlinked += 1;
            stats.bytes_shared += size;
            return Ok(());
        }
        // e.g. cross-device store layout or a link-count limit: fall through to copy
    }
    std::fs::copy(src, dest).map_err(|e| format!("member {}: {e}", dest.display()))?;
    // seed the CAS from the STORE-side file (never from build/ — see invariant above).
    // A racer seeding the same sha first is fine (identical content by construction).
    if let Some(parent) = cas.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::hard_link(dest, &cas);
    Ok(())
}

// ── shared package assembly ────────────────────────────────────────────────────────
// One tmp→members→manifest→atomic-rename core for the four publishers (gen impl / bind /
// frontend / oracle) and one verify-shas core for the materializers; callers keep only
// their policy (existing-key handling, copy-out shape, manifest extras).

/// One package member: a file placed via the CAS dedup (sha precomputed when the caller
/// already has it), or verbatim bytes for a record that is ALSO a manifested member (the
/// oracle's oracle.json — unique per run, so it skips the CAS and the dedup stats).
pub enum MemberSource {
    File { src: PathBuf, sha: Option<String> },
    Bytes(Vec<u8>),
}

/// Assemble `<parent>/<key>` atomically: members placed (CAS-deduped files), a manifest of
/// `{…extra, "members": {name: sha}}` (serde's sorted map ⇒ byte-stable), plus record
/// files beside the manifest (NOT manifested — impl.json). Returns (dir, created); a lost
/// publish race resolves to the existing dir — every caller's key is a content/input
/// hash, so the racer's package is identical.
pub(crate) fn publish_package(
    store_root: &Path,
    parent: &Path,
    key: &str,
    members: &[(String, MemberSource)],
    extra_manifest: serde_json::Map<String, Value>,
    records: &[(String, Vec<u8>)],
    dedup_label: &str,
) -> Result<(PathBuf, bool), String> {
    let final_dir = parent.join(key);
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = parent.join(format!(".{key}.tmp"));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;

    let mut shas = serde_json::Map::new();
    let mut dedup = DedupStats::default();
    for (name, source) in members {
        let sha = match source {
            MemberSource::File { src, sha } => {
                let sha = match sha {
                    Some(s) => s.clone(),
                    None => sha256_file(src).map_err(|e| format!("member {name}: {e}"))?,
                };
                place_member_dedup(store_root, &sha, src, &tmp.join(name), &mut dedup)
                    .map_err(|e| format!("copy member {name}: {e}"))?;
                sha
            }
            MemberSource::Bytes(bytes) => {
                std::fs::write(tmp.join(name), bytes).map_err(|e| format!("member {name}: {e}"))?;
                crate::spec::sha256_bytes(bytes)
            }
        };
        shas.insert(name.clone(), Value::String(sha));
    }
    dedup.report(dedup_label);

    let mut manifest = extra_manifest;
    manifest.insert("members".into(), Value::Object(shas));
    std::fs::write(
        tmp.join("manifest.json"),
        serde_json::to_vec_pretty(&Value::Object(manifest)).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    for (name, bytes) in records {
        std::fs::write(tmp.join(name), bytes).map_err(|e| format!("record {name}: {e}"))?;
    }

    match std::fs::rename(&tmp, &final_dir) {
        Ok(()) => Ok((final_dir, true)),
        Err(_) if final_dir.is_dir() => {
            let _ = std::fs::remove_dir_all(&tmp);
            Ok((final_dir, false))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Read a package manifest and verify every member's on-disk sha256 — the shared front
/// half of every materializer (a corrupt package refuses loudly, nothing half-copied).
/// Returns the verified `members` map; the copy-out SHAPE stays with the caller.
pub(crate) fn read_verified_manifest(
    pkg_dir: &Path,
    what: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let man: Value = serde_json::from_slice(
        &std::fs::read(pkg_dir.join("manifest.json"))
            .map_err(|e| format!("cannot read {what} manifest: {e}"))?,
    )
    .map_err(|e| format!("bad {what} manifest: {e}"))?;
    let members = man["members"]
        .as_object()
        .ok_or_else(|| format!("{what} manifest missing members"))?;
    for (name, want) in members {
        let want = want.as_str().ok_or("member sha not a string")?;
        let got = sha256_file(&pkg_dir.join(name))
            .map_err(|e| format!("{what} member {name} unreadable: {e}"))?;
        if got != want {
            return Err(format!(
                "{what} member {name} sha mismatch (corrupt): {got} != {want}"
            ));
        }
    }
    Ok(members.clone())
}

/// Publish an impl entry from a build-produced obit directory. `manifest.json` (member shas
/// + recorded spec_address) and `impl.json` (the record) sit NEXT TO the members;
/// materialization skips them, so the obit round-trips byte-identical. An already-present
/// impl_id keeps its members but MERGES the new record's seeds: impl_id is a pure content
/// hash, so it is the SAME artifact — possibly (re)produced under a different seed (tiny
/// designs converge byte-identically across seeds), and dropping that seed would make a
/// seed-constrained caller re-build the same bytes forever.
pub fn publish_impl_from_dir(
    root: &Path,
    spec_address: &str,
    impl_id: &str,
    obit_dir: &Path,
    members: &std::collections::BTreeMap<String, String>,
    record: &Value,
) -> Result<PathBuf, String> {
    let sdir = spec_dir(root, spec_address);
    if sdir.join(impl_id).is_dir() {
        merge_seeds(&sdir.join(impl_id), record)?;
        return Ok(sdir.join(impl_id));
    }
    let sources: Vec<(String, MemberSource)> = members
        .iter()
        .map(|(name, sha)| {
            (
                name.clone(),
                MemberSource::File {
                    src: obit_dir.join(name),
                    sha: Some(sha.clone()),
                },
            )
        })
        .collect();
    let mut extra = serde_json::Map::new();
    extra.insert("spec_address".into(), Value::String(spec_address.into()));
    extra.insert("impl_id".into(), Value::String(impl_id.into()));
    let record_bytes = serde_json::to_vec_pretty(record).unwrap();
    let (dir, created) = publish_package(
        root,
        &sdir,
        impl_id,
        &sources,
        extra,
        &[("impl.json".into(), record_bytes)],
        "gen impl",
    )?;
    if !created {
        // lost a publish race to an identical impl_id — same content by construction,
        // but the racer's seeds must still land (see the early-return path above).
        merge_seeds(&dir, record)?;
    }
    Ok(dir)
}

/// Union `record`'s `seeds` into the existing impl.json's `seeds` (atomic tmp+rename). The
/// rest of the existing record is kept — it describes the same bytes; only the set of seeds
/// known to reproduce them grows.
fn merge_seeds(impl_dir: &Path, record: &Value) -> Result<(), String> {
    let new_seeds = match record.get("seeds").and_then(|s| s.as_array()) {
        Some(a) => a.clone(),
        None => return Ok(()),
    };
    let path = impl_dir.join("impl.json");
    let mut existing: Value = serde_json::from_slice(
        &std::fs::read(&path).map_err(|e| format!("read impl.json for seed merge: {e}"))?,
    )
    .map_err(|e| format!("bad impl.json: {e}"))?;
    let cur = existing
        .get("seeds")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let mut merged = cur.clone();
    for s in new_seeds {
        if !merged.contains(&s) {
            merged.push(s);
        }
    }
    if merged == cur {
        return Ok(());
    }
    existing["seeds"] = Value::Array(merged);
    let tmp = impl_dir.join(".impl.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&existing).unwrap())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

// ── purge / GC ───────────────────────────────────────────────────────────────────────────────

/// One purge candidate, with the evidence for WHY it qualifies.
pub struct PurgeItem {
    pub path: PathBuf,
    pub bytes: u64,
    pub age_days: u64,
    pub age_basis: &'static str, // "impl.json timestamp" | "dir mtime"
}

/// The purge plan: candidates vs totals (a deletion claim needs its denominator).
#[derive(Default)]
pub struct PurgePlan {
    pub impls: Vec<PurgeItem>,
    pub impl_total: usize,
    pub actions: Vec<PurgeItem>,
    pub action_total: usize,
    pub bytes_total: u64,
    pub locked_kept: usize,
}

fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                total += dir_bytes(&p);
            } else if let Ok(m) = p.symlink_metadata() {
                total += m.len();
            }
        }
    }
    total
}

/// The two store surfaces purge walks (gen impls / action packages) — selects which
/// counters + candidate list an entry lands in.
enum PurgeKind {
    Impl,
    Action,
}

impl PurgePlan {
    /// Assess ONE store entry against the policy: count it, honour the lockfile pin,
    /// and file it as a candidate when old enough. Shared by both walks.
    fn consider(
        &mut self,
        kind: PurgeKind,
        dir: std::path::PathBuf,
        secs: u64,
        basis: &'static str,
        pinned: &std::collections::HashSet<String>,
        older_than_days: u64,
    ) {
        let name = dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        match kind {
            PurgeKind::Impl => self.impl_total += 1,
            PurgeKind::Action => self.action_total += 1,
        }
        if pinned.contains(&name) {
            self.locked_kept += 1;
            return;
        }
        let bytes = dir_bytes(&dir);
        self.bytes_total += bytes;
        let age_days = age_days_of(secs);
        if age_days >= older_than_days {
            let item = PurgeItem {
                path: dir,
                bytes,
                age_days,
                age_basis: basis,
            };
            match kind {
                PurgeKind::Impl => self.impls.push(item),
                PurgeKind::Action => self.actions.push(item),
            }
        }
    }
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn age_days_of(secs: u64) -> u64 {
    unix_now_secs().saturating_sub(secs) / 86400
}

/// The lockfile shape purge honours: `sstore.lock` beside the store —
/// `{"gen_impl_ids": [...], "action_keys": [...]}`. No lockfile ⇒ nothing is pinned; purge
/// says so explicitly rather than silently treating everything as unreferenced.
fn read_lockfile(cwd: &Path) -> (std::collections::HashSet<String>, bool) {
    let mut pinned = std::collections::HashSet::new();
    let Ok(bytes) = std::fs::read(cwd.join("sstore.lock")) else {
        return (pinned, false);
    };
    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
        pinned.extend(
            ["gen_impl_ids", "action_keys"]
                .iter()
                .flat_map(|key| v.get(key).and_then(|a| a.as_array()).into_iter().flatten())
                .filter_map(|id| id.as_str().map(String::from)),
        );
    }
    (pinned, true)
}

/// Build the purge plan: gen impls whose recorded timestamp (impl.json; dir mtime fallback)
/// and action packages whose dir mtime are older than `older_than_days`, excluding anything
/// a lockfile pins. Pure read — the caller decides whether to apply.
pub fn purge_plan(root: &Path, cwd: &Path, older_than_days: u64) -> (PurgePlan, bool) {
    let (pinned, had_lockfile) = read_lockfile(cwd);
    let mut plan = PurgePlan::default();

    let mtime_secs = |p: &Path| -> u64 {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or_else(unix_now_secs) // unreadable ⇒ treat as new (never purge blind)
    };
    let subdirs = |d: &Path| -> Vec<std::path::PathBuf> {
        std::fs::read_dir(d)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default()
    };

    // gen impls: <root>/<spec>/<impl>/ — age from the impl record (dir mtime fallback)
    let spec_dirs = subdirs(root).into_iter().filter(|p| {
        !matches!(
            p.file_name().and_then(|s| s.to_str()),
            Some("hdl-memo") | Some("hdl-canon") | Some("actions") | Some(".cas")
        )
    });
    for spec_dir in spec_dirs {
        let name = spec_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        for impl_dir in list_impl_dirs(root, &name) {
            let recorded_ts = std::fs::read(impl_dir.join("impl.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v.get("timestamp").and_then(|t| t.as_u64()));
            let (secs, basis) = match recorded_ts {
                Some(t) => (t, "impl.json timestamp"),
                None => (mtime_secs(&impl_dir), "dir mtime"),
            };
            plan.consider(
                PurgeKind::Impl,
                impl_dir,
                secs,
                basis,
                &pinned,
                older_than_days,
            );
        }
    }

    // action packages: <root>/actions/<ns>/<key>/ — age from dir mtime
    for pkg in subdirs(&root.join("actions"))
        .iter()
        .flat_map(|ns| subdirs(ns))
    {
        let secs = mtime_secs(&pkg);
        plan.consider(
            PurgeKind::Action,
            pkg,
            secs,
            "dir mtime",
            &pinned,
            older_than_days,
        );
    }
    (plan, had_lockfile)
}

/// Delete the planned entries, then sweep the CAS: a blob whose link count dropped to 1 is
/// referenced by nothing but the CAS itself and is reclaimed. Returns
/// (dirs_deleted, cas_blobs_removed, cas_bytes_reclaimed).
pub fn purge_apply(root: &Path, plan: &PurgePlan) -> Result<(usize, usize, u64), String> {
    let mut deleted = 0usize;
    for item in plan.impls.iter().chain(plan.actions.iter()) {
        std::fs::remove_dir_all(&item.path)
            .map_err(|e| format!("purge {}: {e}", item.path.display()))?;
        deleted += 1;
    }
    // CAS sweep (only meaningful on unix, where nlink is exposed)
    let mut blobs = 0usize;
    let mut bytes = 0u64;
    let cas = root.join(".cas");
    if let Ok(rd) = std::fs::read_dir(&cas) {
        for bucket in rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            if let Ok(rd2) = std::fs::read_dir(&bucket) {
                for blob in rd2.flatten().map(|e| e.path()) {
                    use std::os::unix::fs::MetadataExt;
                    if let Ok(m) = blob.metadata() {
                        if m.nlink() == 1 {
                            let sz = m.len();
                            if std::fs::remove_file(&blob).is_ok() {
                                blobs += 1;
                                bytes += sz;
                            }
                        }
                    }
                }
            }
            let _ = std::fs::remove_dir(&bucket); // only succeeds when empty — intended
        }
    }
    Ok((deleted, blobs, bytes))
}

/// Materialize a store impl into the per-partition build slot: the obit lands at
/// build/opensstore-<pid>/<pid>.obit, REPLACING whatever is there. Integrity is verified
/// FIRST (member hashes + manifest address vs dirname); a corrupt entry refuses loudly.
pub fn materialize(impl_dir: &Path, dest_obit: &Path) -> Result<(), String> {
    verify_integrity(impl_dir)?;
    let members = read_verified_manifest(impl_dir, "impl")?;

    if let Some(parent) = dest_obit.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // build the replacement next to the destination, then swap — a crash mid-copy never
    // leaves a half-written obit where the bind would read it.
    let tmp = PathBuf::from(format!("{}.tmp", dest_obit.display()));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    for name in members.keys() {
        std::fs::copy(impl_dir.join(name), tmp.join(name))
            .map_err(|e| format!("materialize member {name}: {e}"))?;
    }
    if dest_obit.is_dir() && !dest_obit.is_symlink() {
        std::fs::remove_dir_all(dest_obit).map_err(|e| e.to_string())?;
    } else if dest_obit.symlink_metadata().is_ok() {
        std::fs::remove_file(dest_obit).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, dest_obit).map_err(|e| e.to_string())?;
    Ok(())
}

/// Verify an impl entry: every member's on-disk sha256 matches the manifest, AND the manifest's
/// recorded spec_address equals the parent directory name. Returns Err with the first problem.
pub fn verify_integrity(impl_dir: &Path) -> Result<(), String> {
    // recorded address vs the directory it sits in — the one check
    // that is gen-impl-specific; the member-sha half is the shared materializer front.
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(impl_dir.join("manifest.json"))
            .map_err(|e| format!("cannot read manifest: {e}"))?,
    )
    .map_err(|e| format!("bad manifest json: {e}"))?;
    let recorded = manifest
        .get("spec_address")
        .and_then(|v| v.as_str())
        .ok_or("manifest missing spec_address")?;
    let dir_addr = impl_dir
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if recorded != dir_addr {
        return Err(format!(
            "manifest spec_address {recorded} != store directory {dir_addr}"
        ));
    }
    read_verified_manifest(impl_dir, "impl").map(|_| ())
}

#[cfg(test)]
#[path = "tests/store_tests.rs"]
mod tests;
