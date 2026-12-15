//! spec.rs — the spec (the lookup address), assembled and hashed by Rust.
//!
//! §"Spec": address = HDL canonical-AST hash (+ $readmem leaves) · resolved
//! interface · normalized floorplan slot · arch (part + nextpnr sha + chipdb sha). Seed is
//! NOT in the address (it is an impl constraint).
//!
//! Digest composition rule: the envelope is canonical JSON — bytewise
//! sorted keys, compact separators, UTF-8 — with NO floats (ints/strings/lists/maps only).
//! The Python-owned slot sub-spec enters as the sha256 of the EXACT bytes Python emitted,
//! never re-serialized in Rust (avoids cross-language JSON drift). serde_json's default Map
//! is a BTreeMap, so `to_string` already yields sorted-compact bytes — that IS our canonical
//! form (see Cargo.toml note forbidding `preserve_order`).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Key schema version. A bump is a deliberate, one-time all-miss.
pub const SCHEMA: u64 = 6;

/// The HDL hasher: the GOLD STANDARD is sv-elab's word-level
/// lowering — `yosys -p 'read_slang …; write_json …'` on the repo's pinned yosys v0.69 image,
/// whose stock binary vendors sv-elab at EXACTLY these pins (frontends/slang/lib, libs/slang).
/// Nothing checks them against the image: re-read them from the yosys tag on every bump.
/// The pinned sv-elab commit + slang submodule + the
/// canonicalization rules ride the key SCHEMA (not a binary sha, which is not
/// bit-reproducible), so a hasher upgrade is a deliberate one-time all-miss.
pub const SVELAB_COMMIT: &str = "b4fd362f4c53dc8ffab6946b9f866a6ea89e366d";
pub const SLANG_SUBMODULE: &str = "e222e7dc";
/// The elaboration machinery itself (image tag, read_slang flags, HDL extensions, the yosys
/// command spelling, netlist canonicalization, hashing primitives) lives in the SHARED
/// `svelab` crate (split_flow/svelab) — one implementation for sstore and the shortshift
/// vault, re-exported here.
pub use svelab::{
    canonical_hash, sha256_bytes, sha256_file, HDL_EXTS, READ_SLANG_FLAGS, SVELAB_IMAGE,
};

// ── path helpers: exact ports of posixpath.normpath / dirname ──────────────────────────────
// Ported from CPython's posixpath so closure sets match Python's path semantics byte for byte.

pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let mut initial_slashes = if path.starts_with('/') { 1 } else { 0 };
    if initial_slashes == 1 && path.starts_with("//") && !path.starts_with("///") {
        initial_slashes = 2;
    }
    let mut comps: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        let last_is_dotdot = comps.last().map(|c| *c == "..").unwrap_or(false);
        if comp != ".."
            || (initial_slashes == 0 && comps.is_empty())
            || (!comps.is_empty() && last_is_dotdot)
        {
            comps.push(comp);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let mut out = "/".repeat(initial_slashes);
    out.push_str(&comps.join("/"));
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

fn dirname(p: &str) -> String {
    match p.rfind('/') {
        None => String::new(),
        Some(i) => {
            let head = &p[..=i]; // include the trailing slash
            let all_slashes = head.chars().all(|c| c == '/');
            if !head.is_empty() && !all_slashes {
                head.trim_end_matches('/').to_string()
            } else {
                head.to_string()
            }
        }
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

// ── source closure ───────────────────────────────────────────────────────────────────────────
// The functional inputs of a gen are not just the enumerated `source` files: an edit to an
// `include`d header or a `$readmem` image changes the compiled gen but not the list. So the
// key hashes the transitive closure. $readmem targets are DATA leaves (hashed, not scanned).

pub struct Closure {
    // `direct` / `included` are reporting only; hashing consumes `closure`/`readmem`.
    #[allow(dead_code)]
    pub direct: Vec<String>,
    pub closure: Vec<String>,
    #[allow(dead_code)]
    pub included: Vec<String>,
    pub unresolved: Vec<String>,
    pub readmem: Vec<String>, // the $readmem data leaves reached anywhere in the closure
}

fn is_hdl(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    HDL_EXTS.iter().any(|e| lower.ends_with(e))
}

/// Literal `include and $readmem[hb] targets in one HDL file. Refs are literal double-quoted
/// strings (verified across the example RTL). Non-HDL files are
/// data leaves and are not scanned.
fn scan_refs(path: &str) -> (Vec<String>, Vec<String>) {
    if !is_hdl(path) {
        return (Vec::new(), Vec::new());
    }
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(), // errors="replace" equivalent
        Err(_) => return (Vec::new(), Vec::new()),
    };
    (find_quoted(&text, "`include"), find_readmem(&text))
}

// Minimal hand scanners matching:
//   `include\s+"([^"]+)"   and   \$readmem[hb]\s*\(\s*"([^"]+)"
fn find_quoted(text: &str, kw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut search = text;
    let mut base = 0usize;
    while let Some(rel) = search.find(kw) {
        let after = base + rel + kw.len();
        // require at least one whitespace char after the keyword, then a quoted string
        let mut i = after;
        let mut saw_ws = false;
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
            saw_ws = true;
        }
        if saw_ws && i < bytes.len() && bytes[i] == b'"' {
            if let Some(end) = text[i + 1..].find('"') {
                out.push(text[i + 1..i + 1 + end].to_string());
            }
        }
        base = after;
        search = &text[base..];
    }
    out
}

fn find_readmem(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    for kw in ["$readmemh", "$readmemb"] {
        let mut base = 0usize;
        let mut search = text;
        while let Some(rel) = search.find(kw) {
            let mut i = base + rel + kw.len();
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'(' {
                i += 1;
                while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'"' {
                    if let Some(end) = text[i + 1..].find('"') {
                        out.push(text[i + 1..i + 1 + end].to_string());
                    }
                }
            }
            base = base + rel + kw.len();
            search = &text[base..];
        }
    }
    out
}

fn resolve_ref(reference: &str, dirs: &[String]) -> Option<String> {
    for d in dirs {
        let cand = normpath(&join(d, reference));
        if Path::new(&cand).is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn source_closure(gen_sources: &[String], extra_hash_inputs: &[String]) -> Closure {
    let mut direct: Vec<String> = Vec::new();
    for s in gen_sources.iter().chain(extra_hash_inputs.iter()) {
        let n = normpath(s);
        if !direct.contains(&n) {
            direct.push(n);
        }
    }

    // search order: each direct file's dir, then ".", then include_dirs (none passed today).
    let mut search: Vec<String> = Vec::new();
    let add = |d: &str, search: &mut Vec<String>| {
        let d = if d.is_empty() { "." } else { d };
        if !search.iter().any(|x| x == d) {
            search.push(d.to_string());
        }
    };
    for s in &direct {
        add(&dirname(s), &mut search);
    }
    add(".", &mut search);

    let mut seen: Vec<String> = direct.clone();
    let mut seen_set: std::collections::HashSet<String> = direct.iter().cloned().collect();
    let mut unresolved: Vec<String> = Vec::new();
    let mut unresolved_set: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut readmem: Vec<String> = Vec::new();
    let mut readmem_set: std::collections::HashSet<String> = std::collections::HashSet::new();

    let mut i = 0;
    while i < seen.len() {
        let f = seen[i].clone();
        i += 1;
        let (incs, mems) = scan_refs(&f);
        let mut from_dirs = vec![{
            let d = dirname(&f);
            if d.is_empty() {
                ".".to_string()
            } else {
                d
            }
        }];
        from_dirs.extend(search.iter().cloned());
        // includes and readmem targets resolve identically; only readmem targets are recorded
        // as data leaves so canonical-AST mode can still fold them in (they are not in the AST).
        for (refname, is_mem) in incs
            .iter()
            .map(|r| (r, false))
            .chain(mems.iter().map(|r| (r, true)))
        {
            match resolve_ref(refname, &from_dirs) {
                None => {
                    if unresolved_set.insert(refname.clone()) {
                        unresolved.push(refname.clone());
                    }
                }
                Some(r) => {
                    if is_mem && readmem_set.insert(r.clone()) {
                        readmem.push(r.clone());
                    }
                    if seen_set.insert(r.clone()) {
                        seen.push(r);
                    }
                }
            }
        }
    }

    let direct_set: std::collections::HashSet<String> = direct.iter().cloned().collect();
    let mut closure: Vec<String> = seen_set.iter().cloned().collect();
    closure.sort();
    let mut included: Vec<String> = seen_set.difference(&direct_set).cloned().collect();
    included.sort();
    direct.sort();
    unresolved.sort();
    readmem.sort();
    Closure {
        direct,
        closure,
        included,
        unresolved,
        readmem,
    }
}

// ── file digests + netlist canonicalization: svelab crate (re-exported above) ──────────────

// ── HDL-hash memo ────────────────────────────────────────────────────────────────────────────
// The sv-elab elaboration is itself a pure function of {source-closure BYTES, top, flags,
// sv-elab pins, image} — so it is memoized (the engine doctrine applied to the hasher). Without
// this, every warm resolve pays a docker+yosys run per partition (~10 s) and the warm-iterate
// gate regresses; with it, a warm resolve is closure-sha256 + one file read. The memo is NOT
// part of the key schema — deleting it only costs re-elaboration.

fn memo_key(
    top: &str,
    sources: &[String],
    closure_shas: &Map<String, Value>,
    params: &BTreeMap<String, String>,
) -> String {
    let mut material = memo_material(top, sources, closure_shas);
    if !params.is_empty() {
        material["params"] = json!(params);
    }
    canonical_hash(&material)
}

fn memo_material(top: &str, sources: &[String], closure_shas: &Map<String, Value>) -> Value {
    json!({
        "top": top,
        "sources": sources,           // ordered: the slang invocation consumes them in order
        "closure": closure_shas,      // any byte change anywhere in the closure re-elaborates
        "flags": READ_SLANG_FLAGS,
        "svelab_commit": SVELAB_COMMIT,
        "slang_submodule": SLANG_SUBMODULE,
        "image": SVELAB_IMAGE,
    })
}

fn memo_lookup(memo_dir: &Path, key: &str) -> Option<String> {
    let bytes = std::fs::read(memo_dir.join(format!("{key}.json"))).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("netlist_sha256")
        .and_then(|s| s.as_str())
        .map(String::from)
}

/// Persist the canonical netlist bytes at `<store>/hdl-canon/<netlist_sha256>.json` —
/// best-effort, atomic, deletable (like the memo: loss only costs a re-elaboration).
/// `sha256(file bytes) == filename stem` by construction (svelab_canonical_netlist).
pub(crate) fn canon_store(canon_dir: &Path, netlist_sha256: &str, bytes: &str) {
    if std::fs::create_dir_all(canon_dir).is_err() {
        return;
    }
    let tmp = canon_dir.join(format!(".{netlist_sha256}.tmp"));
    let fin = canon_dir.join(format!("{netlist_sha256}.json"));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &fin);
    }
}

fn memo_store(memo_dir: &Path, key: &str, netlist_sha256: &str) {
    // best-effort, atomic (tmp+rename): a failed memo write only costs a re-elaboration.
    if std::fs::create_dir_all(memo_dir).is_err() {
        return;
    }
    let tmp = memo_dir.join(format!(".{key}.tmp"));
    let fin = memo_dir.join(format!("{key}.json"));
    let body = json!({ "netlist_sha256": netlist_sha256 });
    if std::fs::write(&tmp, serde_json::to_vec(&body).unwrap()).is_ok() {
        let _ = std::fs::rename(&tmp, &fin);
    }
}

// ── interface (canonical expected_ports), from the plan — strings/ints only ─────────────────

/// The gen's boundary API as a canonical, name/module/index-independent contract: sorted by
/// port name, `{name, role, direction, width, iface?}`. Port names/roles/dirs are strings and
/// widths are ints (no floats), so this is safe to assemble directly in Rust.
pub fn canonical_api(expected_ports: &[Value]) -> Value {
    let mut ports: Vec<Value> = Vec::new();
    for p in expected_ports {
        let mut m = Map::new();
        m.insert("name".into(), p.get("name").cloned().unwrap_or(Value::Null));
        m.insert("role".into(), p.get("role").cloned().unwrap_or(Value::Null));
        m.insert(
            "direction".into(),
            p.get("direction").cloned().unwrap_or(Value::Null),
        );
        m.insert(
            "width".into(),
            p.get("width").cloned().unwrap_or(Value::Null),
        );
        if let Some(iface) = p.get("iface") {
            if !iface.is_null() {
                m.insert("iface".into(), iface.clone());
            }
        }
        ports.push(Value::Object(m));
    }
    ports.sort_by(|a, b| {
        let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let bn = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        an.cmp(bn)
    });
    Value::Array(ports)
}

// ── arch (part + nextpnr sha + chipdb sha) — missing file is a hard error ────────────────────

/// Locate the chipdb the bind/gen builds key against (mirrors bind/arch_identity.py): the
/// part's own `<device>.bin` (the file nextpnr loads, `pipeline::gen::part_chipdb_name`)
/// in the runtime's chipdb directory, else under toolchains/opensstore/build/chipdb.
pub fn chipdb_path(repo_root: &Path, part: &str) -> Option<PathBuf> {
    let configured = &crate::exec::runtime::current().chipdb;
    let dir = if configured.is_dir() {
        configured.clone()
    } else {
        crate::layout::opensstore_dir(repo_root).join("build/chipdb")
    };
    let path = dir.join(crate::pipeline::gen::part_chipdb_name(part));
    path.is_file().then_some(path)
}

fn arch(part: &str, nextpnr_bin: Option<&Path>, repo_root: &Path) -> Result<Value, String> {
    let mut m = Map::new();
    m.insert("part".into(), Value::String(part.to_string()));

    // nextpnr: a path that is GIVEN but missing is a hard error — the sha must never
    // silently drop out of the key. A path not given at all is "arch not pinned to a
    // binary", recorded explicitly so the address stays deterministic.
    match nextpnr_bin {
        Some(p) => {
            if !p.exists() {
                return Err(format!(
                    "nextpnr binary {} does not exist (arch key requires it; \
                     never a silent omission)",
                    p.display()
                ));
            }
            m.insert(
                "nextpnr_sha256".into(),
                Value::String(sha256_file(p).map_err(|e| e.to_string())?),
            );
        }
        None => {
            m.insert("nextpnr_sha256".into(), Value::Null);
        }
    }

    // chipdb: the {tile,index}/ROUTING_LOCS dialect is chipdb-relative — a missing chipdb is a
    // hard error, never a silent omission.
    let cp = chipdb_path(repo_root, part).ok_or_else(|| {
        format!(
            "no chipdb {} for part {part} in the runtime's chipdb directory or under \
             {}/build/chipdb (install it: `shortshift chipdb install {part}`; arch key \
             requires it)",
            crate::pipeline::gen::part_chipdb_name(part),
            crate::layout::opensstore_dir(repo_root).display()
        )
    })?;
    m.insert(
        "chipdb_sha256".into(),
        Value::String(sha256_file(&cp).map_err(|e| e.to_string())?),
    );
    m.insert(
        "chipdb_name".into(),
        Value::String(cp.file_name().unwrap().to_string_lossy().into_owned()),
    );
    Ok(Value::Object(m))
}

// ── the per-partition spec assembly ─────────────────────────────────────────────────────────

pub struct PartitionInput<'a> {
    pub partition_id: String,
    pub top_module: String,
    pub sources: Vec<String>,
    pub extra_hash_inputs: Vec<String>,
    pub expected_ports: Vec<Value>,
    pub floorplan: &'a Path,
    pub plan: &'a Path,
    pub part: String,
    /// plan-declared top-level parameter overrides for the gen module
    pub params: BTreeMap<String, String>,
}

