//! One typed composer per external tool the pipelines drive.
//!
//! Every literal a subprocess sees — argv, env names, shell/yosys script strings — lives
//! here as a pure function of typed inputs; the pipelines keep sequencing + decisions and
//! pass decision DATA (the decoded `Knobs`) in. Nothing here runs anything: execution stays
//! at the call sites (runner.rs / the warm container), and `--print-plan` pins each
//! composition byte-for-byte. Several strings are KEY MATERIAL (the glue-synth cmd/src feed
//! the glue-synth action key): change them only as a deliberate key rotation.

use crate::pipeline::Knobs;
use opensstore_contract::ToolId;

// ── the nextpnr engine: the legacy fork or openXC7/nextpnr himbaechel ─────────────────────

/// Which nextpnr the runtime drives. Legacy: the opensstore fork of nextpnr-xilinx 0.8.2
/// (frozen import, `SPLIT_*` env knobs). Himbaechel: openXC7/nextpnr's xilinx uarch built by
/// Dockerfile.himbaechel (the bind re-packs every gen and pins it with -o preplaced /
/// -o prerouted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Legacy,
    Himbaechel,
}

impl Engine {
    /// From the nextpnr binary's name; OPENSSTORE_ENGINE (the himbaechel image sets it)
    /// decides when the binary is unnamed.
    pub fn of(binary: Option<&str>, env: Option<&str>) -> Engine {
        let named = binary
            .map(|b| b.rsplit('/').next().unwrap_or(b).contains("himbaechel"))
            .unwrap_or(false);
        if named || (binary.is_none() && env == Some("himbaechel")) {
            Engine::Himbaechel
        } else {
            Engine::Legacy
        }
    }

    /// The engine of this process's runtime.
    pub fn current() -> Engine {
        let binary = crate::exec::runtime::try_current().and_then(|rt| rt.nextpnr().binary.clone());
        Engine::of(
            binary.as_deref(),
            std::env::var("OPENSSTORE_ENGINE").ok().as_deref(),
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Legacy => "legacy",
            Engine::Himbaechel => "himbaechel",
        }
    }

    /// The binary name on an image's PATH.
    pub fn image_binary(self) -> &'static str {
        match self {
            Engine::Legacy => "nextpnr-xilinx",
            Engine::Himbaechel => "nextpnr-himbaechel",
        }
    }

    /// The chipdb file for `part`: legacy chipdbs are per device (`xc7a50tcpg236.bin`),
    /// himbaechel's per die (`xc7a50t.bin`).
    pub fn chipdb_name(self, part: &str) -> String {
        match self {
            Engine::Legacy => format!("{}.bin", crate::part::device(part)),
            Engine::Himbaechel => format!("{}.bin", crate::part::die(part)),
        }
    }

    /// The bind knobs this engine cannot honour, refused before anything runs.
    pub fn check_bind_knobs(self, k: &Knobs) -> Result<(), String> {
        if self == Engine::Legacy {
            return Ok(());
        }
        if k.fuzzy_hops.is_some() {
            return Err(
                "fuzzy boundaries (SPLIT_BIND_FUZZY_HOPS) are not ported to himbaechel; \
                 use the legacy engine or placement-only / routing-reuse"
                    .into(),
            );
        }
        if k.faithful_reuse {
            return Err(
                "faithful reuse is a legacy-fork mode; himbaechel's routing reuse \
                        replays each gen's own routes by name"
                    .into(),
            );
        }
        if matches!(
            k.confine_rest,
            Some(opensstore_contract::RestConfinement::Heatmap)
        ) {
            return Err(
                "confine_rest=heatmap reads the legacy fork's ROUTING_LOCS; on \
                        himbaechel use outside or interspersed"
                    .into(),
            );
        }
        Ok(())
    }
}

/// The live bind slot.
pub const BIND: &str = "build/opensstore-bind";

