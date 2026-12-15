//! Contract 2 — the bind option point + knob table (KEY MATERIAL). Design intent: lib.rs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `num_hops`/`breakaway` are strings: key material, and a numeric reformat ("1.0" vs
/// "1") would fork identity. No serde derive: `canonical()`/`from_flat` are the ONE
/// wire form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindStyle {
    PlacementOnly,
    RoutingReuse,
    FuzzyRouting { num_hops: String, breakaway: String },
}

impl BindStyle {
    pub const fn as_str(&self) -> &'static str {
        match self {
            BindStyle::PlacementOnly => "placement-only",
            BindStyle::RoutingReuse => "routing-reuse",
            BindStyle::FuzzyRouting { .. } => "fuzzy-routing",
        }
    }
}

/// mono-fp placement scope: gens constrained to the region UNION vs each to its own
/// region. Key material — one spelling per state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonoFpScope {
    Union,
    PerGen,
}

impl MonoFpScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            MonoFpScope::Union => "union",
            MonoFpScope::PerGen => "per-gen",
        }
    }
}

/// Glue/REST confinement — ONE feature across modes, mode-specific implementations
/// (bind: complement of the placed gen bboxes + margin, confine_frozen.py; mono-fp:
/// complement of the AUTHORED region union, pre_place_mono.py). Default = Interspersed:
/// omitted values leave glue unconstrained in every build pathway. One canonical
/// spelling on both sides of the wall; the `confine_rest` knob-table entry mirrors
/// these values (pinned by test).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RestConfinement {
    Outside,
    #[default]
    Interspersed,
    /// Keep-out = the tiles the gens' REPLAYED ROUTING actually occupies (per-tile
    /// wire map) instead of the placed-cell bbox — glue may enter sparse tile
    /// pockets inside a gen box without contesting its wires. Bind-only: mono-fp has no
    /// routing to map.
    Heatmap,
}

impl RestConfinement {
    pub const fn as_str(self) -> &'static str {
        match self {
            RestConfinement::Outside => "outside",
            RestConfinement::Interspersed => "interspersed",
            RestConfinement::Heatmap => "heatmap",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "outside" => Ok(RestConfinement::Outside),
            "interspersed" => Ok(RestConfinement::Interspersed),
            "heatmap" => Ok(RestConfinement::Heatmap),
            other => Err(format!(
                "unknown confine_rest {other:?} (outside | interspersed | heatmap)"
            )),
        }
    }
}

/// The stored build modes. `cold-bind` is deliberately absent (= gens-only + bind-only,
/// display-derived).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpensstoreMode {
    Monolithic,
    /// Monolithic P&R with the floorplan applied to the whole design (one nextpnr
    /// pass, no gen store). `floorplan` = engine content key, mandatory: the mode is
    /// meaningless without one. `confine_rest` is canonicalized into every mono-fp
    /// row, using [`RestConfinement::default`] when omitted.
    MonoFp {
        scope: MonoFpScope,
        confine_rest: RestConfinement,
        floorplan: String,
    },
    /// `floorplan` = the engine-computed CONTENT key ([`crate::floorplan_content_key`]),
    /// never a path. `None` only on pre-key rows.
    GensOnly {
        floorplan: Option<String>,
    },
    BindOnly {
        bind_style: BindStyle,
        floorplan: Option<String>,
        /// Custom-knob DEVIATIONS from the style, by knob name (`knob.<name>` wire keys).
        /// Values verbatim — "48" vs "48.0" fork identity, like every key string here.
        /// Empty map = the stock point: canonical() emits nothing, so pre-knob build
        /// ids never move.
        knobs: BTreeMap<String, String>,
    },
}

/// Wire-key prefix of a custom knob inside a bind-only option point.
pub const CUSTOM_KNOB_PREFIX: &str = "knob.";