pub struct SpecResult {
    pub partition_id: String,
    pub address: String,
    pub hasher: String, // always "sv-elab" (recorded provenance)
    pub envelope: Value,
    pub closure_files: Vec<String>, // full source closure
    pub readmem_files: Vec<String>,
    pub unresolved: Vec<String>,
    pub slot_sha256: String,
    pub notes: Vec<String>,
}

/// Build the HDL block: the sv-elab canonical-netlist hash (memoized on the closure bytes),
/// via the shared `svelab` crate. NO fallback: docker-missing or elaboration failure is a
/// spec-computation ERROR, never a silently different hasher (a fallback could alias a
/// docker outage into a parallel key universe). $readmem data files are ALWAYS folded in
/// as leaves — they are not in the netlist.
fn hdl_block(
    repo_root: &Path,
    cwd: &Path,
    top: &str,
    sources: &[String],
    closure: &Closure,
    memo_dir: Option<&Path>,
    params: &BTreeMap<String, String>,
) -> Result<(Value, Vec<String>), String> {
    let mut notes = Vec::new();

    // hash the whole closure ONCE: it feeds the memo key and (readmem subset) the sv-elab
    // leaves. An unhashable file is noted and disables the memo (a key that silently omits a
    // file could alias two different closures).
    let mut closure_shas = Map::new();
    let mut all_hashable = true;
    for f in &closure.closure {
        match sha256_file(Path::new(f)) {
            Ok(h) => {
                closure_shas.insert(f.clone(), Value::String(h));
            }
            Err(e) => {
                all_hashable = false;
                notes.push(format!("closure file {f} unhashable: {e}"));
            }
        }
    }

    let key = if all_hashable {
        Some(memo_key(top, sources, &closure_shas, params))
    } else {
        None
    };
    let memoized = match (memo_dir, &key) {
        (Some(d), Some(k)) => memo_lookup(d, k),
        _ => None,
    };
    // The canonical netlist BYTES are persisted beside the memo (the keyed identity IS
    // the synth input). A memo hit whose canon file was
    // deleted re-elaborates — presence is guaranteed whenever a store context exists.
    let canon_dir = memo_dir.map(|d| d.parent().unwrap_or(d).join("hdl-canon"));
    let canon_present = |h: &str| {
        canon_dir
            .as_ref()
            .map(|d| d.join(format!("{h}.json")).is_file())
            .unwrap_or(true) // no store context ⇒ nothing to persist, hash alone suffices
    };
    let netlist = match memoized {
        Some(h) if canon_present(&h) => h,
        _ => {
            let env = svelab::SvelabEnv {
                image: SVELAB_IMAGE.to_string(),
                repo_root: repo_root.to_path_buf(),
                // OFF: partition wrappers have no primitives, and turning this on would
                // silently rotate every spec address (rotation = deliberate SCHEMA bump).
                with_xilinx_stubs: false,
                in_image: crate::exec::runtime::in_image_id().is_some(),
            };
            let (h, bytes) = svelab::svelab_canonical_netlist_with(
                &env,
                cwd,
                top,
                sources,
                &svelab::param_flags(params),
            )?;
            if let Some(d) = &canon_dir {
                canon_store(d, &h, &bytes);
            }
            if let (Some(d), Some(k)) = (memo_dir, &key) {
                memo_store(d, k, &h);
            }
            h
        }
    };

    let mut leaves = Map::new();
    for f in &closure.readmem {
        if let Some(h) = closure_shas.get(f) {
            leaves.insert(f.clone(), h.clone());
        } else {
            notes.push(format!("readmem leaf {f} unhashable (excluded)"));
        }
    }
    let mut block = json!({
        "hasher": "sv-elab",
        "svelab_commit": SVELAB_COMMIT,
        "slang_submodule": SLANG_SUBMODULE,
        "read_slang_flags": READ_SLANG_FLAGS,
        "netlist_sha256": netlist,
        "readmem_leaves": Value::Object(leaves),
    });
    // Present only when declared, so unparameterized gens keep their addresses.
    if !params.is_empty() {
        block["params"] = json!(params);
    }
    Ok((block, notes))
}

