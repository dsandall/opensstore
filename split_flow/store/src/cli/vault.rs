//! `sstore vault describe|point` — the shortshift adapter protocol (crate::vault). Pure
//! computation over the inputs and the project's build outputs: dispatched before the
//! runtime-config gate, like floorplan-key.

use super::*;
use crate::vault::{Identity, PointRequest};
use std::collections::BTreeMap;

#[derive(Args, Clone)]
pub(super) struct VaultArgs {
    #[command(subcommand)]
    pub(super) cmd: VaultCmd,
}

#[derive(Subcommand, Clone)]
pub(super) enum VaultCmd {
    /// The option surface: knobs, collect points, and the rest of the option schema.
    Describe,
    /// One build's record: runtime identity, canonical option point, environment, row
    /// fields, oracle input. Predicts from inputs unless --attest.
    Point(VaultPointArgs),
}

#[derive(Args, Clone)]
pub(super) struct VaultPointArgs {
    /// bind | gens | mono | mono-fp
    #[arg(long)]
    flow: String,
    /// The project directory (default: cwd).
    #[arg(long, default_value = ".")]
    project: PathBuf,
    #[arg(long)]
    top: String,
    /// The floorplan the build uses, resolved by the caller (plan default included).
    #[arg(long)]
    floorplan: Option<PathBuf>,
    #[arg(long)]
    fp_scope: Option<String>,
    /// A named collect point; its environment comes back in the record.
    #[arg(long)]
    point: Option<String>,
    /// Custom-knob deviation of a bind point (name=value, repeatable).
    #[arg(long = "knob")]
    knobs: Vec<String>,
    /// Read the build's own outputs instead of predicting.
    #[arg(long)]
    attest: bool,
    /// The opensstore image's docker ID.
    #[arg(long)]
    image_id: String,
    /// An image install's identity.json (the nextpnr content sha, plus the chipdb's for
    /// images that bundle one).
    #[arg(long, conflicts_with = "nextpnr")]
    image_identity: Option<PathBuf>,
    /// A source checkout's host nextpnr.
    #[arg(long, requires = "chipdb")]
    nextpnr: Option<PathBuf>,
    /// The chipdb the build uses: a source checkout's, or an image install's package
    /// (needed when the image bundles none). Hashed into the identity.
    #[arg(long)]
    chipdb: Option<PathBuf>,
}

fn identity(a: &VaultPointArgs) -> Result<Identity, String> {
    if let Some(p) = &a.image_identity {
        let text =
            std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("invalid {}: {e}", p.display()))?;
        let field = |k: &str| {
            v[k].as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("opensstore image identity has no {k}"))
        };
        let chipdb_sha256 = match &a.chipdb {
            Some(c) => {
                svelab::sha256_file(c).map_err(|e| format!("cannot hash {}: {e}", c.display()))?
            }
            None => field("chipdb_sha256").map_err(|_| {
                "this image carries no chipdb: pass --chipdb (the package file)".to_string()
            })?,
        };
        return Ok(Identity::Image {
            image_id: a.image_id.clone(),
            nextpnr_sha256: field("nextpnr_sha256")?,
            chipdb_sha256,
            engine: v["engine"].as_str().map(str::to_string),
        });
    }
    match (&a.nextpnr, &a.chipdb) {
        (Some(n), Some(c)) => Ok(Identity::Host {
            image_id: a.image_id.clone(),
            nextpnr: n.clone(),
            chipdb: c.clone(),
        }),
        _ => Err("vault point needs --image-identity, or --nextpnr and --chipdb".into()),
    }
}

pub(super) fn cmd_vault(a: &VaultArgs) -> Result<i32, CmdErr> {
    let out = match &a.cmd {
        VaultCmd::Describe => serde_json::to_value(opensstore_contract::adapter_describe()),
        VaultCmd::Point(p) => {
            let mut knobs = BTreeMap::new();
            for kv in &p.knobs {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| CmdErr::Setup(format!("--knob wants name=value, got {kv:?}")))?;
                knobs.insert(k.to_string(), v.to_string());
            }
            let req = PointRequest {
                flow: &p.flow,
                project: &p.project,
                top: &p.top,
                floorplan: p.floorplan.as_deref(),
                fp_scope: p.fp_scope.as_deref(),
                point: p.point.as_deref(),
                knobs: &knobs,
                attest: p.attest,
                identity: identity(p).map_err(CmdErr::Setup)?,
            };
            let process = |k: &str| std::env::var(k).ok();
            serde_json::to_value(crate::vault::point(&req, &process).map_err(CmdErr::Run)?)
        }
    }
    .expect("records serialize");
    println!("{out}");
    Ok(0)
}