/// The ONE resolver for the gen routing-confinement margin — env name AND default from
/// the contract knob table; shared by the gen P&R env composition and the impl-record
/// export, so the value that ran and the value recorded cannot diverge.
pub fn gen_route_confine_margin() -> String {
    let k = opensstore_contract::knob("route_confine_margin").expect("in table");
    let opensstore_contract::KnobKind::Value {
        default: Some(default),
    } = k.kind
    else {
        panic!("route_confine_margin is not a defaulted value knob")
    };
    std::env::var(k.env).unwrap_or_else(|_| default.into())
}

/// The ONE resolver for the boundary-FF spread flag (contract knob gen_ff_spread) —
/// canonical "0"/"1" spelling shared by env composition, impl record, and the selection
/// constraint.
pub fn gen_ff_spread() -> String {
    let k = opensstore_contract::knob("gen_ff_spread").expect("in table");
    let raw = std::env::var(k.env).unwrap_or_default();
    if raw.is_empty() || raw == "0" {
        "0".into()
    } else {
        "1".into()
    }
}

/// The ONE resolver for the gen placement spread (contract knob gen_heap_beta) — same
/// shape as gen_route_confine_margin, so run / record / resolve cannot diverge.
pub fn gen_heap_beta() -> String {
    let k = opensstore_contract::knob("gen_heap_beta").expect("in table");
    let opensstore_contract::KnobKind::Value {
        default: Some(default),
    } = k.kind
    else {
        panic!("gen_heap_beta is not a defaulted value knob")
    };
    std::env::var(k.env).unwrap_or_else(|_| default.into())
}

/// One gen's obit dir under the plan's build template.
pub fn obit_dir(gbd: &str, pid: &str) -> String {
    format!("{}/{pid}.obit", gbd.replace("{partition_id}", pid))
}

/// …and the gen_state member the freeze/config steps consume.
pub fn gen_state_path(gbd: &str, pid: &str) -> String {
    format!("{}/gen_state.json", obit_dir(gbd, pid))
}

// ── glue design synthesis (yosys, warm container) — KEY MATERIAL ───────────────────────
// Both strings feed the glue-synth action key: any edit here is a DELIBERATE one-time
// glue-design + bind-package key rotation (zero artifact change).

pub fn glue_synth_src(glue_extra: &[String]) -> String {
    // `glue_extra` is retained in the function signature for plan/API stability. User RTL
    // has already been parsed by slang and is wholly represented by this elaborated netlist.
    let _ = glue_extra;
    format!("{BIND}/glue_source.json")
}

pub fn glue_synth_cmd(top: &str, synth_src: &str) -> String {
    format!(
        "yosys -q -p 'read_json {synth_src}; synth_xilinx -flatten -family xc7 -top {top}; write_json {BIND}/glue_mapped.json'"
    )
}

// ── the frozen-import python passes ──────────────────

pub fn freeze_gen_argv(
    here: &str,
    plan_path: &str,
    gbd: &str,
    pid: &str,
    wt: &str,
    knobs: &Knobs,
) -> Vec<String> {
    let ob = obit_dir(gbd, pid);
    let mut argv = vec![
        format!("{here}/freeze_gen.py"),
        "--routed".into(),
        format!("{ob}/{wt}_routed.json"),
        "--plan".into(),
        plan_path.to_string(),
        "--partition".into(),
        pid.into(),
        "--out".into(),
        format!("{BIND}/frozen_{pid}.json"),
        "--gen-state".into(),
        gen_state_path(gbd, pid),
    ];
    if knobs.faithful_reuse {
        argv.push("--faithful-reuse".into());
    } else if knobs.reuse_routing {
        argv.push("--reuse-routing".into());
    }
    if knobs.const_freeze {
        argv.push("--const-freeze".into());
    }
    if let Some(h) = &knobs.fuzzy_hops {
        argv.push("--fuzzy-hops".into());
        argv.push(h.clone());
    }
    argv
}