/// The slot digest: sha256 of the canonical slot-spec text from the NATIVE normalizer
/// (`crate::floorplan`, the Rust port of floorplan_schema.py; no python spawn on the spec
/// path). tests/floorplan_tests.rs pins the two normalizers to semantic equality.
fn slot_sha256(floorplan: &Path, plan: &Path, partition_id: &str) -> Result<String, String> {
    let plan_v: Value = serde_json::from_slice(
        &std::fs::read(plan).map_err(|e| format!("cannot read plan {}: {e}", plan.display()))?,
    )
    .map_err(|e| format!("plan {} is not valid JSON: {e}", plan.display()))?;
    let text = crate::floorplan::slot_spec_canonical(floorplan, &plan_v, partition_id)?;
    Ok(sha256_bytes(text.as_bytes()))
}

/// The whole-floorplan CONTENT record for provenance (selections → bind_stats → the
/// vault's `floorplan` option value): key = `opensstore_contract::floorplan_content_key`
/// over the native canonical content envelope (`crate::floorplan::content_envelope`).
pub fn floorplan_content_record(
    floorplan: &Path,
) -> Result<opensstore_contract::FloorplanRecord, String> {
    let envelope = crate::floorplan::content_envelope(floorplan)?;
    Ok(opensstore_contract::FloorplanRecord {
        content_key: opensstore_contract::floorplan_content_key(envelope.as_bytes()),
        path: floorplan.to_string_lossy().to_string(),
        name: floorplan_name(floorplan),
    })
}

