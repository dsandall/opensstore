//! Unit tests for `tools.rs`.

use super::*;

/// Every composer pinned to its EXACT strings (key material). The spec composers are
/// pinned in spec_tests' spec_composition_strings_verbatim.
#[test]
fn gen_composition_strings_are_the_make_recipe_verbatim() {
    assert_eq!(
        gen_synth_script(
            "",
            "genA_wrapper",
            "build/opensstore-genA",
            "build/module_gen_frontend.impl.genA.json"
        ),
        "yosys -l build/opensstore-genA/yosys.log -p \"read_json build/module_gen_frontend.impl.genA.json; read_slang build/opensstore-genA/genA_wrapper.v --top genA_wrapper --timescale 1ns/1ns --relax-enum-conversions; synth_xilinx -flatten -family xc7  -top genA_wrapper; write_json build/opensstore-genA/genA_wrapper.json\""
    );
    let (args, env) = npnr_gen_composition(&NpnrGenInputs {
        seed: Some("7"),
        chipdb: "/r/chipdb/xc7a50tcpg236.bin".into(),
        abs_bd: "/ex/build/opensstore-genA",
        bd: "build/opensstore-genA",
        wt: "genA_wrapper",
        split_rel: "../../toolchains/opensstore/split_flow",
        reserve_corridor: false,
        floorplan: "/ex/floorplan.json",
        plan_path: "split_flow.json",
    });
    assert_eq!(args[..2], ["--seed".to_string(), "7".into()]);
    assert_eq!(
        args[2..4],
        ["--chipdb".to_string(), "/r/chipdb/xc7a50tcpg236.bin".into()]
    );
    assert!(args.contains(&"--no-sa-refine".to_string()));
    assert!(args.contains(&"--timing-allow-fail".to_string()));
    let i = args.iter().position(|a| a == "--pre-place").unwrap();
    assert_eq!(
        args[i + 1],
        "../../toolchains/opensstore/split_flow/gen/pre_place_gen.py"
    );
    assert_eq!(
        env,
        vec![
            ("SPLIT_GEN_ROUTE_CONFINE".to_string(), "0".to_string()),
            ("SPLIT_GEN_HEAP_BETA".to_string(), "0.4".to_string()),
            ("SPLIT_GEN_FF_SPREAD".to_string(), "0".to_string()),
            (
                "SPLIT_FLOORPLAN_JSON".to_string(),
                "/ex/floorplan.json".to_string()
            ),
            ("FRONTEND_PLAN_JSON".into(), "split_flow.json".into()),
            (
                "BOUNDARY_GEN_BUILD_DIR".into(),
                "build/opensstore-genA".into()
            ),
            (
                "SPLIT_DUMP_OUT".into(),
                "build/opensstore-genA/gen_state.json".into()
            ),
        ],
        "hook env paths RELATIVE (the make-recipe forms)"
    );
}

#[test]
fn corridor_knob_swaps_both_hook_slots() {
    let (pre, post) = hook_pair("../../toolchains/opensstore/split_flow", false);
    assert!(pre.ends_with("gen/emit_gen_manifest.py"));
    assert!(
        post.ends_with("bind/dump_routing.py"),
        "dump_routing lives in bind/"
    );
    let (pre, post) = hook_pair("../../toolchains/opensstore/split_flow", true);
    assert!(pre.ends_with("gen/reserve_corridor.py"));
    assert!(post.ends_with("gen/reserve_cleanup.py"));
}

#[test]
fn frontend_composition_strings_verbatim() {
    assert_eq!(
        frontend_elab_script(
            "a.v b.v",
            "top",
            "build/module_gen_frontend.yosys.json",
            "/usr/local/share/yosys/xilinx/cells_sim.v"
        ),
        "yosys -l build/module_gen_frontend.slang.log -p \"read_verilog /usr/local/share/yosys/xilinx/cells_sim.v; blackbox *; read_slang a.v b.v --top top --keep-hierarchy --timescale 1ns/1ns --relax-enum-conversions; write_json build/module_gen_frontend.yosys.json\""
    );
}