/// gens = (pid, wrapper_top, instance_path) in PLAN order.
pub fn verify_combined_argv(
    here: &str,
    top: &str,
    gbd: &str,
    gens: &[(String, String, String)],
    design_json: &str,
) -> Vec<String> {
    let mut argv = vec![
        format!("{here}/verify_combined.py"),
        "--combined".into(),
        design_json.to_string(),
        "--top".into(),
        top.to_string(),
    ];
    for (pid, wt, ip) in gens {
        argv.push("--gen-baseline".into());
        argv.push(format!("{ip}.:{}/{wt}_routed.json", obit_dir(gbd, pid)));
    }
    argv
}

// ── the one nextpnr pass ───────────────────────────────────────────────────────────────────

pub struct NpnrBindInputs<'a> {
    pub chipdb: &'a str,
    pub xdc: &'a str,
    pub combined_in: &'a str,
    /// abs path to split_flow/bind (hook scripts)
    pub here: &'a str,
    pub part: &'a str,
    /// `{cwd}/{BIND}` — the confine-cache dir
    pub cwd_bind: String,
    pub knobs: &'a Knobs,
    /// (wrapper_top, instance_path, pid) per gen, plan order — native imports
    pub frozen_imports: &'a [(String, String, String)],
}

pub fn npnr_bind_composition(i: &NpnrBindInputs) -> (Vec<String>, Vec<(String, String)>) {
    let here = i.here;
    let mut cmd: Vec<String> = vec![
        "--chipdb".into(),
        i.chipdb.to_string(),
        "--xdc".into(),
        i.xdc.to_string(),
        "--json".into(),
        i.combined_in.to_string(),
        "--fasm".into(),
        format!("{BIND}/bind.fasm"),
        "--log".into(),
        format!("{BIND}/bind_nextpnr.log"),
        "--write".into(),
        format!("{BIND}/bind_routed.json"),
        "--no-sa-refine".into(),
    ];
    // The confine hooks are unconditional: frozen import always runs.
    let mut env: Vec<(String, String)> = Vec::new();
    for (wt, inst, pid) in i.frozen_imports {
        cmd.push("--import-frozen".into());
        cmd.push(format!("{wt}:{inst}:{BIND}/frozen_{pid}.json"));
    }
    cmd.push("--pre-place".into());
    cmd.push(format!("{here}/confine_frozen.py"));
    cmd.push("--ignore-loops".into());
    env.push(("SPLIT_BIND_PART".into(), i.part.to_string()));
    env.push(("SPLIT_BIND_CONFINE_CACHE".into(), i.cwd_bind.clone()));
    // replay-collision policy: set EXPLICITLY so the C++ default can never drift
    // apart from the keyed knob (mod.rs replay_conflict).
    env.push((
        "SPLIT_BIND_REPLAY_CONFLICT".into(),
        i.knobs.replay_conflict.clone(),
    ));
    if let Some(out) = &i.knobs.dump_state {
        cmd.push("--post-route".into());
        cmd.push(format!("{here}/dump_routing.py"));
        env.push(("SPLIT_DUMP_OUT".into(), out.clone()));
    }
    if i.knobs.fuzzy_hops.is_some() {
        cmd.push("--pre-route".into());
        cmd.push(format!("{here}/fuzzy_rebind.py"));
        env.push((
            "SPLIT_BIND_FUZZY_OUT".into(),
            format!("{BIND}/fuzzy_rebind.json"),
        ));
    }
    cmd.push("--timing-allow-fail".into());
    if let Some(f) = &i.knobs.freq {
        cmd.push("--freq".into());
        cmd.push(f.clone());
    }
    if let Some(cr) = &i.knobs.confine_rest {
        env.push(("SPLIT_BIND_CONFINE_REST".into(), cr.as_str().into()));
        env.push(("SPLIT_BIND_PART".into(), i.part.to_string()));
        env.push(("SPLIT_BIND_CONFINE_CACHE".into(), i.cwd_bind.clone()));
    }
    (cmd, env)
}