/// Eligibility gate for a knob entering option-point identity: keyed, bind-scope, and
/// not already spelled by a style preset (those are `bind_style`/`num_hops`/`breakaway`).
/// Also validates the VALUE spelling (enum membership; flags are "0"|"1" — key material
/// admits exactly one spelling per state).
pub fn custom_knob_check(name: &str, value: &str) -> Result<&'static KnobDef, String> {
    if STYLE_PRESETS
        .iter()
        .any(|p| p.sets.iter().any(|(n, _)| *n == name))
    {
        return Err(format!(
            "knob {name:?} is style material — pick a bind_style (and num_hops/breakaway \
             for fuzzy) instead of restating its knobs"
        ));
    }
    let k = knob(name).ok_or_else(|| {
        format!(
            "unknown knob {name:?} — custom-point eligible: {:?}",
            custom_knob_names()
        )
    })?;
    match k.keyed {
        Keyed::Keyed => {}
        Keyed::Unkeyed => {
            return Err(format!(
                "knob {name:?} is deliberately outside build identity ({}) — set its env \
                 directly; it cannot ride an option point",
                k.doc
            ));
        }
        Keyed::Recorded => {
            return Err(format!(
                "knob {name:?} is recorded provenance, never identity ({}) — it cannot \
                 ride an option point",
                k.doc
            ));
        }
    }
    if k.scope != KnobScope::Bind {
        return Err(format!(
            "knob {name:?} is gen-scope — bind option points carry bind knobs only"
        ));
    }
    match k.kind {
        KnobKind::Enum { values, .. } if !values.contains(&value) => Err(format!(
            "knob {name}={value:?} — want one of {}",
            values.join(" | ")
        )),
        KnobKind::Flag { .. } if value != "0" && value != "1" => Err(format!(
            "knob {name}={value:?} — flags are spelled 0 | 1 in key material"
        )),
        _ => Ok(k),
    }
}

/// The knob names eligible for a custom point, in table order.
pub fn custom_knob_names() -> Vec<&'static str> {
    KNOBS
        .iter()
        .filter(|k| {
            k.keyed == Keyed::Keyed
                && k.scope == KnobScope::Bind
                && !STYLE_PRESETS
                    .iter()
                    .any(|p| p.sets.iter().any(|(n, _)| *n == k.name))
        })
        .map(|k| k.name)
        .collect()
}

impl OpensstoreMode {
    /// `None` = the plan default (always for `Monolithic`).
    pub fn floorplan(&self) -> Option<&str> {
        match self {
            OpensstoreMode::Monolithic => None,
            OpensstoreMode::MonoFp { floorplan, .. } => Some(floorplan),
            OpensstoreMode::GensOnly { floorplan } | OpensstoreMode::BindOnly { floorplan, .. } => {
                floorplan.as_deref()
            }
        }
    }
}

impl OpensstoreMode {
    /// The custom-knob deviations; `None` off the bind point (only bind-only carries any).
    pub fn custom_knobs(&self) -> Option<&BTreeMap<String, String>> {
        match self {
            OpensstoreMode::BindOnly { knobs, .. } => Some(knobs),
            _ => None,
        }
    }

    /// `None` for non-bind flows. Fuzzy = `RoutingReuse` + a separate `fuzzy_rebind`
    /// report, so it maps to the same engine mode.
    pub fn bind_mode(&self) -> Option<BindMode> {
        match self {
            OpensstoreMode::Monolithic
            | OpensstoreMode::MonoFp { .. }
            | OpensstoreMode::GensOnly { .. } => None,
            OpensstoreMode::BindOnly { bind_style, .. } => Some(match bind_style {
                BindStyle::PlacementOnly => BindMode::PlacementOnly,
                BindStyle::RoutingReuse | BindStyle::FuzzyRouting { .. } => BindMode::RoutingReuse,
            }),
        }
    }
}

/// One option point, parsed STRICTLY: any unplanned key errors loudly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpensstoreOptions {
    pub mode: OpensstoreMode,
}