// ── bind composition pins ───────────────────────────────────────────────────────────────────
// The bind plan is composed HERE, so these pin its argv/env/scripts per SPLIT_BIND_* knob
// without a frontend/docker prerequisite.

fn bind_knobs() -> Knobs {
    Knobs {
        reuse_routing: true,
        faithful_reuse: false,
        const_freeze: true,
        fuzzy_hops: None,
        freq: None,
        dump_state: None,
        confine_rest: None,
        no_glue_cache: false,
        replay_conflict: "sever-all".into(),
    }
}

const GBD: &str = "build/opensstore-{partition_id}";

#[test]
fn bind_freeze_argv_per_mode_verbatim() {
    // default (routing-reuse): reuse + const flags, exact strings, exact order
    assert_eq!(
        freeze_gen_argv(
            "/sf/bind",
            "split_flow.n2.json",
            GBD,
            "core0",
            "core0_wrapper",
            &bind_knobs()
        ),
        [
            "/sf/bind/freeze_gen.py",
            "--routed",
            "build/opensstore-core0/core0.obit/core0_wrapper_routed.json",
            "--plan",
            "split_flow.n2.json",
            "--partition",
            "core0",
            "--out",
            "build/opensstore-bind/frozen_core0.json",
            "--gen-state",
            "build/opensstore-core0/core0.obit/gen_state.json",
            "--reuse-routing",
            "--const-freeze",
        ]
    );
    // placement-only (REUSE_ROUTING=0): frozen placement, routing from scratch — no
    // reuse/faithful/const flags at all
    let mut k = bind_knobs();
    k.reuse_routing = false;
    k.const_freeze = false;
    let argv = freeze_gen_argv("/sf/bind", "p.json", GBD, "core0", "core0_wrapper", &k);
    for flag in ["--reuse-routing", "--faithful-reuse", "--const-freeze"] {
        assert!(
            !argv.contains(&flag.to_string()),
            "{flag} must be absent: {argv:?}"
        );
    }
    // faithful reuse REPLACES the reuse flag; const-freeze still rides default reuse
    let mut k = bind_knobs();
    k.faithful_reuse = true;
    let argv = freeze_gen_argv("/sf/bind", "p.json", GBD, "core0", "core0_wrapper", &k);
    assert!(argv.contains(&"--faithful-reuse".to_string()));
    assert!(!argv.contains(&"--reuse-routing".to_string()));
    assert!(argv.contains(&"--const-freeze".to_string()));
    // fuzzy hops ride the freeze argv as a value flag
    let mut k = bind_knobs();
    k.fuzzy_hops = Some("2".into());
    let argv = freeze_gen_argv("/sf/bind", "p.json", GBD, "core0", "core0_wrapper", &k);
    let i = argv.iter().position(|a| a == "--fuzzy-hops").unwrap();
    assert_eq!(argv[i + 1], "2");
}

fn npnr_inputs<'a>(knobs: &'a Knobs, frozen: &'a [(String, String, String)]) -> NpnrBindInputs<'a> {
    NpnrBindInputs {
        chipdb: "/db/chipdb/xc7a50tcpg236.bin",
        xdc: "basys3.xdc",
        combined_in: "build/opensstore-bind/glue_mapped.json",
        here: "/sf/bind",
        part: "xc7a50tcpg236-1",
        cwd_bind: "/ex/aes_farm/build/opensstore-bind".into(),
        knobs,
        frozen_imports: frozen,
    }
}

fn two_gens() -> Vec<(String, String, String)> {
    vec![
        (
            "core0_wrapper".into(),
            "cores[0].u_core".into(),
            "core0".into(),
        ),
        (
            "core1_wrapper".into(),
            "cores[1].u_core".into(),
            "core1".into(),
        ),
    ]
}

