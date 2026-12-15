//! config.rs — `sstore.toml`, the durable configuration file (durable knobs live here,
//! NOT in the environment).
//!
//! Lookup: `<cwd>/sstore.toml` (per-example) overlaid on `<repo_root>/sstore.toml`
//! (repo-wide defaults) — per-KEY merge, the example file wins where both set a key.
//! Env stays only for the documented dev-convenience locators (`SSTORE_BIN`).
//!
//! Recognized keys:
//!   [store]  root            — store root override (shared-library mode returns here;
//!                              relative paths resolve against the config file's dir)
//!   [oracle] runner          — STA runner script (run_sta.sh contract)
//!            rapidwright_jar — the pinned 2022.2.1 bridge jar (sha = oracle key material)
//!            vivado_bin      — exported to the runner as VIVADO_BIN
//!            vivado_version  — declared version string (oracle key material)
//!            host            — where the oracle may run (the Vivado host); a
//!                              mismatching hostname refuses loudly
//!
//! The parser is a deliberate TOML SUBSET (no crates.io access from this environment, and
//! the needs are flat): `[section]` headers, `key = "quoted string"` or bare-token values,
//! `#` comments, blank lines. Anything else is a loud error — a silently misparsed config
//! would be a stale-key generator.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Default, Clone)]
pub struct Config {
    /// "section.key" -> (value, source file) — the source rides along so precedence
    /// questions are answerable from error messages.
    values: BTreeMap<String, (String, PathBuf)>,
}

impl Config {
    pub fn from_file(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut cfg = Config::default();
        parse_into(&text, path, &mut cfg.values)?;
        Ok(cfg)
    }

    /// Load repo-root then cwd (cwd overlays per key). A missing file is fine; a
    /// malformed one is a hard error.
    pub fn load(repo_root: &Path, cwd: &Path) -> Result<Config, String> {
        let mut cfg = Config::default();
        for dir in [repo_root, cwd] {
            let path = dir.join("sstore.toml");
            if !path.is_file() {
                continue;
            }
            let loaded = Config::from_file(&path)?;
            cfg.values.extend(loaded.values);
        }
        Ok(cfg)
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.values
            .get(&format!("{section}.{key}"))
            .map(|(v, _)| v.as_str())
    }

    /// A path-valued key, resolved relative to the config file that set it (predictable
    /// regardless of the invoking cwd).
    pub fn get_path(&self, section: &str, key: &str) -> Option<PathBuf> {
        self.values
            .get(&format!("{section}.{key}"))
            .map(|(v, src)| {
                let p = PathBuf::from(v);
                if p.is_absolute() {
                    p
                } else {
                    src.parent().unwrap_or(Path::new(".")).join(p)
                }
            })
    }
}

fn parse_into(
    text: &str,
    path: &Path,
    out: &mut BTreeMap<String, (String, PathBuf)>,
) -> Result<(), String> {
    let mut section = String::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim().to_string();
            if section.is_empty() {
                return Err(fmt_err(path, lineno, "empty section name"));
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(fmt_err(path, lineno, "expected `key = value`"));
        };
        let key = k.trim();
        if key.is_empty() || section.is_empty() {
            return Err(fmt_err(
                path,
                lineno,
                "key outside a [section] or empty key",
            ));
        }
        let mut val = v.trim();
        // strip a trailing comment only OUTSIDE quotes (keep it simple: quoted values may
        // not contain `#`; the values here are paths/versions, never prose)
        if !val.starts_with('"') {
            if let Some(i) = val.find('#') {
                val = val[..i].trim_end();
            }
        }
        let val = if let Some(q) = val.strip_prefix('"') {
            let Some(inner) = q.strip_suffix('"') else {
                return Err(fmt_err(path, lineno, "unterminated string"));
            };
            inner.to_string()
        } else if val.is_empty() {
            return Err(fmt_err(path, lineno, "empty value"));
        } else if val.contains(' ') || val.contains('"') {
            return Err(fmt_err(path, lineno, "bare value with spaces — quote it"));
        } else {
            val.to_string()
        };
        out.insert(format!("{section}.{key}"), (val, path.to_path_buf()));
    }
    Ok(())
}

/// The store-root precedence in ONE place: CLI flag > `[store] root` (shared-library
/// mode) > the project default `<cwd>/.sstore`.
pub fn resolve_store_root(cli_root: Option<&Path>, cfg: &Config, cwd: &Path) -> PathBuf {
    if let Some(r) = cli_root {
        return r.to_path_buf();
    }
    if let Some(r) = cfg.get_path("store", "root") {
        return r;
    }
    cwd.join(".sstore")
}

fn fmt_err(path: &Path, lineno: usize, why: &str) -> String {
    format!(
        "{}:{}: {why} (sstore.toml is a strict subset: [section], key = \"value\", # comments)",
        path.display(),
        lineno + 1
    )
}

#[cfg(test)]
#[path = "../tests/config_tests.rs"]
mod tests;
