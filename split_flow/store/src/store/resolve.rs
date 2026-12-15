//! resolve.rs — fitness predicates + the deterministic selection policy behind
//! `sstore resolve`: constraints come from GEN_SEED / the design XDC, entries from the
//! store.

use serde_json::Value;

/// One impl entry as the policy sees it, projected from its impl.json.
#[derive(Clone, Debug)]
pub struct ImplRecord {
    pub impl_id: String,
    /// EVERY seed this exact artifact was produced under. impl_id is a pure content hash
    /// so two seeds that converge to byte-identical output are ONE impl, and
    /// publish MERGES the new seed in rather than losing it (else a seed-constrained caller
    /// would re-build the same bytes forever). An unseeded build contributes a None entry.
    pub seeds: Vec<Option<String>>,
    /// requested clock period recorded at build time from the gen XDC. Kept as the literal
    /// XDC token (e.g. "10.0") — exact STRING match, which also keeps floats out of
    /// comparisons entirely.
    pub requested_period: Option<String>,
    /// wrapper_top the obit was packed with. The obit artifact bakes per-instance wrapper
    /// names in, so an impl whose wrapper doesn't match this consumer would crash
    /// the bind on name-match — treated as UNFIT here, which turns a crash into a clean
    /// rebuild.
    pub wrapper_top: Option<String>,
    /// gen placement spread (contract knob gen_heap_beta): recorded at build
    /// time; absent on pre-knob impls means the stock value. A constraint like seed —
    /// impls built at another spread are UNFIT for a consumer requesting this one.
    pub heap_beta: Option<String>,
    /// boundary-FF spread flag (knob gen_ff_spread): "0"/"1"; absent on
    /// pre-knob impls means "0" (packed). Constraint like heap_beta.
    pub ff_spread: Option<String>,
    /// routing-confinement margin the gen P&R ran under; absent means the contract default.
    pub route_confine_margin: Option<String>,
    /// `SPLIT_GEN_SYNTH_FLAGS` the gen was synthesized with; absent or null means none.
    pub synth_flags: Option<String>,
    /// true when a VERIFIED oracle measurement backs this impl: the impl dir
    /// carries an `oracle.json` sidecar (folded in by store::read_impls as
    /// `oracle_sidecar`) with at least one record whose fidelity class is citable
    /// (lut-faithful | otter-sound; cpu-blocked/failed records exist but do
    /// not verify). Ranks above estimate-only. An `oracle_fmax` impl.json field (reserved,
    /// never populated) also counts, for forward compat.
    pub oracle_verified: bool,
    /// the best (max) citable oracle fmax across the impl's verified sidecar records —
    /// the clock-widening input. None when not oracle-verified.
    pub oracle_fmax_mhz: Option<f64>,
    /// true when a DIRECT hil.json sidecar on this record carries a PASS.
    /// The rank class sits ABOVE oracle-verified: silicon-proven beats analysis-proven.
    /// Today only BIND packages receive hil sidecars (`sstore hil record`); gen impls are
    /// RECORDED-ONLY by design — bind-flight history is a QUERY (`sstore hil list
    /// --gen-impl`), never denormalized onto gens, so store::read_impls deliberately does
    /// not fold hil into the gen path and gen ranking is unchanged.
    pub hil_passed: bool,
    /// recency tiebreak (unix seconds); newer wins within a fitness class.
    pub timestamp: i64,
}

/// The fidelity classes whose fmax is citable (cpu-blocked has no number;
/// failed is never memoized). Shared with pipeline_oracle's class constants by value —
/// a rename there is a schema change and must be deliberate.
const CITABLE_CLASSES: &[&str] = &["lut-faithful", "otter-sound"];