#[test]
fn npnr_bind_default_composition_verbatim() {
    let k = bind_knobs();
    let gens = two_gens();
    let (cmd, env) = npnr_bind_composition(&npnr_inputs(&k, &gens));
    assert_eq!(
        cmd,
        [
            "--chipdb",
            "/db/chipdb/xc7a50tcpg236.bin",
            "--xdc",
            "basys3.xdc",
            "--json",
            "build/opensstore-bind/glue_mapped.json",
            "--fasm",
            "build/opensstore-bind/bind.fasm",
            "--log",
            "build/opensstore-bind/bind_nextpnr.log",
            "--write",
            "build/opensstore-bind/bind_routed.json",
            "--no-sa-refine",
            "--import-frozen",
            "core0_wrapper:cores[0].u_core:build/opensstore-bind/frozen_core0.json",
            "--import-frozen",
            "core1_wrapper:cores[1].u_core:build/opensstore-bind/frozen_core1.json",
            "--pre-place",
            "/sf/bind/confine_frozen.py",
            "--ignore-loops",
            "--timing-allow-fail",
        ]
    );
    assert_eq!(
        env,
        [
            ("SPLIT_BIND_PART".to_string(), "xc7a50tcpg236-1".to_string()),
            (
                "SPLIT_BIND_CONFINE_CACHE".to_string(),
                "/ex/aes_farm/build/opensstore-bind".to_string()
            ),
            (
                "SPLIT_BIND_REPLAY_CONFLICT".to_string(),
                "sever-all".to_string()
            ),
        ],
        "the name-match lock plumbing (SPLIT_BIND_CONFIG/FIDELITY_OUT/FF_ONLY) died with \
         lock_bind.py and must never reappear"
    );
}

#[test]
fn npnr_bind_knob_wiring_hooks_env_and_freq_order() {
    let gens = two_gens();
    // dump_state: post-route hook + SPLIT_DUMP_OUT
    let mut k = bind_knobs();
    k.dump_state = Some("/tmp/super.json".into());
    let (cmd, env) = npnr_bind_composition(&npnr_inputs(&k, &gens));
    let i = cmd.iter().position(|a| a == "--post-route").unwrap();
    assert_eq!(cmd[i + 1], "/sf/bind/dump_routing.py");
    assert!(env.contains(&("SPLIT_DUMP_OUT".into(), "/tmp/super.json".into())));
    // fuzzy: pre-route hook + SPLIT_BIND_FUZZY_OUT
    let mut k = bind_knobs();
    k.fuzzy_hops = Some("2".into());
    let (cmd, env) = npnr_bind_composition(&npnr_inputs(&k, &gens));
    let i = cmd.iter().position(|a| a == "--pre-route").unwrap();
    assert_eq!(cmd[i + 1], "/sf/bind/fuzzy_rebind.py");
    assert!(env.contains(&(
        "SPLIT_BIND_FUZZY_OUT".into(),
        "build/opensstore-bind/fuzzy_rebind.json".into()
    )));
    // freq appends AFTER --timing-allow-fail (key-relevant argv order)
    let mut k = bind_knobs();
    k.freq = Some("48".into());
    k.confine_rest = Some(opensstore_contract::RestConfinement::Interspersed);
    let (cmd, env) = npnr_bind_composition(&npnr_inputs(&k, &gens));
    let f = cmd.iter().position(|a| a == "--freq").unwrap();
    assert_eq!(cmd[f + 1], "48");
    assert!(cmd.iter().position(|a| a == "--timing-allow-fail").unwrap() < f);
    assert!(env.contains(&("SPLIT_BIND_CONFINE_REST".into(), "interspersed".into())));
    // default composition carries none of the optional hooks
    let k = bind_knobs();
    let (cmd, _) = npnr_bind_composition(&npnr_inputs(&k, &gens));
    for absent in ["--pre-route", "--post-route", "--freq"] {
        assert!(
            !cmd.contains(&absent.to_string()),
            "{absent} must be absent by default"
        );
    }
}