/// The bind's -o preplaced / -o prerouted files (replay_gen.py writes them from the gens'
/// routed JSONs) and the netlist splice_gen.py writes (glue + every gen, by name).
pub const HB_BIND_IN: &str = "build/opensstore-bind/bind_in.json";
pub const HB_PREPLACED: &str = "build/opensstore-bind/preplaced.tsv";
pub const HB_PREPLACED_WHY: &str = "build/opensstore-bind/preplaced_why.tsv";
pub const HB_PREROUTED: &str = "build/opensstore-bind/prerouted.tsv";

/// The himbaechel bind: the spliced netlist re-packs every gen, -o preplaced pins
/// each gen cell where its gen build put it, and routing reuse adds -o prerouted (the gens'
/// own routes, LOCKED). The REST confinement hook and its env are the legacy bind's.
pub fn npnr_bind_composition_hb(i: &NpnrBindInputs) -> (Vec<String>, Vec<(String, String)>) {
    let here = i.here;
    let mut cmd: Vec<String> = vec![
        "--device".into(),
        i.part.to_string(),
        "--chipdb".into(),
        i.chipdb.to_string(),
        "-o".into(),
        format!("xdc={}", i.xdc),
        "--json".into(),
        i.combined_in.to_string(),
        "-o".into(),
        format!("fasm={BIND}/bind.fasm"),
        "--log".into(),
        format!("{BIND}/bind_nextpnr.log"),
        "--write".into(),
        format!("{BIND}/bind_routed.json"),
        "--no-sa-refine".into(),
        "-o".into(),
        format!("preplaced={HB_PREPLACED}"),
        "-o".into(),
        format!("preplaced-why={HB_PREPLACED_WHY}"),
        // a pinned tile the re-pack made illegal is placed freely (and named in the why file)
        "-o".into(),
        "preplaced-drop-illegal=1".into(),
    ];
    if i.knobs.reuse_routing {
        // the gens' routes yield to congestion (the legacy fork's yielding reuse), not locked
        cmd.extend([
            "-o".into(),
            format!("prerouted={HB_PREROUTED}"),
            "-o".into(),
            "prerouted-strength=strong".into(),
        ]);
    }
    cmd.push("--pre-place".into());
    cmd.push(format!("{here}/confine_frozen.py"));
    cmd.push("--ignore-loops".into());
    let mut env: Vec<(String, String)> = vec![
        ("SPLIT_BIND_PART".into(), i.part.to_string()),
        ("SPLIT_BIND_CONFINE_CACHE".into(), i.cwd_bind.clone()),
        // confine_frozen.py reads the gens' instance prefixes from it
        ("SPLIT_BIND_PREPLACED".into(), HB_PREPLACED.into()),
    ];
    if let Some(out) = &i.knobs.dump_state {
        cmd.push("--post-route".into());
        cmd.push(format!("{here}/dump_routing.py"));
        env.push(("SPLIT_DUMP_OUT".into(), out.clone()));
    }
    cmd.push("--timing-allow-fail".into());
    if let Some(f) = &i.knobs.freq {
        cmd.push("--freq".into());
        cmd.push(f.clone());
    }
    if let Some(cr) = &i.knobs.confine_rest {
        env.push(("SPLIT_BIND_CONFINE_REST".into(), cr.as_str().into()));
    }
    (cmd, env)
}

