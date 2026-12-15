//! exec — where the tools are, and how they run.
//!
//! The execution boundary, in dependency order:
//!
//!   config — `sstore.toml`, the durable configuration file (knobs live in a
//!             file, not the environment). A leaf: depends on nothing.
//!   runtime — `runtime.toml`, the per-tool execution contract a distribution backend
//!             writes (each tool declares its own backend; the flow is a hybrid).
//!             Reads `config` for the store root.
//!   runner  — the process boundary itself: run a command natively, or in the warm
//!             container. Asks `runtime` which.
//!
//! Grouped because they are one question — *where do the tools live and how do we invoke
//! them* — and because the chain config → runtime → runner is internal: the rest of the
//! crate only ever wants `runtime::current()` and the `runner` entry points.

pub mod config;
pub mod runner;
pub mod runtime;
