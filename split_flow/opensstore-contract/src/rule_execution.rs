//! Contract 1 — runtime.toml (launcher writes, engine reads). Design intent: lib.rs.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The four tools the flow runs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ToolId {
    Yosys,
    Nextpnr,
    #[serde(rename = "fasm2frames")]
    Fasm2Frames,
    #[serde(rename = "xc7frames2bit")]
    Xc7Frames2Bit,
}

impl ToolId {
    /// Every tool, in wire order.
    pub const ALL: [ToolId; 4] = [
        ToolId::Yosys,
        ToolId::Nextpnr,
        ToolId::Fasm2Frames,
        ToolId::Xc7Frames2Bit,
    ];
    /// Execute as ONE unit (shared backend + image). Nextpnr is deliberately absent:
    /// it is the hybrid's host-fork half.
    pub const BULK: [ToolId; 3] = [ToolId::Yosys, ToolId::Fasm2Frames, ToolId::Xc7Frames2Bit];

    pub const fn as_str(self) -> &'static str {
        match self {
            ToolId::Yosys => "yosys",
            ToolId::Nextpnr => "nextpnr",
            ToolId::Fasm2Frames => "fasm2frames",
            ToolId::Xc7Frames2Bit => "xc7frames2bit",
        }
    }
}

/// Where a tool runs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionMode {
    Native,
    Container,
}

/// `binary` is optional on the wire: container tools resolve by name on the image PATH;
/// native tools must state it ([`RuntimeConfig::validate`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub backend: ExecutionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_home: Option<String>,
}

impl Tool {
    pub fn is_native(&self) -> bool {
        self.backend == ExecutionMode::Native
    }
    pub fn is_container(&self) -> bool {
        self.backend == ExecutionMode::Container
    }
    /// The invocable name: the stated `binary`, else the tool's own name (container PATH).
    pub fn binary_for(&self, id: ToolId) -> String {
        self.binary
            .clone()
            .unwrap_or_else(|| id.as_str().to_string())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    pub yosys: Tool,
    pub nextpnr: Tool,
    pub fasm2frames: Tool,
    pub xc7frames2bit: Tool,
}

impl Tools {
    pub fn get(&self, id: ToolId) -> &Tool {
        match id {
            ToolId::Yosys => &self.yosys,
            ToolId::Nextpnr => &self.nextpnr,
            ToolId::Fasm2Frames => &self.fasm2frames,
            ToolId::Xc7Frames2Bit => &self.xc7frames2bit,
        }
    }
    pub fn get_mut(&mut self, id: ToolId) -> &mut Tool {
        match id {
            ToolId::Yosys => &mut self.yosys,
            ToolId::Nextpnr => &mut self.nextpnr,
            ToolId::Fasm2Frames => &mut self.fasm2frames,
            ToolId::Xc7Frames2Bit => &mut self.xc7frames2bit,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    pub workspace: PathBuf,
    /// Set when sstore itself runs inside the toolchain image: that image's docker ID.
    /// Every tool is then native, and this stands in for `docker image inspect` in keys
    /// that hash the image ID, so they equal a host run of the same image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_image_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Data {
    pub chipdb: PathBuf,
    pub prjxray_db: PathBuf,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Container {
    pub workdir: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub manifest: PathBuf,
}

/// The whole runtime.toml. Optional sections are omitted when absent (wire-stable).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub execution: Execution,
    pub tools: Tools,
    pub data: Data,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Release>,
}

impl RuntimeConfig {
    pub fn tool(&self, id: ToolId) -> &Tool {
        self.tools.get(id)
    }
    /// The BULK representative (yosys).
    pub fn bulk(&self) -> &Tool {
        &self.tools.yosys
    }
    pub fn nextpnr(&self) -> &Tool {
        &self.tools.nextpnr
    }

    /// The bulk's shared image ([`Self::validate`] guarantees at most one distinct value).
    pub fn bulk_image(&self) -> Option<&str> {
        ToolId::BULK
            .iter()
            .find_map(|id| self.tools.get(*id).image.as_deref())
    }

    /// Native tools state a binary; the bulk shares one backend and at most one image.
    /// Image inheritance is an engine resolve step, not wire.
    pub fn validate(&self) -> Result<(), String> {
        for id in ToolId::ALL {
            let t = self.tools.get(id);
            if t.is_native() && t.binary.is_none() {
                return Err(format!(
                    "[tools.{}] backend = native requires a `binary`",
                    id.as_str()
                ));
            }
        }
        if self.execution.in_image_id.is_some() {
            if let Some(id) = ToolId::ALL.iter().find(|id| !self.tools.get(**id).is_native()) {
                return Err(format!(
                    "[execution] in_image_id requires every tool native; [tools.{}] is not",
                    id.as_str()
                ));
            }
        }
        let head = self.tools.get(ToolId::BULK[0]).backend;
        for id in &ToolId::BULK[1..] {
            if self.tools.get(*id).backend != head {
                return Err(format!(
                    "[tools.{}] backend must match [tools.{}] — the bulk runs as one unit and \
                     cannot straddle backends",
                    id.as_str(),
                    ToolId::BULK[0].as_str()
                ));
            }
        }
        let mut image: Option<&str> = None;
        for id in ToolId::BULK {
            if let Some(i) = self.tools.get(id).image.as_deref() {
                match image {
                    Some(prev) if prev != i => {
                        return Err(format!(
                            "[tools.{}] image {i:?} conflicts with {prev:?} — the bulk shares \
                             one container",
                            id.as_str()
                        ))
                    }
                    _ => image = Some(i),
                }
            }
        }
        Ok(())
    }
}