/// splice_gen.py: glue + each gen's synth netlist (`<obit>/<wrapper>.json`) → the bind netlist.
pub fn splice_gen_argv(
    here: &str,
    plan_path: &str,
    top: &str,
    gbd: &str,
    gens: &[(String, String, String)],
) -> Vec<String> {
    let mut argv = vec![
        format!("{here}/splice_gen.py"),
        "--glue".into(),
        format!("{BIND}/glue_mapped.json"),
        "--plan".into(),
        plan_path.to_string(),
        "--top".into(),
        top.to_string(),
        "--out".into(),
        HB_BIND_IN.into(),
    ];
    for (pid, wt, inst) in gens {
        argv.push("--gen".into());
        argv.push(format!(
            "{pid}:{inst}:{wt}:{}/{wt}.json",
            obit_dir(gbd, pid)
        ));
    }
    argv
}

/// replay_gen.py: every gen's placement (and, for routing reuse, routing) as the bind's
/// -o preplaced / -o prerouted lines.
pub fn replay_gen_argv(
    here: &str,
    gbd: &str,
    gens: &[(String, String, String)],
    knobs: &Knobs,
) -> Vec<String> {
    let mut argv = vec![
        format!("{here}/replay_gen.py"),
        "--preplaced".into(),
        HB_PREPLACED.into(),
    ];
    if knobs.reuse_routing {
        argv.push("--prerouted".into());
        argv.push(HB_PREROUTED.into());
    }
    for (pid, wt, inst) in gens {
        let ob = obit_dir(gbd, pid);
        argv.push("--gen".into());
        argv.push(format!("{inst}:{ob}/{wt}_routed.json:{ob}/{wt}.json"));
    }
    argv
}

// ── the remaining bind steps (composed at plan time) ──────────────────────────────

/// fasm2frames + xc7frames2bit in the warm container. The part is the COMPILED part (the
/// flash boundary owns die adaptation); its family picks the prjxray-db directory.
pub fn bitgen_script(part: &str) -> Result<String, String> {
    let family = crate::part::prjxray_family(part)?;
    let runtime = crate::exec::runtime::current();
    // Ask each tool for ITS OWN backend, not the global view (which is yosys's). load()
    // guarantees these two agree with yosys — they share this one shell string — but asking
    // the tool is what makes that guarantee load-bearing instead of an assumption.
    let f2f = runtime.tool(ToolId::Fasm2Frames);
    let f2b = runtime.tool(ToolId::Xc7Frames2Bit);
    // `binary` already carries the right spelling per backend: an absolute host path when
    // native, the bare name resolved on the image's PATH when containerized. Only the native
    // python-fronted CLI needs its interpreter prepended.
    let fasm2frames = if f2f.is_native() {
        format!(
            "{} {}",
            f2f.python.as_deref().unwrap_or("python3"),
            f2f.binary_for(ToolId::Fasm2Frames)
        )
    } else {
        f2f.binary_for(ToolId::Fasm2Frames)
    };
    let frames2bit = f2b.binary_for(ToolId::Xc7Frames2Bit);
    Ok(format!(
        "{fasm2frames} --part {part} --db-root /prjxray-db/{family} {BIND}/bind.fasm > {BIND}/bind.frames && {frames2bit} --part-file /prjxray-db/{family}/{part}/part.yaml --part-name {part} --frm-file {BIND}/bind.frames --output-file {BIND}/bind.bit"
    ))
}

// ── gen-pipeline composers (pipeline/gen.rs) ────

pub fn emit_wrapper_argv(
    frontend_tool: String,
    resolved_plan: String,
    pid: &str,
    out: String,
) -> Vec<String> {
    vec![
        frontend_tool,
        "emit-wrapper".into(),
        "--resolved-plan".into(),
        resolved_plan,
        "--partition-id".into(),
        pid.into(),
        "--out".into(),
        out,
    ]
}

/// Container paths are cwd-relative (the /repo mount) — bd, not abs_bd.
pub fn gen_synth_script(
    synth_flags: &str,
    wt: &str,
    bd: &str,
    implementation_json: &str,
) -> String {
    let slang_flags = crate::spec::READ_SLANG_FLAGS.join(" ");
    format!(
        "yosys -l {bd}/yosys.log -p \"read_json {implementation_json}; read_slang {bd}/{wt}.v --top {wt} {slang_flags}; synth_xilinx -flatten -family xc7 {synth_flags} -top {wt}; write_json {bd}/{wt}.json\""
    )
}

