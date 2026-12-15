//! opensstore-contract — the wire contracts the launcher (`shortshift`) and the sstore
//! engine (`store`) both depend on. Types + serde only: no engine logic, no IO, no env
//! reads. One definition per contract, one canonical spelling per value — a drift is a
//! compile or deserialize error, never a silently forked identity.
//!
//! The three contracts, one `rule_*` module each:
//!
//! * [`rule_execution`] — `runtime.toml`, the EXECUTION contract. Launcher writes,
//!   engine reads. Which tool runs where (native binary vs container image), chipdb and
//!   prjxray locations. Executability, not key material. Invariants: a native tool
//!   states its binary; the bulk (yosys + bitgen pair) runs as one unit — one backend,
//!   at most one image.
//!
//! * [`rule_options`] — the bind OPTION POINT, the vault's stored build identity.
//!   KEY MATERIAL end to end: `build_id` hashes the canonical form, so every value here
//!   follows the key discipline — strings never numerics (reformatting forks identity),
//!   absent knobs absent rather than null (a future knob must not re-key old builds),
//!   strict parsing (an ignored option is a forked identity), and exactly one wire
//!   spelling (the hand-built `canonical()`/`from_flat`, deliberately no serde derive).
//!   `cold-bind` is not a point: it is gens-only + bind-only, display-derived only.
//!   The floorplan axis is a CONTENT key, never a path.
//!
//! * [`rule_results`] — `bind_stats.json`, the RESULT schema. Engine writes, launcher
//!   reads. Typed here is the consumed cross-boundary subset; the engine emits a
//!   superset (collectors parse it loosely, so field names/types are wire-stable).
//!   Today one-sided (the engine composes json by hand); making the engine write
//!   through these types is planned.
//!
//! * [`rule_adapter`] — opensstore's answer to the shortshift adapter protocol
//!   (`sstore vault describe|point`). The launcher reads these as JSON and links none of
//!   this crate; the generic half lives in `shortshift-contract` (shortshift repo), which
//!   this crate depends on and re-exports.
//!
//! Everything re-exports at the root (`opensstore_contract::ToolId` etc.).

pub mod rule_adapter;
pub mod rule_execution;
pub mod rule_options;
pub mod rule_results;

pub use rule_adapter::*;
pub use rule_execution::*;
pub use rule_options::*;
pub use rule_results::*;
pub use shortshift_contract;

#[cfg(test)]
mod tests;