#[test]
fn bind_step_strings_verbatim() {
    // glue synthesis — KEY MATERIAL (glue-synth action key)
    assert_eq!(
        glue_synth_src(&[]),
        "build/opensstore-bind/glue_source.json"
    );
    assert_eq!(
        glue_synth_cmd("aes_farm_top", "build/opensstore-bind/glue_source.json"),
        "yosys -q -p 'read_json build/opensstore-bind/glue_source.json; \
         synth_xilinx -flatten -family xc7 -top aes_farm_top; \
         write_json build/opensstore-bind/glue_mapped.json'"
    );
}

/// bitgen consults the runtime config (per-tool backends), so pin it against a
/// container-backend fixture.
#[test]
fn bitgen_script_verbatim_under_container_backends() {
    let d = std::env::temp_dir().join(format!("sstore-tools-rt-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("runtime.toml");
    std::fs::write(
        &p,
        "[execution]\nworkspace = \"/repo\"\n\
         [tools.yosys]\nbackend = \"container\"\nimage = \"opensstore:debian-trixie\"\n\
         [tools.fasm2frames]\nbackend = \"container\"\n\
         [tools.xc7frames2bit]\nbackend = \"container\"\n\
         [tools.nextpnr]\nbackend = \"native\"\nbinary = \"/opt/bin/nextpnr-xilinx\"\n\
         [data]\nchipdb = \"/db/chipdb\"\nprjxray_db = \"/db/prjxray\"\n",
    )
    .unwrap();
    // the global runtime is a OnceLock; first initializer wins, a second init is fine
    let _ = crate::exec::runtime::init(&p);
    assert_eq!(
        bitgen_script("xc7a50tcpg236-1").unwrap(),
        "fasm2frames --part xc7a50tcpg236-1 --db-root /prjxray-db/artix7 \
         build/opensstore-bind/bind.fasm > build/opensstore-bind/bind.frames && \
         xc7frames2bit --part-file /prjxray-db/artix7/xc7a50tcpg236-1/part.yaml \
         --part-name xc7a50tcpg236-1 --frm-file build/opensstore-bind/bind.frames \
         --output-file build/opensstore-bind/bind.bit"
    );
    // another family's part reads its own prjxray-db directory
    assert!(bitgen_script("xc7k70tfbg676-1")
        .unwrap()
        .contains("--db-root /prjxray-db/kintex7 "));
    assert!(bitgen_script("xcvu9p-flga2104-2").is_err());
}

/// The deprecated knobs stay ACCEPTED no-ops (collector/script compat): the
/// contract table is what from_env warns from, and Knobs carries no field for them, so
/// they are structurally composition-neutral.
#[test]
fn deprecated_bind_envs_stay_listed_as_accepted_noops() {
    let listed: Vec<&str> = opensstore_contract::DEPRECATED_ENVS
        .iter()
        .map(|(e, _)| *e)
        .collect();
    for env in [
        "SPLIT_BIND_FROZEN_IMPORT",
        "SPLIT_BIND_FF_ONLY",
        "SPLIT_BIND_NATIVE_SPLICE",
    ] {
        assert!(listed.contains(&env), "{env} must stay an accepted no-op");
    }
}

// ── module_gen.mk structural pins ───────────────────────────────────────────────────────────

fn module_gen_mk() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../module_gen.mk")).unwrap()
}

/// EXTRA_DEPS-before-frontend ordering: every entry target that can trigger
/// the frontend lists $(EXTRA_DEPS) as a prerequisite, so firmware/gen_farm regeneration
/// completes before the frontend hashes the source closure.
#[test]
fn extra_deps_precede_every_frontend_entry_target() {
    let text = module_gen_mk();
    for target in ["frontend-plan:", "opensstore-%:", "opensstore-bind:"] {
        let line = text
            .lines()
            .find(|l| l.starts_with(target))
            .unwrap_or_else(|| panic!("{target} rule not found in module_gen.mk"));
        assert!(
            line.contains("$(EXTRA_DEPS)"),
            "{target} must list $(EXTRA_DEPS): {line:?}"
        );
    }
    let line = text
        .lines()
        .find(|l| l.starts_with("opensstore-gens") && l.contains("opensstore-obits"))
        .expect("opensstore-gens/-obits shared rule not found");
    assert!(line.contains("$(EXTRA_DEPS)"));
}

/// HIL recipe pins: recording is fail-open (never changes the test's exit
/// code), the verdict is derived from the test's rc BEFORE `hil record`, and the remote
/// branch records where the board physically was.
#[test]
fn hil_recording_recipe_is_fail_open_and_verdict_first() {
    let text = module_gen_mk();
    let start = text
        .find("test-opensstore-bind:")
        .expect("test-opensstore-bind rule not found");
    let recipe = &text[start
        ..text[start..]
            .find("# ── Frontend")
            .map(|i| start + i)
            .unwrap_or(text.len())];
    assert!(recipe.contains("hil record"));
    assert!(recipe.contains("--verdict $$V"));
    assert!(
        recipe.contains("fail-open"),
        "fail-open must stay documented + implemented"
    );
    assert!(recipe.contains("|| echo \"[module_gen.mk] hil verdict NOT recorded"));
    assert!(
        recipe.contains("exit $$RC"),
        "the test's own exit code must survive recording"
    );
    assert!(
        recipe.contains("--board-host $(SHORTSHIFT_BOARD_HOST)"),
        "the remote branch must record where the board physically was"
    );
    assert!(recipe.find("V=PASS").unwrap() < recipe.find("hil record --verdict").unwrap());
}

// ── himbaechel engine ──────────────────────────────────────────

#[test]
fn engine_comes_from_the_binary_name_then_the_image_env() {
    assert_eq!(
        Engine::of(Some("/usr/bin/nextpnr-xilinx"), None),
        Engine::Legacy
    );
    assert_eq!(
        Engine::of(Some("/usr/local/bin/nextpnr-himbaechel"), None),
        Engine::Himbaechel
    );
    // a named legacy binary wins over the image's env
    assert_eq!(
        Engine::of(Some("/host/nextpnr-xilinx"), Some("himbaechel")),
        Engine::Legacy
    );
    assert_eq!(Engine::of(None, Some("himbaechel")), Engine::Himbaechel);
    assert_eq!(Engine::of(None, None), Engine::Legacy);
    assert_eq!(
        Engine::Himbaechel.chipdb_name("xc7a35tcpg236-1"),
        "xc7a50t.bin"
    );
    assert_eq!(
        Engine::Legacy.chipdb_name("xc7a35tcpg236-1"),
        "xc7a35tcpg236.bin"
    );
}

#[test]
fn himbaechel_refuses_the_legacy_only_bind_knobs() {
    let mut k = bind_knobs();
    assert!(Engine::Himbaechel.check_bind_knobs(&k).is_ok());
    k.fuzzy_hops = Some("2".into());
    assert!(Engine::Himbaechel.check_bind_knobs(&k).is_err());
    assert!(Engine::Legacy.check_bind_knobs(&k).is_ok());
    let mut k = bind_knobs();
    k.confine_rest = Some(opensstore_contract::RestConfinement::Heatmap);
    assert!(Engine::Himbaechel.check_bind_knobs(&k).is_err());
}

#[test]
fn npnr_bind_himbaechel_composition_verbatim() {
    let mut knobs = bind_knobs();
    knobs.confine_rest = Some(opensstore_contract::RestConfinement::Outside);
    let frozen = two_gens();
    let mut i = npnr_inputs(&knobs, &frozen);
    i.chipdb = "/db/chipdb/xc7a50t.bin";
    i.combined_in = HB_BIND_IN;
    let (cmd, env) = npnr_bind_composition_hb(&i);
    assert_eq!(
        cmd.join(" "),
        "--device xc7a50tcpg236-1 --chipdb /db/chipdb/xc7a50t.bin -o xdc=basys3.xdc \
         --json build/opensstore-bind/bind_in.json -o fasm=build/opensstore-bind/bind.fasm \
         --log build/opensstore-bind/bind_nextpnr.log --write build/opensstore-bind/bind_routed.json \
         --no-sa-refine -o preplaced=build/opensstore-bind/preplaced.tsv \
         -o preplaced-why=build/opensstore-bind/preplaced_why.tsv -o preplaced-drop-illegal=1 \
         -o prerouted=build/opensstore-bind/prerouted.tsv -o prerouted-strength=strong --pre-place /sf/bind/confine_frozen.py \
         --ignore-loops --timing-allow-fail"
    );
    assert!(env.contains(&("SPLIT_BIND_CONFINE_REST".into(), "outside".into())));
    // placement-only: no prerouted file
    knobs.reuse_routing = false;
    let i = npnr_inputs(&knobs, &frozen);
    let (cmd, _) = npnr_bind_composition_hb(&i);
    assert!(!cmd.iter().any(|a| a.starts_with("prerouted=")));
    assert!(!cmd.iter().any(|a| a == "--import-frozen"));
}

#[test]
fn splice_and_replay_argvs_name_every_gen_in_plan_order() {
    let gens = vec![
        (
            "gen".to_string(),
            "axi_stream_gen_wrapper".to_string(),
            "gen".to_string(),
        ),
        ("g2".to_string(), "w2".to_string(), "u.g2".to_string()),
    ];
    assert_eq!(
        splice_gen_argv("/sf/bind", "split_flow.json", "top", GBD, &gens).join(" "),
        "/sf/bind/splice_gen.py --glue build/opensstore-bind/glue_mapped.json --plan split_flow.json \
         --top top --out build/opensstore-bind/bind_in.json \
         --gen gen:gen:axi_stream_gen_wrapper:build/opensstore-gen/gen.obit/axi_stream_gen_wrapper.json \
         --gen g2:u.g2:w2:build/opensstore-g2/g2.obit/w2.json"
    );
    let knobs = bind_knobs();
    assert_eq!(
        replay_gen_argv("/sf/bind", GBD, &gens, &knobs).join(" "),
        "/sf/bind/replay_gen.py --preplaced build/opensstore-bind/preplaced.tsv \
         --prerouted build/opensstore-bind/prerouted.tsv \
         --gen gen:build/opensstore-gen/gen.obit/axi_stream_gen_wrapper_routed.json:build/opensstore-gen/gen.obit/axi_stream_gen_wrapper.json \
         --gen u.g2:build/opensstore-g2/g2.obit/w2_routed.json:build/opensstore-g2/g2.obit/w2.json"
    );
}

#[test]
fn npnr_gen_himbaechel_options_replace_the_fork_env() {
    let i = NpnrGenInputs {
        seed: None,
        chipdb: "/r/chipdb/xc7a50t.bin".into(),
        abs_bd: "/ex/build/opensstore-genA",
        bd: "build/opensstore-genA",
        wt: "genA_wrapper",
        split_rel: "../../sf",
        reserve_corridor: false,
        floorplan: "fp.json",
        plan_path: "split_flow.json",
    };
    let w = crate::floorplan::Rect {
        x0: 10,
        x1: 24,
        y0: 143,
        y1: 155,
    };
    let (args, env) = npnr_gen_composition_hb(&i, "xc7a50tcpg236-1", Some(w));
    let s = args.join(" ");
    assert!(s.starts_with("--device xc7a50tcpg236-1 --chipdb /r/chipdb/xc7a50t.bin -o xdc=/ex/build/opensstore-genA/genA_wrapper.xdc"));
    assert!(s.contains("--placer-heap-beta 0.4"));
    assert!(s.contains("-o pr-window=10,143,24,155 -o pr-cells=*"));
    assert!(s.contains("--pre-place ../../sf/gen/pre_place_gen.py --pre-route ../../sf/gen/emit_gen_manifest.py --post-route ../../sf/bind/dump_routing.py"));
    assert!(!env
        .iter()
        .any(|(k, _)| k == "SPLIT_GEN_ROUTE_CONFINE" || k == "SPLIT_GEN_HEAP_BETA"));
}