impl OpensstoreOptions {
    pub fn from_flat(flat: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut unclaimed: BTreeMap<&str, &str> =
            flat.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        let mode_raw = unclaimed.remove("mode").ok_or(
            "opensstore options missing `mode` (monolithic | mono-fp | gens-only | bind-only)",
        )?;
        let mode = match mode_raw {
            "monolithic" => OpensstoreMode::Monolithic,
            "mono-fp" => {
                let scope = match unclaimed
                    .remove("scope")
                    .ok_or("mono-fp requires `scope` (union | per-gen)")?
                {
                    "union" => MonoFpScope::Union,
                    "per-gen" => MonoFpScope::PerGen,
                    other => {
                        return Err(format!("unknown mono-fp scope {other:?} (union | per-gen)"))
                    }
                };
                let confine_rest = unclaimed
                    .remove("confine_rest")
                    .map(RestConfinement::parse)
                    .transpose()?
                    .unwrap_or_default();
                if confine_rest == RestConfinement::Heatmap {
                    return Err("confine_rest=heatmap is bind-only — mono-fp places \
                                everything fresh, there is no replayed routing to map \
                                (outside | interspersed)"
                        .into());
                }
                let floorplan = unclaimed
                    .remove("floorplan")
                    .ok_or("mono-fp requires `floorplan` (the engine content key)")?
                    .to_string();
                OpensstoreMode::MonoFp {
                    scope,
                    confine_rest,
                    floorplan,
                }
            }
            "gens-only" => OpensstoreMode::GensOnly {
                floorplan: unclaimed.remove("floorplan").map(str::to_string),
            },
            "bind-only" => {
                let style_raw = unclaimed.remove("bind_style").ok_or(
                    "bind-only requires `bind_style` (placement-only | routing-reuse | fuzzy-routing)",
                )?;
                let bind_style = match style_raw {
                    "placement-only" => BindStyle::PlacementOnly,
                    "routing-reuse" => BindStyle::RoutingReuse,
                    "fuzzy-routing" => BindStyle::FuzzyRouting {
                        num_hops: unclaimed
                            .remove("num_hops")
                            .ok_or("fuzzy-routing requires `num_hops`")?
                            .to_string(),
                        breakaway: unclaimed
                            .remove("breakaway")
                            .ok_or("fuzzy-routing requires `breakaway`")?
                            .to_string(),
                    },
                    other => {
                        return Err(format!(
                            "unknown bind_style {other:?} \
                             (placement-only | routing-reuse | fuzzy-routing)"
                        ))
                    }
                };
                let custom: Vec<&str> = unclaimed
                    .keys()
                    .copied()
                    .filter(|k| k.starts_with(CUSTOM_KNOB_PREFIX))
                    .collect();
                let mut knobs = BTreeMap::new();
                for key in custom {
                    let value = unclaimed.remove(key).expect("key just listed");
                    let name = &key[CUSTOM_KNOB_PREFIX.len()..];
                    custom_knob_check(name, value)?;
                    knobs.insert(name.to_string(), value.to_string());
                }
                OpensstoreMode::BindOnly {
                    bind_style,
                    floorplan: unclaimed.remove("floorplan").map(str::to_string),
                    knobs,
                }
            }
            "cold-bind" => {
                return Err(
                    "cold-bind is not a stored mode: it equals gens-only + bind-only (stated \
                     given) and surfaces only in the display path — record the gens-only and \
                     bind-only builds instead"
                        .to_string(),
                )
            }
            other => {
                return Err(format!(
                "unknown opensstore mode {other:?} (monolithic | mono-fp | gens-only | bind-only)"
            ))
            }
        };
        if !unclaimed.is_empty() {
            let keys: Vec<&str> = unclaimed.into_keys().collect();
            return Err(format!(
                "unplanned opensstore option(s) {keys:?} for mode {mode_raw:?} — if this option \
                 is real, teach the contract its place in the tree first"
            ));
        }
        Ok(OpensstoreOptions { mode })
    }

