//! Contract 4 — opensstore's answer to the shortshift adapter protocol
//! (`shortshift_contract::adapter`). The launcher does not link this crate: it asks
//! `sstore vault describe` for the option surface below and `sstore vault point` for each
//! build's record. Design intent: lib.rs.

use crate::rule_options::*;
use shortshift_contract::adapter::{self, Describe, KnobKind as AKind, PointDef};

/// The collectable points, in collection order. Bind points follow STYLE_PRESETS
/// (routing-reuse first: after a store wipe its run is the measured cold profile).
/// mono-fp is collected only when named: its scope × confine axes are experiment
/// material, not part of the stock sweep. The bind points are too while the split flow
/// is a preview, so a plain `vault collect` measures monolithic only.
pub fn collect_points() -> Vec<PointDef> {
    let mut points: Vec<PointDef> = STYLE_PRESETS
        .iter()
        .map(|p| PointDef {
            label: p.style.to_string(),
            flow: "bind".into(),
            // the split flow is a preview: collected only when named (--only <style>)
            stock: false,
            requires: vec!["floorplan".into()],
            takes_knobs: true,
            // an engine failure on a bind point is a measured result, not a broken sweep
            fatal: false,
            child_records: false,
        })
        .collect();
    points.push(PointDef {
        label: "monolithic".into(),
        flow: "mono".into(),
        stock: true,
        requires: vec![],
        takes_knobs: false,
        fatal: true,
        child_records: false,
    });
    points.push(PointDef {
        label: "mono-fp".into(),
        flow: "mono-fp".into(),
        stock: false,
        requires: vec!["floorplan".into(), "fp_scope".into()],
        takes_knobs: false,
        fatal: true,
        // the child `shortshift build --flow mono-fp` writes the complete record
        // (scope, confine_rest, floorplan key, monofp_preplace)
        child_records: true,
    });
    points
}

fn adapter_knob(k: &KnobDef) -> adapter::Knob {
    adapter::Knob {
        name: k.name.into(),
        env: k.env.into(),
        scope: match k.scope {
            KnobScope::Bind => "bind",
            KnobScope::Gen => "gen",
        }
        .into(),
        keyed: match k.keyed {
            Keyed::Keyed => adapter::Keyed::Keyed,
            Keyed::Unkeyed => adapter::Keyed::Unkeyed,
            Keyed::Recorded => adapter::Keyed::Recorded,
        },
        kind: match k.kind {
            KnobKind::Flag { default_on } => AKind::Flag { default_on },
            KnobKind::Value { default } => AKind::Value {
                default: default.map(str::to_string),
            },
            KnobKind::Enum { values, default } => AKind::Enum {
                values: values.iter().map(|v| v.to_string()).collect(),
                default: default.into(),
            },
        },
        doc: k.doc.into(),
    }
}

/// `sstore vault describe`: the knob table and collect points in the protocol's shape,
/// plus the rest of [`describe`] (modes, presets, deprecations) as pass-through surface.
pub fn adapter_describe() -> Describe {
    let mut surface = match describe() {
        serde_json::Value::Object(m) => m,
        _ => unreachable!("describe() is an object"),
    };
    surface.remove("knobs");
    surface.remove("schema");
    Describe {
        schema: adapter::SCHEMA,
        toolchain: "opensstore".into(),
        knobs: KNOBS.iter().map(adapter_knob).collect(),
        points: collect_points(),
        surface,
    }
}