/// The --pre-route/--post-route hook pair. SPLIT_GEN_RESERVE_CORRIDOR swaps BOTH slots for
/// wrappers that CHAIN the normal occupants; unset is byte-identical to the
/// classic pair (dump_routing lives in bind/, the rest in gen/).
pub fn hook_pair(split_rel: &str, reserve_corridor: bool) -> (String, String) {
    if reserve_corridor {
        (
            format!("{split_rel}/gen/reserve_corridor.py"),
            format!("{split_rel}/gen/reserve_cleanup.py"),
        )
    } else {
        (
            format!("{split_rel}/gen/emit_gen_manifest.py"),
            format!("{split_rel}/bind/dump_routing.py"),
        )
    }
}

/// The gen P&R: three hooks + env, --no-sa-refine, --timing-allow-fail (a below-target
/// gen still produces its artifact; timing judgment lives downstream). Hook env paths stay
/// RELATIVE, file args ABSOLUTE.
pub struct NpnrGenInputs<'a> {
    pub seed: Option<&'a str>,
    pub chipdb: String,
    pub abs_bd: &'a str,
    pub bd: &'a str,
    pub wt: &'a str,
    pub split_rel: &'a str,
    pub reserve_corridor: bool,
    pub floorplan: &'a str,
    pub plan_path: &'a str,
}

pub fn npnr_gen_composition(i: &NpnrGenInputs) -> (Vec<String>, Vec<(String, String)>) {
    let (abs_bd, bd, wt) = (i.abs_bd, i.bd, i.wt);
    let (pre_route, post_route) = hook_pair(i.split_rel, i.reserve_corridor);
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = i.seed {
        args.push("--seed".into());
        args.push(s.to_string());
    }
    args.extend([
        "--chipdb".into(),
        i.chipdb.clone(),
        "--xdc".into(),
        format!("{abs_bd}/{wt}.xdc"),
        "--json".into(),
        format!("{abs_bd}/{wt}.json"),
        "--log".into(),
        format!("{abs_bd}/nextpnr.log"),
        "--no-sa-refine".into(),
        "--timing-allow-fail".into(),
        "--write".into(),
        format!("{abs_bd}/{wt}_routed.json"),
        "--pre-place".into(),
        format!("{}/gen/pre_place_gen.py", i.split_rel),
        "--pre-route".into(),
        pre_route,
        "--post-route".into(),
        post_route,
    ]);
    let env = vec![
        // Routing confinement: gen-internal nets' routing is clamped to the region rect +
        // this margin (tiles) in router2, so frozen replays can never collide across gens.
        // Gen P&R ONLY — the value is the margin; behavior is keyed by the fork sha.
        ("SPLIT_GEN_ROUTE_CONFINE".into(), gen_route_confine_margin()),
        // Placement spread: HeAP bin-fill limit for the GEN placer only (the bind's placer
        // never sees this env — glue placement stays stock).
        ("SPLIT_GEN_HEAP_BETA".into(), gen_heap_beta()),
        ("SPLIT_GEN_FF_SPREAD".into(), gen_ff_spread()),
        ("SPLIT_FLOORPLAN_JSON".into(), i.floorplan.to_string()),
        ("FRONTEND_PLAN_JSON".into(), i.plan_path.to_string()),
        ("BOUNDARY_GEN_BUILD_DIR".into(), bd.to_string()),
        ("SPLIT_DUMP_OUT".into(), format!("{bd}/gen_state.json")),
    ];
    (args, env)
}