/// The floorplan's FIRST-CLASS name, resolved once at record time:
/// the json's own `_config` stamp (generated floorplans carry their config name in
/// content — key-neutral, the normalizer drops underscore keys), else the file stem
/// unless it is the generated placeholder "floorplan". None = honestly unnamed; no
/// consumer may guess one.
fn floorplan_name(floorplan: &Path) -> Option<String> {
    if let Ok(bytes) = std::fs::read(floorplan) {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(c) = v.get("_config").and_then(|c| c.as_str()) {
                return Some(c.to_string());
            }
        }
    }
    floorplan
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| s != "floorplan")
}

/// Fold the corridor-reservation knob into the spec envelope — pure so it is unit-testable
/// without env races (cargo test is threaded; the env read stays in compute_spec).
pub fn apply_corridor(envelope: &mut Value, corridor: Option<&str>) {
    if let (Value::Object(map), Some(c)) = (envelope, corridor) {
        map.insert("corridor_reservation".into(), Value::String(c.to_string()));
    }
}

pub fn compute_spec(
    input: &PartitionInput,
    repo_root: &Path,
    cwd: &Path,
    nextpnr_bin: Option<&Path>,
    memo_dir: Option<&Path>,
) -> Result<SpecResult, String> {
    let closure = source_closure(&input.sources, &input.extra_hash_inputs);
    let (hdl, notes) = hdl_block(
        repo_root,
        cwd,
        &input.top_module,
        &input.sources,
        &closure,
        memo_dir,
        &input.params,
    )?;
    let api = canonical_api(&input.expected_ports);
    let slot = slot_sha256(input.floorplan, input.plan, &input.partition_id)?;
    let arch = arch(&input.part, nextpnr_bin, repo_root)?;

    let mut envelope = json!({
        "schema": SCHEMA,
        "hdl": hdl,
        "interface": api,
        "slot": slot,
        "arch": arch,
    });
    // An egress-corridor reservation changes the gen's ROUTING contract, so a reserved
    // gen is a DIFFERENT cached artifact even in the same geometric slot. Folded in only
    // when SET, so unset leaves the address untouched.
    apply_corridor(
        &mut envelope,
        std::env::var("SPLIT_GEN_RESERVE_CORRIDOR")
            .ok()
            .filter(|s| !s.is_empty())
            .as_deref(),
    );
    let address = canonical_hash(&envelope);
    Ok(SpecResult {
        partition_id: input.partition_id.clone(),
        address,
        hasher: "sv-elab".to_string(),
        envelope,
        closure_files: closure.closure,
        readmem_files: closure.readmem,
        unresolved: closure.unresolved,
        slot_sha256: slot,
        notes,
    })
}