    /// The canonical key-material form. Absent knobs are ABSENT (not null): a future
    /// knob must never re-key builds that don't use it.
    pub fn canonical(&self) -> serde_json::Value {
        use serde_json::{Map, Value};
        let mut m = Map::new();
        match &self.mode {
            OpensstoreMode::Monolithic => {
                m.insert("mode".into(), "monolithic".into());
            }
            OpensstoreMode::MonoFp {
                scope,
                confine_rest,
                floorplan,
            } => {
                m.insert("mode".into(), "mono-fp".into());
                m.insert("scope".into(), scope.as_str().into());
                m.insert("confine_rest".into(), confine_rest.as_str().into());
                m.insert("floorplan".into(), floorplan.as_str().into());
            }
            OpensstoreMode::GensOnly { floorplan } => {
                m.insert("mode".into(), "gens-only".into());
                if let Some(fp) = floorplan {
                    m.insert("floorplan".into(), fp.as_str().into());
                }
            }
            OpensstoreMode::BindOnly {
                bind_style,
                floorplan,
                knobs,
            } => {
                m.insert("mode".into(), "bind-only".into());
                m.insert("bind_style".into(), bind_style.as_str().into());
                if let BindStyle::FuzzyRouting {
                    num_hops,
                    breakaway,
                } = bind_style
                {
                    m.insert("num_hops".into(), num_hops.as_str().into());
                    m.insert("breakaway".into(), breakaway.as_str().into());
                }
                if let Some(fp) = floorplan {
                    m.insert("floorplan".into(), fp.as_str().into());
                }
                for (name, value) in knobs {
                    m.insert(format!("{CUSTOM_KNOB_PREFIX}{name}"), value.as_str().into());
                }
            }
        }
        Value::Object(m)
    }
}

/// The engine's resolved bind mode. One canonical spelling on both sides of the wall.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BindMode {
    #[default]
    RoutingReuse,
    PlacementOnly,
}

impl BindMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            BindMode::RoutingReuse => "routing-reuse",
            BindMode::PlacementOnly => "placement-only",
        }
    }
}

