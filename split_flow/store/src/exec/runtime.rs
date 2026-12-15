//! Typed execution configuration. Distribution backends resolve paths and write this file;
//! sstore only understands native versus container execution.
//!
//! The runtime config is MANDATORY.
//! PER-TOOL BACKENDS. Each tool declares where it runs, because the flow is a hybrid that a
//! single global mode cannot express: gen nextpnr runs on the host even when yosys is
//! containerized (`pipeline_gen.rs` dispatches it via `step()` and hard-errors without a
//! host binary).
//!
//!   [execution]           workspace = "/…/shortshift"
//!   [tools.yosys]         backend = "container"  image = "opensstore:debian-trixie-yosys069"
//!   [tools.nextpnr]       backend = "native"     binary = "/…/nextpnr-xilinx"
//!                         python_home = "/…"     # optional
//!   [tools.fasm2frames]   backend = "native"     binary = "/…/fasm2frames"  python = "/…/python"
//!   [tools.xc7frames2bit] backend = "native"     binary = "/…/xc7frames2bit"
//!   [data]                chipdb = "…"  prjxray_db = "…"
//!   [container]           workdir = "/repo/examples/…"   # optional
//!   [release]             manifest = "…"                 # optional
//!
//! `binary` is required for a native backend (absolute host path) and defaults to the tool's
//! own name for a container backend (resolved on the image's PATH).
//!
//! The SCHEMA (types + serde + the invariants) lives in the shared `opensstore-contract` crate
//! — ONE definition the launcher serializes and this engine deserializes. This module is
//! only the engine's RESOLVED view: it parses via the contract, inherits the bulk image, and
//! adds the execution accessors (image/native_path) the pipeline needs.
//!
//! TWO DIFFERENT python concerns, both per-tool — do not merge them:
//!   * `[tools.nextpnr] python_home` — PYTHONHOME for nextpnr's EMBEDDED interpreter; the
//!     pinned fork's python ABI needs the matching stdlib. Consumed by the gen P&R hook env
//!     and the host bind nextpnr command.
//!   * `[tools.fasm2frames] python` — the interpreter that RUNS that CLI.
//! uv resolution belongs to the WRITER, not here: this file carries resolved absolute paths,
//! per the "backends resolve paths and write this file" rule above. sstore never shells to uv.

use opensstore_contract as contract;
pub use opensstore_contract::{ExecutionMode, Tool, ToolId};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The engine's RESOLVED runtime: the shared wire config (`opensstore-contract`) with the bulk
/// image inherited onto the container tools that omitted it. Flat path fields keep call sites
/// stable; `tools` is the contract's fixed-field set, so `nextpnr()`/`bulk()` never map-index.
#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    tools: contract::Tools,
    pub workspace: PathBuf,
    pub chipdb: PathBuf,
    pub prjxray_db: PathBuf,
    pub container_workdir: Option<String>,
    pub release_manifest: Option<PathBuf>,
    pub in_image_id: Option<String>,
}

static RUNTIME: OnceLock<RuntimeConfig> = OnceLock::new();

impl RuntimeConfig {
    pub fn tool(&self, id: ToolId) -> &Tool {
        self.tools.get(id)
    }

    /// The BULK representative (yosys). Total — no map index, no panic.
    pub fn bulk(&self) -> &Tool {
        self.tools.get(ToolId::BULK[0])
    }

    /// nextpnr — the hybrid's host-fork half; never part of BULK.
    pub fn nextpnr(&self) -> &Tool {
        self.tools.get(ToolId::Nextpnr)
    }

    /// yosys — also the bulk representative, so this and `bulk()` are the same Tool. Call
    /// whichever says what you mean: `yosys()` for its binary/share dir, `bulk()` for "where
    /// does the one-container unit run".
    pub fn yosys(&self) -> &Tool {
        self.bulk()
    }

    /// The container image the bulk shares. Always answerable: `load()` inherits it onto every
    /// container-backend bulk tool.
    pub fn image(&self) -> &str {
        self.bulk()
            .image
            .as_deref()
            .unwrap_or(crate::spec::SVELAB_IMAGE)
    }

    /// PATH for host execution: the dirs of every NATIVE-backend tool, then the inherited PATH.
    /// (Container-backend tools resolve inside their image, so their bare `binary` name has no
    /// meaningful parent here.)
    pub fn native_path(&self) -> String {
        let mut dirs: Vec<String> = ToolId::ALL
            .iter()
            .map(|id| (*id, self.tools.get(*id)))
            .filter(|(_, t)| t.is_native())
            .filter_map(|(id, t)| {
                Path::new(&t.binary_for(id))
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .collect();
        dirs.sort();
        dirs.dedup();
        dirs.push(std::env::var("PATH").unwrap_or_default());
        dirs.join(":")
    }

    /// Parse the runtime.toml into the shared wire type, check its invariants, and resolve the
    /// engine view (inherit the bulk image). A stray key (e.g. `[execution] mode`) surfaces
    /// as an unknown-field error via the contract's
    /// `deny_unknown_fields`, so a stale generator config still fails loudly.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut wire: contract::RuntimeConfig = toml::from_str(&text)
            .map_err(|e| format!("invalid runtime config {}: {e}", path.display()))?;
        wire.validate()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        // Image INHERITANCE — the resolve step the contract deliberately leaves to the engine
        // (the wire stays "say the image once"): apply the bulk image to every container-backend
        // bulk tool that omitted its own.
        if let Some(image) = wire.bulk_image().map(str::to_string) {
            for id in ToolId::BULK {
                let t = wire.tools.get_mut(id);
                if t.is_container() && t.image.is_none() {
                    t.image = Some(image.clone());
                }
            }
        }
        Ok(Self {
            tools: wire.tools,
            workspace: wire.execution.workspace,
            chipdb: wire.data.chipdb,
            prjxray_db: wire.data.prjxray_db,
            container_workdir: wire.container.map(|c| c.workdir),
            release_manifest: wire.release.map(|r| r.manifest),
            in_image_id: wire.execution.in_image_id,
        })
    }
}

/// The runtime config is MANDATORY: the execution contract is a file, never ambient
/// environment.
pub fn init(path: &Path) -> Result<(), String> {
    let cfg = RuntimeConfig::load(path)?;
    RUNTIME
        .set(cfg)
        .map_err(|_| "runtime configuration initialized twice".to_string())
}

/// The image sstore runs inside, if any. Safe before `init` (None): spec hashing also
/// runs from commands that take no runtime config.
pub fn in_image_id() -> Option<&'static str> {
    RUNTIME.get().and_then(|c| c.in_image_id.as_deref())
}

pub fn current() -> &'static RuntimeConfig {
    RUNTIME.get().expect(
        "runtime config not initialized — cli::run() requires --runtime-config before any engine work",
    )
}

/// The runtime config if one is installed (unit tests and pure composers run without one).
pub fn try_current() -> Option<&'static RuntimeConfig> {
    RUNTIME.get()
}

#[cfg(test)]
#[path = "../tests/runtime_tests.rs"]
mod tests;
