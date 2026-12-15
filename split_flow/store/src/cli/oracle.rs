//! `sstore oracle` — the Vivado-STA pipeline as a memoized Action.

use super::*;
use crate::pipeline::oracle;

// ── sstore oracle ───────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_oracle(a: &OracleArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    // precedence per input: CLI flag > sstore.toml [oracle] > repo default.
    let env = oracle::OracleEnv {
        cwd: c.cwd.clone(),
        store_root: c.store_root(None),
        runner: a
            .runner
            .clone()
            .or_else(|| c.cfg.get_path("oracle", "runner"))
            .unwrap_or_else(|| c.repo_root.join("tools/vivado_sta/run_sta.sh")),
        rapidwright_jar: a
            .rapidwright_jar
            .clone()
            .or_else(|| c.cfg.get_path("oracle", "rapidwright_jar"))
            .unwrap_or_else(|| c.repo_root.join("tools/vivado_sta/rapidwright-new.jar")),
        vivado_version: a
            .vivado_version
            .clone()
            .or_else(|| c.cfg.get("oracle", "vivado_version").map(String::from))
            .unwrap_or_else(|| "2025.2".to_string()),
        vivado_bin: c.cfg.get_path("oracle", "vivado_bin"),
        host_pin: c.cfg.get("oracle", "host").map(String::from),
        period_ns: a.period.clone(),
        oracle_data: a.oracle_data.clone(),
    };
    // all-or-none enforced by clap `requires`; build the artifact target when present
    let artifact = a.artifact_dir.as_ref().map(|dir| oracle::ArtifactTarget {
        dir: dir.clone(),
        fasm: a.artifact_fasm.clone().expect("clap requires"),
        top: a.artifact_top.clone().expect("clap requires"),
        prefix: a.artifact_prefix.clone(),
    });
    Ok(oracle::run_oracle(
        &env,
        a.print_key,
        a.force,
        artifact.as_ref(),
    )?)
}