#[cfg(test)]
#[path = "tests/spec_tests.rs"]
mod tests;

// ── this module's composers (the slot digest) ───────────────────────────────────────────────

/// Runs `floorplan_schema.py <forwarded argv>` in-process so spec.rs hashes exactly what its
/// CLI emits (argv[0] conventions bypassed).
pub const SLOT_SHIM: &str = r#"
import runpy, sys
path = sys.argv[1]
sys.argv = [path] + sys.argv[2:]
runpy.run_path(path, run_name="__main__")
"#;

pub fn emit_slot_spec_argv(
    schema: &str,
    floorplan: &str,
    partition: &str,
    plan: &str,
) -> Vec<String> {
    vec![
        "-c".into(),
        SLOT_SHIM.into(),
        schema.into(),
        "emit-slot-spec".into(),
        "--floorplan".into(),
        floorplan.into(),
        "--partition".into(),
        partition.into(),
        "--plan".into(),
        plan.into(),
    ]
}

/// Batch form: one spawn emits {pid: <single-mode text>} for every plan
/// partition. This and `emit_slot_spec_argv` exist ONLY as the python side of the
/// differential gate (tests/floorplan_tests.rs); the live spec path never spawns python.
pub fn emit_slot_spec_all_argv(schema: &str, floorplan: &str, plan: &str) -> Vec<String> {
    vec![
        "-c".into(),
        SLOT_SHIM.into(),
        schema.into(),
        "emit-slot-spec".into(),
        "--floorplan".into(),
        floorplan.into(),
        "--all".into(),
        "--plan".into(),
        plan.into(),
    ]
}