/// The himbaechel gen P&R: the same hooks and hook env as the legacy one, with the fork's
/// env knobs as nextpnr options: the placement spread is --placer-heap-beta, and the routing
/// confinement is -o pr-window (the gen's region plus the margin, in the shared grid) with
/// -o pr-cells=* (every fabric cell is the gen's). The region shape itself stays the
/// pre-place hook's; the window keeps it.
pub fn npnr_gen_composition_hb(
    i: &NpnrGenInputs,
    part: &str,
    window: Option<crate::floorplan::Rect>,
) -> (Vec<String>, Vec<(String, String)>) {
    let (abs_bd, bd, wt) = (i.abs_bd, i.bd, i.wt);
    let (pre_route, post_route) = hook_pair(i.split_rel, false);
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = i.seed {
        args.push("--seed".into());
        args.push(s.to_string());
    }
    args.extend([
        "--device".into(),
        part.to_string(),
        "--chipdb".into(),
        i.chipdb.clone(),
        "-o".into(),
        format!("xdc={abs_bd}/{wt}.xdc"),
        "--json".into(),
        format!("{abs_bd}/{wt}.json"),
        "--log".into(),
        format!("{abs_bd}/nextpnr.log"),
        "--no-sa-refine".into(),
        "--timing-allow-fail".into(),
        "--placer-heap-beta".into(),
        gen_heap_beta(),
        "--write".into(),
        format!("{abs_bd}/{wt}_routed.json"),
    ]);
    if let Some(w) = window {
        args.extend([
            "-o".into(),
            format!("pr-window={},{},{},{}", w.x0, w.y0, w.x1, w.y1),
            "-o".into(),
            "pr-cells=*".into(),
        ]);
    }
    args.extend([
        "--pre-place".into(),
        format!("{}/gen/pre_place_gen.py", i.split_rel),
        "--pre-route".into(),
        pre_route,
        "--post-route".into(),
        post_route,
    ]);
    let env = vec![
        ("SPLIT_GEN_FF_SPREAD".into(), gen_ff_spread()),
        ("SPLIT_FLOORPLAN_JSON".into(), i.floorplan.to_string()),
        ("FRONTEND_PLAN_JSON".into(), i.plan_path.to_string()),
        ("BOUNDARY_GEN_BUILD_DIR".into(), bd.to_string()),
        ("SPLIT_DUMP_OUT".into(), format!("{bd}/gen_state.json")),
        ("SPLIT_BIND_PART".into(), part.to_string()),
    ];
    (args, env)
}

// ── frontend composers (pipeline/frontend.rs) ───────────────

pub fn frontend_elab_script(srcs: &str, top: &str, out: &str, xilinx_cells: &str) -> String {
    let slang_flags = crate::spec::READ_SLANG_FLAGS.join(" ");
    format!(
        "yosys -l build/module_gen_frontend.slang.log -p \"read_verilog {xilinx_cells}; blackbox *; read_slang {srcs} --top {top} --keep-hierarchy {slang_flags}; write_json {out}\""
    )
}

/// One gen elaborated alone with hierarchy kept (the design elaboration's shape), for
/// the parameter fence. Not key material: it only gates.
pub fn frontend_standalone_script(
    srcs: &str,
    module: &str,
    param_flags: &str,
    out: &str,
    log: &str,
    xilinx_cells: &str,
) -> String {
    let slang_flags = crate::spec::READ_SLANG_FLAGS.join(" ");
    format!(
        "yosys -q -l {log} -p \"read_verilog {xilinx_cells}; blackbox *; read_slang {srcs} --top {module} {param_flags} --keep-hierarchy {slang_flags}; write_json {out}\""
    )
}

pub fn frontend_validate_argv(
    frontend_tool: String,
    plan_path: String,
    yosys_json: String,
    resolved_out: String,
) -> Vec<String> {
    vec![
        frontend_tool,
        "validate".into(),
        "--plan".into(),
        plan_path,
        "--json".into(),
        yosys_json,
        "--resolved-out".into(),
        resolved_out,
    ]
}

#[cfg(test)]
#[path = "../tests/tools_tests.rs"]
mod tests;
