//! Unit tests for `resolve.rs`.

use super::*;

fn rec(id: &str, seed: Option<&str>, period: Option<&str>, oracle: bool, ts: i64) -> ImplRecord {
    ImplRecord {
        impl_id: id.to_string(),
        seeds: vec![seed.map(String::from)],
        requested_period: period.map(String::from),
        wrapper_top: None,
        heap_beta: None,
        ff_spread: None,
        route_confine_margin: None,
        synth_flags: None,
        oracle_verified: oracle,
        oracle_fmax_mhz: None,
        hil_passed: false,
        timestamp: ts,
    }
}

#[test]
fn selection_is_deterministic_under_shuffle() {
    let base = vec![
        rec("c", None, None, false, 100),
        rec("a", None, None, true, 50), // oracle beats the newer estimate-only "c"
        rec("b", None, None, false, 100),
    ];
    let want = select(&base, &Constraints::default())
        .unwrap()
        .impl_id
        .clone();
    assert_eq!(want, "a");
    // shuffle every rotation → same pick
    for k in 0..base.len() {
        let mut v = base.clone();
        v.rotate_left(k);
        v.reverse();
        assert_eq!(select(&v, &Constraints::default()).unwrap().impl_id, want);
    }
}

#[test]
fn recency_then_impl_id_tiebreak() {
    // same class, same timestamp → smallest impl_id wins (stable, machine-independent).
    let v = vec![
        rec("b", None, None, false, 100),
        rec("a", None, None, false, 100),
        rec("c", None, None, false, 100),
    ];
    assert_eq!(select(&v, &Constraints::default()).unwrap().impl_id, "a");
    // a newer entry beats an older one regardless of impl_id order.
    let v2 = vec![
        rec("a", None, None, false, 100),
        rec("z", None, None, false, 200),
    ];
    assert_eq!(select(&v2, &Constraints::default()).unwrap().impl_id, "z");
}

#[test]
fn seed_constraint_filters() {
    let v = vec![
        rec("a", Some("1"), None, false, 10),
        rec("b", Some("2"), None, false, 20),
    ];
    // unspecified seed → any fits (newest = b)
    assert_eq!(select(&v, &Constraints::default()).unwrap().impl_id, "b");
    // specified seed → only that impl
    let c = Constraints {
        seed: Some("1".into()),
        ..Default::default()
    };
    assert_eq!(select(&v, &c).unwrap().impl_id, "a");
    let c2 = Constraints {
        seed: Some("9".into()),
        ..Default::default()
    };
    assert!(select(&v, &c2).is_none());
    let rep = select_report(&v, &c2);
    assert_eq!((rep.candidates, rep.fit), (2, 0));
    assert!(rep.reason.contains("none of 2"));
}

#[test]
fn clock_is_exact_period_match() {
    let v = vec![
        rec("a", None, Some("10.0"), false, 10),
        rec("b", None, Some("20.0"), false, 20),
    ];
    let c = Constraints {
        requested_period: Some("10.0".into()),
        ..Default::default()
    };
    assert_eq!(select(&v, &c).unwrap().impl_id, "a");
    let c2 = Constraints {
        requested_period: Some("15.0".into()),
        ..Default::default()
    };
    assert!(
        select(&v, &c2).is_none(),
        "no widening without an oracle sidecar (estimates never widen)"
    );
}

#[test]
fn oracle_backed_clock_widening_q2() {
    // impl built at period 20.0 with a VERIFIED oracle fmax of 150 MHz: it fits a
    // 10.0 ns (100 MHz) request via the widening, but not a 5.0 ns (200 MHz) one.
    let mut e = rec("a", None, Some("20.0"), true, 10);
    e.oracle_fmax_mhz = Some(150.0);
    let want_10 = Constraints {
        requested_period: Some("10.0".into()),
        ..Default::default()
    };
    assert!(fits(&e, &want_10), "oracle fmax 150 >= 100 MHz must widen");
    let want_5 = Constraints {
        requested_period: Some("5.0".into()),
        ..Default::default()
    };
    assert!(!fits(&e, &want_5), "oracle fmax 150 < 200 MHz must not fit");
    // an oracle-verified impl with NO recorded fmax (cpu-blocked class) never widens
    let mut blocked = rec("b", None, Some("20.0"), true, 10);
    blocked.oracle_fmax_mhz = None;
    assert!(!fits(&blocked, &want_10));
    // exact match still fits regardless of oracle state
    let exact = Constraints {
        requested_period: Some("20.0".into()),
        ..Default::default()
    };
    assert!(fits(&e, &exact));
}