// ── the knob table: ONE definition of every SPLIT_* knob. `name` is the
// knobs_key_projection field spelling — byte-stable key material. Consumers derive
// from this table (engine from_env/projection, launcher point wiring, --describe);
// they must never restate it. ──

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnobScope {
    Bind,
    Gen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyed {
    /// enters knobs_key_projection (output-affecting)
    Keyed,
    /// deliberately outside the key (read-only hook / cache policy)
    Unkeyed,
    /// recorded as provenance (gen impl record), never key material
    Recorded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnobKind {
    Flag {
        default_on: bool,
    },
    /// `default: None` = the knob is ABSENT when unset (canonical-form rule)
    Value {
        default: Option<&'static str>,
    },
    Enum {
        values: &'static [&'static str],
        default: &'static str,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct KnobDef {
    pub name: &'static str,
    pub env: &'static str,
    pub scope: KnobScope,
    pub keyed: Keyed,
    pub kind: KnobKind,
    pub doc: &'static str,
}

pub const KNOBS: &[KnobDef] = &[
    KnobDef {
        name: "reuse_routing",
        env: "SPLIT_BIND_REUSE_ROUTING",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Flag { default_on: true },
        doc: "replay cached gen signal routing over the placement lock (off = frozen \
              placement, routing from scratch)",
    },
    KnobDef {
        name: "faithful_reuse",
        env: "SPLIT_BIND_FAITHFUL_REUSE",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Flag { default_on: false },
        doc: "strict replay: keep gen routing verbatim instead of the rigidity policy",
    },
    KnobDef {
        name: "const_freeze",
        env: "SPLIT_BIND_CONST_FREEZE",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Flag { default_on: false },
        doc: "freeze const nets through the thaw. DERIVED default in from_env: explicit \
              env wins, else ON whenever reuse_routing is on — the derivation stays code",
    },
    KnobDef {
        name: "fuzzy_hops",
        env: "SPLIT_BIND_FUZZY_HOPS",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Value { default: None },
        doc: "fuzzy boundary softening depth; presence selects the fuzzy-routing style",
    },
    KnobDef {
        name: "fuzzy_breakaway",
        env: "SPLIT_FUZZY_BREAKAWAY",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Value {
            default: Some("0.5"),
        },
        doc: "fuzzy placement friction threshold; keyed only when fuzzy_hops is set. \
              Irregular SPLIT_FUZZY_ env prefix is wire-frozen",
    },
    KnobDef {
        name: "freq",
        env: "SPLIT_BIND_FREQ",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Value { default: None },
        doc: "bind target frequency (MHz) passed to the solver",
    },
    KnobDef {
        name: "confine_rest",
        env: "SPLIT_BIND_CONFINE_REST",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Enum {
            values: &["outside", "interspersed", "heatmap"],
            default: "interspersed",
        },
        doc: "glue/REST confinement — one feature, mode-specific implementations AND \
              unset defaults: BIND unset = outside (complement of \
              the placed gen bboxes — the HIL-proven stock behavior; interspersed \
              route-stalled the axi baseline); MONO-FP unset = interspersed \
              (this table default = the mono-fp/point default, matching the enum's \
              Rust Default). Values mirror the RestConfinement enum",
    },
    KnobDef {
        name: "replay_conflict",
        env: "SPLIT_BIND_REPLAY_CONFLICT",
        scope: KnobScope::Bind,
        keyed: Keyed::Keyed,
        kind: KnobKind::Enum {
            values: &["auto", "sever-all", "keep-one"],
            default: "auto",
        },
        doc: "cross-gen replay-collision policy",
    },
    KnobDef {
        name: "dump_state",
        env: "SPLIT_BIND_DUMP_STATE",
        scope: KnobScope::Bind,
        keyed: Keyed::Unkeyed,
        kind: KnobKind::Value { default: None },
        doc: "post-route state dump path (read-only hook)",
    },
    KnobDef {
        name: "no_glue_cache",
        env: "SPLIT_BIND_NO_GLUE_CACHE",
        scope: KnobScope::Bind,
        keyed: Keyed::Unkeyed,
        kind: KnobKind::Flag { default_on: false },
        doc: "bypass the glue-synth action cache (bit-identical by doctrine)",
    },
    KnobDef {
        name: "route_confine_margin",
        env: "SPLIT_GEN_ROUTE_CONFINE_MARGIN",
        scope: KnobScope::Gen,
        keyed: Keyed::Recorded,
        kind: KnobKind::Value { default: Some("0") },
        doc: "gen P&R routing-confinement margin (tiles beyond the region rect); \
              recorded per impl, surfaced as bind_stats confinement_margin",
    },
    KnobDef {
        name: "gen_seed",
        env: "GEN_SEED",
        scope: KnobScope::Gen,
        keyed: Keyed::Recorded,
        kind: KnobKind::Value { default: None },
        doc: "gen P&R seed; impl fitness material, never identity",
    },
    KnobDef {
        name: "gen_ff_spread",
        env: "SPLIT_GEN_FF_SPREAD",
        scope: KnobScope::Gen,
        keyed: Keyed::Recorded,
        kind: KnobKind::Flag { default_on: false },
        doc: "A2: spread boundary FFs evenly along the zone instead of \
              packing one end. Recorded per impl; a selection constraint like \
              gen_seed — impls built the other way do not fit",
    },
    KnobDef {
        name: "gen_heap_beta",
        env: "SPLIT_GEN_HEAP_BETA",
        scope: KnobScope::Gen,
        keyed: Keyed::Recorded,
        kind: KnobKind::Value {
            default: Some("0.4"),
        },
        doc: "gen placement spread: HeAP bin-fill limit (stock 0.4; lower spreads \
              cells across the region). Recorded per impl; a selection \
              constraint like gen_seed — impls built at other values do not fit",
    },
];

/// Accepted no-op envs `from_env` warns about — exported so a GUI can warn too.
pub const DEPRECATED_ENVS: &[(&str, &str)] = &[
    ("SPLIT_BIND_FROZEN_IMPORT", "frozen import is unconditional"),
    (
        "SPLIT_BIND_FF_ONLY",
        "configured only the deleted name-match lock path",
    ),
    ("SPLIT_BIND_NATIVE_SPLICE", "native import is unconditional"),
];

/// A bind style's knob values, by knob NAME (env derived via the table).
#[derive(Clone, Copy, Debug)]
pub struct StylePreset {
    pub style: &'static str,
    pub sets: &'static [(&'static str, &'static str)],
}

pub const STYLE_PRESETS: &[StylePreset] = &[
    StylePreset {
        style: "routing-reuse",
        sets: &[("reuse_routing", "1")],
    },
    StylePreset {
        style: "placement-only",
        sets: &[("reuse_routing", "0")],
    },
    StylePreset {
        style: "fuzzy-routing",
        sets: &[
            ("reuse_routing", "1"),
            ("fuzzy_hops", "2"),
            ("fuzzy_breakaway", "0.5"),
        ],
    },
];

pub fn knob(name: &str) -> Option<&'static KnobDef> {
    KNOBS.iter().find(|k| k.name == name)
}

/// The machine-readable option surface (`schema: 1`) — knobs, deprecations, style
/// presets, modes. GUIs/CLIs render from this instead of mirroring the table.
pub fn describe() -> serde_json::Value {
    use serde_json::json;
    let knobs: Vec<_> = KNOBS
        .iter()
        .map(|k| {
            let kind = match k.kind {
                KnobKind::Flag { default_on } => json!({"flag": {"default_on": default_on}}),
                KnobKind::Value { default } => json!({"value": {"default": default}}),
                KnobKind::Enum { values, default } => {
                    json!({"enum": {"values": values, "default": default}})
                }
            };
            json!({
                "name": k.name,
                "env": k.env,
                "scope": match k.scope { KnobScope::Bind => "bind", KnobScope::Gen => "gen" },
                "keyed": match k.keyed {
                    Keyed::Keyed => "keyed",
                    Keyed::Unkeyed => "unkeyed",
                    Keyed::Recorded => "recorded",
                },
                "kind": kind,
                "doc": k.doc,
            })
        })
        .collect();
    json!({
        "schema": 1,
        "modes": ["monolithic", "mono-fp", "gens-only", "bind-only"],
        "mono_fp": {
            "scopes": [MonoFpScope::Union.as_str(), MonoFpScope::PerGen.as_str()],
            "confine_rest": [RestConfinement::Outside.as_str(), RestConfinement::Interspersed.as_str()],
        },
        "bind_styles": STYLE_PRESETS.iter().map(|p| p.style).collect::<Vec<_>>(),
        "style_presets": STYLE_PRESETS.iter().map(|p| json!({
            "style": p.style,
            "sets": p.sets.iter().map(|(n, v)| json!({"knob": n, "value": v})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "knobs": knobs,
        "custom_knobs": {
            "key_prefix": CUSTOM_KNOB_PREFIX,
            "eligible": custom_knob_names(),
        },
        "deprecated_envs": DEPRECATED_ENVS.iter().map(|(e, w)| json!({"env": e, "why": w})).collect::<Vec<_>>(),
    })
}

pub fn knob_by_env(env: &str) -> Option<&'static KnobDef> {
    KNOBS.iter().find(|k| k.env == env)
}
