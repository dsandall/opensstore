//! `sstore hil` — HIL verdicts as store provenance.

use super::*;

// ── sstore hil ──────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_hil(a: &HilArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    match &a.cmd {
        HilCmd::Record(r) => {
            let args = crate::hil::RecordArgs {
                store_root: c.store_root(None),
                repo_root: c.repo_root.clone(),
                key: r.key.clone(),
                verdict: r.verdict.clone(),
                board: r.board.clone(),
                board_host: r.board_host.clone(),
                bit_path: r.bit.clone(),
                test_cmd: r.test_cmd.clone(),
            };
            println!("{}", crate::hil::record(&args)?);
        }
        HilCmd::List(l) => {
            let root = c.store_root(l.store.as_deref());
            print!("{}", crate::hil::list(&root, l.gen_impl.as_deref())?);
        }
    }
    Ok(0)
}
