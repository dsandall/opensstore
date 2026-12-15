//! Unit tests for `parse.rs`.

use super::*;

#[test]
fn route_fmax_parses_last_match() {
    let log = "Info: Max frequency for clock 'clk': 100.5 MHz (PASS)\n\
               Info: Max frequency for clock 'clk': 250.88 MHz (PASS)\n";
    assert_eq!(route_log_fmax(log), json!(250.88));
    assert_eq!(route_log_fmax("no timing here"), Value::Null);
}

#[test]
fn nextpnr_token_keeps_the_literal_string() {
    let log = "Info: Max frequency for clock 'clk': 297.35 MHz (PASS at 100.00 MHz)\n\
               Info: Max frequency for clock 'clk': 301.10 MHz (PASS at 100.00 MHz)\n";
    // the literal token, not a re-formatted float — provenance stays byte-stable
    assert_eq!(nextpnr_log_fmax_token(log), json!("301.10"));
    assert_eq!(nextpnr_log_fmax_token(""), Value::Null);
}

#[test]
fn routing_replay_parses_both_machine_summary_lines() {
    let log = "Info: [routing-replay] load requested_nets=4 requested_wires=100 bound_nets=3 bound_wires=92 severed_wires=8 root_dropped_nets=1\n\
               Info: [routing-replay] route replay_nets=3 replay_arcs=20 seeded_arcs=18 kept_arcs=15 rerouted_arcs=3 yielded_nets=1 iterations=4 unbound_arcs=0 router1_tail=0\n";
    let got = routing_replay(log, true, "complete");
    assert_eq!(got["load"]["severed_wires"], json!(8));
    assert_eq!(got["route"]["kept_arcs"], json!(15));
    assert_eq!(got["route"]["router1_tail"], json!(0));
    assert_eq!(got["load"]["status"], json!("complete"));
    assert_eq!(got["route"]["status"], json!("complete"));
}

#[test]
fn routing_replay_distinguishes_zero_na_and_not_reached() {
    let na = routing_replay("", false, "complete");
    assert_eq!(na["applicable"], json!(false));
    assert_eq!(na["load"]["status"], json!("not_applicable"));
    assert!(na["load"]["requested_wires"].is_null());

    let absent = routing_replay("ordinary log", true, "failed");
    assert_eq!(absent["load"]["status"], json!("not_reached"));
    assert_eq!(absent["route"]["status"], json!("not_reached"));
    assert!(absent["route"]["iterations"].is_null());

    let partial = routing_replay(
        "Info: [routing-replay] load requested_wires=0 severed_wires=0\n\
         Info: [routing-replay] progress status=running iterations=20 seeded_arcs=7 kept_arcs=3\n",
        true,
        "aborted",
    );
    assert_eq!(partial["load"]["requested_wires"], json!(0));
    assert_eq!(partial["route"]["status"], json!("aborted"));
    assert_eq!(partial["route"]["iterations"], json!(20));
    assert!(partial["route"]["router1_tail"].is_null());
}

#[test]
fn nextpnr_failures_have_stable_specific_kinds() {
    assert_eq!(
        nextpnr_failure("ERROR: Net 'x' is multiply driven by cell ports", 1)["kind"],
        json!("multiple_driver")
    );
    assert_eq!(
        nextpnr_failure(
            "ERROR: [d1] SPLIT_ROUTER_ITER_LIMIT=60 reached with overused=1",
            1
        )["kind"],
        json!("overuse_plateau")
    );
    assert_eq!(
        nextpnr_failure("ERROR: [import-frozen] no instance 'u'", 1)["stage"],
        json!("native_import")
    );
}

