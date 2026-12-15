//! pipeline — the four build pipelines and the composer they share.
//!
//! `tools` is the composer: every literal a subprocess sees (argv, env names, shell/yosys
//! script strings) is a pure function of typed inputs there, while the pipelines keep the
//! sequencing and the decisions and pass decision DATA in. `Knobs` IS that data, so it lives
//! here at the root rather than in `bind`, so no pipeline reaches into a sibling.
//!
//! Everything here depends DOWNWARD only — on spec, store, exec. Nothing outside reaches in.

pub mod bind;
pub mod frontend;
pub mod gen;
pub mod glue;
pub mod oracle;
pub mod tools;

pub(crate) fn env_nonempty(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|s| !s.is_empty())
}

/// unset / "" / "0" = off, else on.
pub(crate) fn env_flag(name: &str, default: &str) -> bool {
    let v = std::env::var(name).unwrap_or_else(|_| default.to_string());
    !(v.is_empty() || v == "0")
}

/// The mode knobs, decoded once.
pub struct Knobs {
    pub reuse_routing: bool,
    pub faithful_reuse: bool,
    pub const_freeze: bool,
    pub fuzzy_hops: Option<String>,
    pub freq: Option<String>,
    pub dump_state: Option<String>,
    pub confine_rest: Option<opensstore_contract::RestConfinement>,
    pub no_glue_cache: bool,
    /// SPLIT_BIND_REPLAY_CONFLICT: cross-gen replay-collision policy,
    /// "sever-all" (default: drop BOTH nets' reused routing) | "keep-one" (legacy
    /// branch-sever). Output-affecting ⇒ rides the bind key.
    pub replay_conflict: String,
}

/// TWO bind modes: routing-reuse, and placement-only = frozen import with the routing
/// re-solved from scratch. ONE definition in `opensstore-contract`, which the launcher's
/// vault also reads, so the spelling can't drift between engine and launcher.
pub use opensstore_contract::BindMode;

/// The contract knob table's env for `name` — from_env reads env names through this
/// so the table is the ONE definition (a rename there is the only rename).
fn knob_env(name: &str) -> &'static str {
    opensstore_contract::knob(name)
        .unwrap_or_else(|| panic!("knob {name:?} missing from the contract table"))
        .env
}

/// Flag knob: env name AND default from the table.
fn knob_flag(name: &str) -> bool {
    let k = opensstore_contract::knob(name)
        .unwrap_or_else(|| panic!("knob {name:?} missing from the contract table"));
    let default = match k.kind {
        opensstore_contract::KnobKind::Flag { default_on: true } => "1",
        opensstore_contract::KnobKind::Flag { default_on: false } => "",
        _ => panic!("knob {name:?} is not a flag"),
    };
    env_flag(k.env, default)
}

impl Knobs {
    pub fn from_env() -> Result<Knobs, String> {
        let reuse_routing = knob_flag("reuse_routing");
        // frozen import is unconditional; these knobs are accepted no-ops
        for (env, why) in opensstore_contract::DEPRECATED_ENVS {
            if std::env::var_os(env).is_some() {
                // stderr: --print-plan's stdout must stay pure JSON
                eprintln!("[sstore bind] note: {env} is deprecated — {why}; the knob is ignored");
            }
        }
        Ok(Knobs {
            reuse_routing,
            faithful_reuse: knob_flag("faithful_reuse"),
            // const handling under reuse: explicit env always wins, else ON
            // for every reuse bind (fold-const is structurally unroutable on dense gens)
            const_freeze: knob_flag("const_freeze") || reuse_routing,
            fuzzy_hops: env_nonempty(knob_env("fuzzy_hops")),
            freq: env_nonempty(knob_env("freq")),
            dump_state: env_nonempty(knob_env("dump_state")),
            // Materialize the default so plan/stats/env all state what ran; an omitted
            // knob must not rely on a Python hook's private fallback. The bind's unset case
            // is Outside — the HIL-proven stock confinement (an interspersed default
            // route-stalled the axi baseline). RestConfinement::default() (Interspersed)
            // belongs to the mono-fp point, which never reads here.
            confine_rest: Some(match env_nonempty(knob_env("confine_rest")) {
                Some(v) => opensstore_contract::RestConfinement::parse(&v)
                    .map_err(|e| format!("{}: {e}", knob_env("confine_rest")))?,
                None => opensstore_contract::RestConfinement::Outside,
            }),
            no_glue_cache: knob_flag("no_glue_cache"),
            replay_conflict: {
                let k = opensstore_contract::knob("replay_conflict").expect("in table");
                let opensstore_contract::KnobKind::Enum { values, default } = k.kind else {
                    panic!("replay_conflict is not an enum knob")
                };
                let v = env_nonempty(k.env).unwrap_or_else(|| default.into());
                if !values.contains(&v.as_str()) {
                    return Err(format!("{}={v:?} — want {}", k.env, values.join(" | ")));
                }
                v
            },
        })
    }

    pub fn mode(&self) -> BindMode {
        if self.reuse_routing {
            BindMode::RoutingReuse
        } else {
            BindMode::PlacementOnly
        }
    }
}