#[test]
fn hil_passed_ranks_above_oracle_verified_and_fail_does_not() {
    use serde_json::json;
    // silicon-proven beats analysis-proven beats estimate-only — even when older.
    let mut hil = rec("hil", None, None, false, 10);
    hil.hil_passed = true;
    let oracle = rec("orc", None, None, true, 100);
    let fresh = rec("est", None, None, false, 1000);
    let v = vec![fresh.clone(), oracle.clone(), hil.clone()];
    assert_eq!(select(&v, &Constraints::default()).unwrap().impl_id, "hil");
    let rep = select_report(&v, &Constraints::default());
    assert!(rep.reason.contains("hil-passed"), "{}", rep.reason);
    // without the hil record, oracle-verified wins
    let v2 = vec![fresh, oracle];
    assert_eq!(select(&v2, &Constraints::default()).unwrap().impl_id, "orc");
    // a FAIL-only sidecar is recorded provenance, NOT a rank promotion
    let parsed = ImplRecord::from_json(&json!({
        "impl_id": "f", "timestamp": 5,
        "hil_sidecar": [{"verdict": "FAIL", "board": "basys3"}],
    }))
    .unwrap();
    assert!(!parsed.hil_passed);
    // and a PASS parses to the top class
    let parsed = ImplRecord::from_json(&json!({
        "impl_id": "p", "timestamp": 5,
        "hil_sidecar": [{"verdict": "FAIL"}, {"verdict": "PASS"}],
    }))
    .unwrap();
    assert!(parsed.hil_passed);
}

#[test]
fn sidecar_parses_to_verified_rank_and_fmax() {
    use serde_json::json;
    // a citable record verifies + supplies the max fmax; cpu-blocked/failed do not.
    let v = json!({
        "impl_id": "i", "timestamp": 5, "oracle_fmax": null,
        "oracle_sidecar": [
            {"fidelity_class": "cpu-blocked",
             "clocks": [{"fmax_mhz": null}]},
            {"fidelity_class": "otter-sound",
             "clocks": [{"fmax_mhz": 88.5}, {"fmax_mhz": 120.0}]},
            {"fidelity_class": "lut-faithful",
             "clocks": [{"fmax_mhz": 101.25}]},
        ],
    });
    let e = ImplRecord::from_json(&v).unwrap();
    assert!(e.oracle_verified);
    assert_eq!(e.oracle_fmax_mhz, Some(120.0), "max across citable records");
    // only non-citable records → NOT verified, no widening input
    let v2 = json!({
        "impl_id": "i", "timestamp": 5,
        "oracle_sidecar": [{"fidelity_class": "cpu-blocked", "clocks": []}],
    });
    let e2 = ImplRecord::from_json(&v2).unwrap();
    assert!(!e2.oracle_verified);
    assert_eq!(e2.oracle_fmax_mhz, None);
    // no sidecar at all → estimate-only
    let e3 = ImplRecord::from_json(&json!({"impl_id": "i", "timestamp": 5})).unwrap();
    assert!(!e3.oracle_verified);
}

#[test]
fn merged_seed_list_fits_any_of_its_seeds() {
    // one artifact produced under no-seed AND seed 7 (byte-identical outputs merged):
    // it must satisfy an unconstrained caller and a seed-7 caller, but not seed 9.
    let mut e = rec("a", None, None, false, 10);
    e.seeds = vec![None, Some("7".into())];
    assert!(fits(&e, &Constraints::default()));
    let c7 = Constraints {
        seed: Some("7".into()),
        ..Default::default()
    };
    assert!(fits(&e, &c7));
    let c9 = Constraints {
        seed: Some("9".into()),
        ..Default::default()
    };
    assert!(!fits(&e, &c9));
}

#[test]
fn wrapper_top_mismatch_is_unfit() {
    let mut e = rec("a", None, None, false, 10);
    e.wrapper_top = Some("core0_wrapper".into());
    let c = Constraints {
        wrapper_top: Some("core1_wrapper".into()),
        ..Default::default()
    };
    assert!(
        !fits(&e, &c),
        "class: wrong wrapper must be unfit, not a crash"
    );
    let c2 = Constraints {
        wrapper_top: Some("core0_wrapper".into()),
        ..Default::default()
    };
    assert!(fits(&e, &c2));
}

#[test]
fn route_confine_margin_mismatch_is_unfit() {
    let mut e = rec("a", None, None, false, 10);
    let default = default_route_confine_margin();
    let c = Constraints {
        route_confine_margin: Some(default.clone()),
        ..Default::default()
    };
    assert!(fits(&e, &c), "absent margin means the contract default");
    e.route_confine_margin = Some(format!("{default}9"));
    assert!(
        !fits(&e, &c),
        "an impl routed at another margin must not serve"
    );
}

#[test]
fn synth_flags_mismatch_is_unfit() {
    let mut e = rec("a", None, None, false, 10);
    let none = Constraints {
        synth_flags: Some(String::new()),
        ..Default::default()
    };
    assert!(fits(&e, &none), "absent flags means none");
    e.synth_flags = Some("-nodsp".into());
    assert!(!fits(&e, &none));
    let nodsp = Constraints {
        synth_flags: Some("-nodsp".into()),
        ..Default::default()
    };
    assert!(fits(&e, &nodsp));
}