#[test]
fn xdc_period_parses_gen_port_clock_only() {
    let td = std::env::temp_dir().join(format!("sstore-parse-xdc-{}", std::process::id()));
    std::fs::create_dir_all(&td).unwrap();
    let p = td.join("a.xdc");
    std::fs::write(
        &p,
        "set_property PACKAGE_PIN W5 [get_ports {clk}]\n\
         create_clock -period 10.0 [get_ports {clk}]\n",
    )
    .unwrap();
    assert_eq!(
        xdc_requested_period(&p, GEN_XDC_PORTS).as_deref(),
        Some("10.0")
    );
    // a clock on a non-gen port does not survive into the gen XDC → not a constraint
    std::fs::write(&p, "create_clock -period 7.5 [get_ports {vga_clk}]\n").unwrap();
    assert_eq!(xdc_requested_period(&p, GEN_XDC_PORTS), None);
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn find_idcode_locates_the_word_after_the_type1_write() {
    let mut bits = b"head".to_vec();
    bits.extend_from_slice(&IDCODE_CMD);
    bits.extend_from_slice(&[0x03, 0x62, 0xc0, 0x93]);
    let (off, hex) = find_idcode(&bits).unwrap();
    assert_eq!(off, 8);
    assert_eq!(hex, "0362c093");
    assert!(find_idcode(b"no command").is_none());
    // a truncated stream (command with no word after it) is not an IDCODE
    assert!(find_idcode(&bits[..bits.len() - 2]).is_none());
}

/// generate_gen_xdc port fidelity: same survivors, BYTE-IDENTICAL output (header line
/// included — the gen XDC lands in the obit package, so bytes are impl_id material),
/// write-if-changed, and the required-property refusal.
#[test]
fn generate_gen_xdc_filters_validates_and_pins_bytes() {
    let td = std::env::temp_dir().join(format!("sstore-genxdc-{}", std::process::id()));
    std::fs::create_dir_all(&td).unwrap();
    let src = td.join("top.xdc");
    let xdc = "\
# project constraints
set_property PACKAGE_PIN W5 [get_ports {clk}]
set_property IOSTANDARD LVCMOS33 [get_ports {clk}]
create_clock -add -name sys_clk -period 10.0 -waveform {0 5} [get_ports {clk}]
set_property PACKAGE_PIN U18 [get_ports {rst}]
set_property IOSTANDARD LVCMOS33 [get_ports {rst}]
set_property PACKAGE_PIN A14 [get_ports {led[0]}]
set_property IOSTANDARD LVCMOS33 [get_ports {led[0]}]
create_clock -period 7.5 [get_ports {vga_clk}]
set_property CONFIG_VOLTAGE 3.3 [current_design]
";
    std::fs::write(&src, xdc).unwrap();
    let out = td.join("gen").join("genA_wrapper.xdc");
    let src_s = src.to_str().unwrap();
    let report = generate_gen_xdc(src_s, &out, GEN_XDC_PORTS).unwrap();
    assert!(report.contains("(5 lines, updated)"), "{report}");
    let got = std::fs::read_to_string(&out).unwrap();
    // exact bytes: 2-line header + wrapper-port lines in source order
    assert_eq!(
        got,
        format!(
            "# Auto-generated by split_flow/generate_split_xdcs.py\n# Source: {src_s}\n\
set_property PACKAGE_PIN W5 [get_ports {{clk}}]\n\
set_property IOSTANDARD LVCMOS33 [get_ports {{clk}}]\n\
create_clock -add -name sys_clk -period 10.0 -waveform {{0 5}} [get_ports {{clk}}]\n\
set_property PACKAGE_PIN U18 [get_ports {{rst}}]\n\
set_property IOSTANDARD LVCMOS33 [get_ports {{rst}}]\n"
        )
    );
    // second run: bytes unchanged -> no rewrite
    let report = generate_gen_xdc(src_s, &out, GEN_XDC_PORTS).unwrap();
    assert!(report.contains("(5 lines, unchanged)"), "{report}");
    // a wrapper port missing IOSTANDARD refuses loudly, naming port + property
    std::fs::write(&src, "set_property PACKAGE_PIN W5 [get_ports {clk}]\n").unwrap();
    let err = generate_gen_xdc(src_s, &out, GEN_XDC_PORTS).unwrap_err();
    assert!(err.contains("'clk'") && err.contains("IOSTANDARD"), "{err}");
    let _ = std::fs::remove_dir_all(&td);
}

/// Anchoring semantics: trailing junk after
/// `[get_ports {..}]` kills the match, `create_clock` needs a word boundary, and a
/// mid-line `[get_ports]` group only counts for create_clock (greedy last match).
#[test]
fn generate_gen_xdc_anchoring_matches_the_retired_regexes() {
    let td = std::env::temp_dir().join(format!("sstore-genxdc-anchor-{}", std::process::id()));
    std::fs::create_dir_all(&td).unwrap();
    let src = td.join("top.xdc");
    let xdc = "\
set_property PACKAGE_PIN W5 [get_ports {clk}]
set_property IOSTANDARD LVCMOS33 [get_ports {clk}]
set_property PACKAGE_PIN U18 [get_ports {rst}]
set_property IOSTANDARD LVCMOS33 [get_ports {rst}]
set_property SLEW FAST [get_ports {clk}] ; # trailing comment breaks the anchor
create_clocks -period 9 [get_ports {clk}]
create_clock -period 10.0 [get_ports {clk}]
";
    std::fs::write(&src, xdc).unwrap();
    let out = td.join("genA_wrapper.xdc");
    let report = generate_gen_xdc(src.to_str().unwrap(), &out, GEN_XDC_PORTS).unwrap();
    assert!(report.contains("(5 lines,"), "{report}");
    let got = std::fs::read_to_string(&out).unwrap();
    assert!(
        !got.contains("SLEW"),
        "anchored regex must drop trailing-junk lines"
    );
    assert!(
        !got.contains("create_clocks"),
        "create_clock needs a word boundary"
    );
    assert!(got.contains("create_clock -period 10.0"));
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn hb_replay_reads_the_preplaced_and_prerouted_summaries() {
    let log = "Info: Pre-placed: 36 cell(s) pinned to their reference bel, 1 not in this design, 0 with an unknown bel; 3 tile(s) closed to other cells.\n\
               Info: Pre-routed: 40 net(s) given their reference route (132 dangling wire(s) pruned), 2 not in this design, 0 collided and left to the router.\n\
               Info: Pre-routed: 2 net(s) with a pin on a cell the placer moved left to the router.\n";
    let v = hb_replay(log);
    assert_eq!(v["cells_pinned"], 36);
    assert_eq!(v["cells_missing"], 1);
    assert_eq!(v["tiles_closed"], 3);
    assert_eq!(v["nets_replayed"], 40);
    assert_eq!(v["wires_pruned"], 132);
    assert_eq!(v["nets_collided"], 0);
    assert_eq!(v["nets_on_moved_cells"], 2);
    let placement_only = hb_replay(log.lines().next().unwrap());
    assert!(placement_only["nets_replayed"].is_null());
}