impl ImplRecord {
    pub fn from_json(v: &Value) -> Option<ImplRecord> {
        // the oracle sidecar (an array of oracle records): verified = any record in a
        // citable fidelity class; the widening fmax = the max across those records' clocks.
        let citable = |rec: &&Value| {
            rec.get("fidelity_class")
                .and_then(|c| c.as_str())
                .map(|c| CITABLE_CLASSES.contains(&c))
                .unwrap_or(false)
        };
        let sidecar = v.get("oracle_sidecar").and_then(|s| s.as_array());
        let oracle_verified = v.get("oracle_fmax").map(|s| !s.is_null()).unwrap_or(false)
            || sidecar.map_or(false, |a| a.iter().any(|r| citable(&r)));
        let oracle_fmax_mhz = sidecar
            .into_iter()
            .flatten()
            .filter(citable)
            .flat_map(|rec| {
                rec.get("clocks")
                    .and_then(|c| c.as_array())
                    .into_iter()
                    .flatten()
            })
            .filter_map(|clk| clk.get("fmax_mhz").and_then(|x| x.as_f64()))
            .fold(None, |m: Option<f64>, f| Some(m.map_or(f, |m| m.max(f))));
        // a DIRECT hil sidecar (folded in by a bind-package-selection caller as
        // "hil_sidecar"): any PASS verdict promotes the record to the top rank class.
        let hil_passed = v
            .get("hil_sidecar")
            .and_then(|s| s.as_array())
            .map(|a| {
                a.iter()
                    .any(|r| r.get("verdict").and_then(|x| x.as_str()) == Some("PASS"))
            })
            .unwrap_or(false);
        Some(ImplRecord {
            impl_id: v.get("impl_id")?.as_str()?.to_string(),
            seeds: v
                .get("seeds")
                .and_then(|s| s.as_array())
                .map(|a| {
                    a.iter()
                        .map(|x| x.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![None]),
            requested_period: v
                .get("requested_period")
                .and_then(|s| s.as_str())
                .map(String::from),
            wrapper_top: v
                .get("wrapper_top")
                .and_then(|s| s.as_str())
                .map(String::from),
            heap_beta: v
                .get("heap_beta")
                .and_then(|s| s.as_str())
                .map(String::from),
            ff_spread: v
                .get("ff_spread")
                .and_then(|s| s.as_str())
                .map(String::from),
            route_confine_margin: v
                .get("route_confine_margin")
                .and_then(|s| s.as_str())
                .map(String::from),
            synth_flags: v
                .get("synth_flags")
                .and_then(|s| s.as_str())
                .map(String::from),
            oracle_verified,
            oracle_fmax_mhz,
            hil_passed,
            timestamp: v.get("timestamp").and_then(|s| s.as_i64()).unwrap_or(0),
        })
    }
}

/// The constraints a consumer brings. Seed: unspecified ⇒ any impl fits; specified ⇒ only an
/// impl built with that seed (GEN_SEED is a constraint, not a key — seed sweeps coexist under
/// one spec). Clock: exact requested-period match (fmax≥period widening waits for
/// an oracle-backed rank field); `None` ⇒ no clock constraint. wrapper_top: see ImplRecord.
#[derive(Default, Clone)]
pub struct Constraints {
    pub seed: Option<String>,
    pub requested_period: Option<String>,
    pub wrapper_top: Option<String>,
    /// effective gen placement spread the consumer builds at (env or the contract
    /// default) — `None` only in legacy callers, which then accept any impl.
    pub heap_beta: Option<String>,
    /// effective boundary-FF spread ("0"/"1"); `None` accepts any impl.
    pub ff_spread: Option<String>,
    /// effective route-confine margin; `None` accepts any impl.
    pub route_confine_margin: Option<String>,
    /// effective synth flags ("" = none); `None` accepts any impl.
    pub synth_flags: Option<String>,
}

pub fn fits(entry: &ImplRecord, c: &Constraints) -> bool {
    if let Some(want) = &c.seed {
        // membership, not equality: the impl fits if ANY of its recorded builds used the seed
        if !entry
            .seeds
            .iter()
            .any(|s| s.as_deref() == Some(want.as_str()))
        {
            return false;
        }
    }
    if let Some(want) = &c.requested_period {
        if entry.requested_period.as_deref() != Some(want.as_str()) {
            // Clock widening: a period mismatch may still fit WHEN a verified oracle
            // measurement exists AND its fmax meets the requested period —
            // fmax_mhz >= 1000/period_ns. Applies ONLY to oracle-backed
            // candidates; exact-period match stays the rule for everything else (nextpnr
            // estimates never widen — they are never citable).
            let widened = match (entry.oracle_fmax_mhz, want.parse::<f64>()) {
                (Some(fmax), Ok(period_ns)) if period_ns > 0.0 => fmax >= 1000.0 / period_ns,
                _ => false,
            };
            if !widened {
                return false;
            }
        }
    }
    if let Some(want) = &c.heap_beta {
        // absent on pre-knob impls means the stock/default value — the contract table
        // is the ONE spelling of that default (rule_options gen_heap_beta).
        let got = entry.heap_beta.as_deref().unwrap_or(
            opensstore_contract::knob("gen_heap_beta")
                .and_then(|k| match k.kind {
                    opensstore_contract::KnobKind::Value { default } => default,
                    _ => None,
                })
                .unwrap_or("0.4"),
        );
        if got != want.as_str() {
            return false;
        }
    }
    if let Some(want) = &c.ff_spread {
        // absent on pre-knob impls means "0" (packed) — the flag's off state.
        let got = entry.ff_spread.as_deref().unwrap_or("0");
        if got != want.as_str() {
            return false;
        }
    }
    if let Some(want) = &c.route_confine_margin {
        let got = entry
            .route_confine_margin
            .clone()
            .unwrap_or_else(default_route_confine_margin);
        if &got != want {
            return false;
        }
    }
    if let Some(want) = &c.synth_flags {
        if entry.synth_flags.as_deref().unwrap_or("") != want.as_str() {
            return false;
        }
    }
    if let (Some(want), Some(got)) = (&c.wrapper_top, &entry.wrapper_top) {
        if want != got {
            return false;
        }
    }
    true
}

fn default_route_confine_margin() -> String {
    opensstore_contract::knob("route_confine_margin")
        .and_then(|k| match k.kind {
            opensstore_contract::KnobKind::Value { default } => default,
            _ => None,
        })
        .expect("route_confine_margin is a defaulted value knob")
        .to_string()
}

/// Deterministic total order over fitting impls: fitness
/// class (oracle-verified above estimate-only) → recency → impl_id tiebreak. Same store state
/// ⇒ same selection, machine-independent (no dependence on directory-listing order).
pub fn select<'a>(entries: &'a [ImplRecord], c: &Constraints) -> Option<&'a ImplRecord> {
    entries.iter().filter(|e| fits(e, c)).max_by(|a, b| {
        // class order: hil-passed (silicon-proven) > oracle-verified
        // (analysis-proven) > estimate-only; then newer, then LARGER impl_id last so we
        // invert it to make the SMALLEST impl_id the final tiebreak winner.
        a.hil_passed
            .cmp(&b.hil_passed)
            .then(a.oracle_verified.cmp(&b.oracle_verified))
            .then(a.timestamp.cmp(&b.timestamp))
            .then(b.impl_id.cmp(&a.impl_id))
    })
}

