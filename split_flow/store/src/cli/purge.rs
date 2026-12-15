//! `sstore purge` — store GC with explicit, printed policies (dry-run by default).

use super::*;
use crate::store;

// ── sstore purge ────────────────────────────────────────────────────────────────────────────

pub(super) fn cmd_purge(a: &PurgeArgs) -> Result<i32, CmdErr> {
    let c = setup()?;
    let root = c.store_root(a.store.as_deref());
    let (plan, had_lockfile) = store::purge_plan(&root, &c.cwd, a.older_than_days);
    println!(
        "[sstore purge] policy: age >= {} day(s), pinned entries kept ({}); store {}",
        a.older_than_days,
        if had_lockfile {
            format!(
                "sstore.lock present, {} pinned entr(ies) kept",
                plan.locked_kept
            )
        } else {
            "NO sstore.lock — nothing is pinned".to_string()
        },
        root.display()
    );
    let tagged = plan
        .impls
        .iter()
        .map(|i| ("impl  ", i))
        .chain(plan.actions.iter().map(|i| ("action", i)));
    for (tag, item) in tagged {
        println!(
            "  {tag} {}  {} bytes, {}d old ({})",
            item.path.display(),
            item.bytes,
            item.age_days,
            item.age_basis
        );
    }
    let cand_bytes: u64 = plan
        .impls
        .iter()
        .chain(plan.actions.iter())
        .map(|i| i.bytes)
        .sum();
    println!(
        "[sstore purge] candidates: {} of {} gen impl(s), {} of {} action package(s); \
         {} of {} store bytes",
        plan.impls.len(),
        plan.impl_total,
        plan.actions.len(),
        plan.action_total,
        cand_bytes,
        plan.bytes_total
    );
    if !a.apply {
        println!("[sstore purge] DRY RUN — nothing deleted; pass --apply to delete");
        return Ok(0);
    }
    let (dirs, blobs, blob_bytes) = store::purge_apply(&root, &plan)?;
    println!(
        "[sstore purge] deleted {dirs} entr(ies) ({cand_bytes} bytes) + swept \
         {blobs} unreferenced CAS blob(s) ({blob_bytes} bytes)"
    );
    Ok(0)
}
