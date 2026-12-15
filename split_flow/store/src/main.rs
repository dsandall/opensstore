//! sstore — the shortshift split-store engine. A memoizer, not a scheduler:
//! it addresses gen artifacts by spec (spec.rs), stores/queries impls (store.rs), and selects
//! by a deterministic policy (store::resolve). The gen build recipe lives in
//! pipeline/gen.rs, the bind in pipeline/bind.rs. Where the tools live and how
//! they run — natively or in the warm container — is `exec` (config/runtime/runner);
//! Rust↔Python interop is process-boundary only (exec::runner).

mod boundary;
mod cli;
mod exec;
mod floorplan;
mod hil;
mod layout;
mod parse;
mod part;
mod pipeline;
mod spec;
mod store;
mod vault;

fn main() {
    std::process::exit(cli::run());
}