/// Selection with the numbers: how many candidates existed, how many fit, and WHY the
/// chosen one won — a pick is meaningless without its denominator.
pub struct Selection {
    pub candidates: usize,
    pub fit: usize,
    pub chosen: Option<ImplRecord>,
    pub reason: String,
}

pub fn select_report(entries: &[ImplRecord], c: &Constraints) -> Selection {
    let fit = entries.iter().filter(|e| fits(e, c)).count();
    let chosen = select(entries, c).cloned();
    let reason = match &chosen {
        None if entries.is_empty() => "no impls under this spec".to_string(),
        None => format!(
            "none of {} impl(s) fit the constraints (seed={:?}, period={:?}, wrapper={:?})",
            entries.len(),
            c.seed,
            c.requested_period,
            c.wrapper_top
        ),
        Some(e) => format!(
            "{} of {} fit; picked {} (ts={})",
            fit,
            entries.len(),
            if e.hil_passed {
                "newest hil-passed"
            } else if e.oracle_verified {
                "newest oracle-verified"
            } else {
                "newest estimate-only"
            },
            e.timestamp
        ),
    };
    Selection {
        candidates: entries.len(),
        fit,
        chosen,
        reason,
    }
}

#[cfg(test)]
#[path = "../tests/resolve_tests.rs"]
mod tests;
