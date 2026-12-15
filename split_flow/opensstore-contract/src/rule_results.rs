//! Contract 3 — bind_stats.json (engine writes, launcher reads). Design intent: lib.rs.

use crate::rule_options::BindMode;
use serde::{Deserialize, Serialize};

/// The consumed subset; the engine emits a superset (unknown fields ignored).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BindStats {
    pub bind_mode: BindMode,
    pub bind_action_key: String,
    pub toolchain: BindToolchain,
    #[serde(default)]
    pub steps: serde_json::Value,
    #[serde(default)]
    pub total_s: Option<f64>,
    #[serde(default)]
    pub fmax_mhz: Option<f64>,
    /// present only when a fuzzy rebind ran
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuzzy_rebind: Option<serde_json::Value>,
    /// MANDATORY: a bind_stats that cannot say which floorplan placed the gens fails
    /// deserialization.
    pub floorplan: FloorplanRecord,
    #[serde(default)]
    pub status: Option<String>,
}

/// `content_key` is THE identity (the vault's floorplan option value). `path` and
/// `name` are display metadata, never key material. `name` is resolved once at record
/// time (`_config` stamp → non-placeholder stem → None) — recorded, never guessed.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct FloorplanRecord {
    pub content_key: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// sha256 (hex) over the canonical content-envelope bytes. The python normalizer is
/// the semantic authority; this only pins envelope → key so the sides cannot drift.
pub fn floorplan_content_key(envelope: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(envelope);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Since the engine writes through this type, it carries the FULL emitted shape.
/// `release_manifest_sha256` serializes explicit null when absent (wire-stable).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BindToolchain {
    pub nextpnr: BindNextpnr,
    #[serde(default)]
    pub opensstore_image_id: String,
    #[serde(default)]
    pub chipdb_sha256: String,
    #[serde(default)]
    pub chipdb: String,
    #[serde(default)]
    pub opensstore_image: String,
    #[serde(default)]
    pub release_manifest_sha256: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BindNextpnr {
    /// "host" | "image"
    pub mode: String,
    /// host mode only; image mode omits both bin and sha256
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}
