//! The `sstore` command surface.
//!
//! Invocation contract: `sstore` runs with cwd = the example dir, so relative
//! source/floorplan/build paths resolve against it.

mod build;
mod ctx;
mod hil;
mod oracle;
mod pipeline;
mod purge;
mod resolve;
mod spec;
mod vault;

use build::*;
use ctx::{ctx, Ctx};
use hil::*;
use oracle::*;
use pipeline::*;
use purge::*;
use resolve::*;
use spec::*;
use vault::*;

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "sstore",
    about = "shortshift gen store engine (spec/resolve/bind)"
)]
struct Cli {
    /// Distribution-resolved native/container execution configuration. Required by
    /// every engine command: `shortshift build` writes one per project
    /// (build/runtime.toml); expert mode composes its own.
    #[arg(long, global = true)]
    runtime_config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Compute the spec address of every partition in a plan (JSON on stdout).
    Spec(SpecArgs),
    /// Store query: per-partition exact-spec impls PLUS every other cached placement of the
    /// same HDL (matched through the store's hdl_id records).
    Query(SpecArgs),
    /// THE gen-store resolution: HIT ⇒ integrity-verify + materialize the obit into the build
    /// slot; MISS ⇒ (with --build-misses) run the gen pipeline, then publish.
    Resolve(ResolveArgs),
    /// Build ONE gen through the pipeline (wrapper→xdc→synth→boundary→P&R→contract→expose→
    /// pack) and publish it — what `make opensstore-<pid>` runs.
    Gen(BuildArgs),
    /// The bind pass: obit verify -> glue_source materialize -> exact-key glue
    /// synth (normally a HIT: the hoisted `sstore glue` pre-populated it) -> native frozen
    /// import -> ONE nextpnr pass -> bitgen. `--print-plan` emits the
    /// composed argv/env without running anything (the knob-wiring contract surface).
    Bind(BindCmdArgs),
    /// Publish one partition's build-produced obit as a store impl (the exact step resolve
    /// runs after a miss build; exposed for the contract tests and manual store surgery).
    Publish(PublishArgs),
    /// The frontend as an exact-key Action: elaborate + validate + emit wrappers,
    /// materialized into build/ where the make graph put them. `--print-key` computes the key
    /// only (no docker/build) — the key-sensitivity contract surface.
    Frontend(FrontendArgs),
    /// The glue-synth Action, run ahead of the bind: stage glue_source.json from the
    /// frontend elaboration, then resolve/build the exact-key glue Action — standalone, so
    /// make backgrounds it beside gen resolution and the bind HITs. Requires `sstore
    /// frontend` to have run. `--print-key` computes the key only (no synth, no publish).
    Glue(GlueArgs),
    /// Print the plan's partition ids (space-separated, one line) — make's opensstore-gens
    /// aggregate and the no-cache build-all use it.
    Partitions(PartitionsArgs),
    /// The Vivado-STA oracle as a memoized exact-key Action: run the
    /// fasm2bels -> RapidWright(2022.2.1 pin) -> Vivado STA pipeline on the LIVE bind slot,
    /// attribute it to the published bind package, publish .sstore/actions/oracle/<key>/ and
    /// append the oracle.json sidecar. Run it on a host with Vivado (or point --runner at
    /// something that reaches one); the record stores hostname + runner.
    Oracle(OracleArgs),
    /// Store GC: delete gen impls + action packages older than --older-than-days
    /// that no `sstore.lock` pins, then sweep unreferenced CAS blobs. DRY-RUN by default —
    /// prints every candidate with age/bytes and the totals; pass --apply to delete.
    Purge(PurgeArgs),
    /// HIL verdicts as store provenance: `hil record` appends an append-only
    /// hil.json sidecar to the flashed bind package (sha-guarded against the run-nonced
    /// bind.bit member); `hil list` shows verdicts + a gen impl's derived flight history.
    Hil(HilArgs),
    /// Print a floorplan's CONTENT record (normalized content key + path) as JSON — the
    /// same record selections/bind_stats carry. The engine owns the normalizer; callers
    /// (the vault's pre-build probe) must never derive the key themselves.
    FloorplanKey(FloorplanKeyArgs),
    /// The shortshift adapter protocol: `describe` (option surface) and `point` (one
    /// build's record for the launcher's vault). Pure computation, no runtime config.
    Vault(VaultArgs),
}

#[derive(Args, Clone)]
struct HilArgs {
    #[command(subcommand)]
    cmd: HilCmd,
}

#[derive(Subcommand, Clone)]
enum HilCmd {
    /// Record one flight's verdict into the bind package's hil.json sidecar.
    Record(HilRecordArgs),
    /// List verdicts across bind packages; --gen-impl derives one gen's flight history.
    List(HilListArgs),
}

#[derive(Args, Clone)]
struct HilRecordArgs {
    /// PASS or FAIL; a FAIL is recorded just like a PASS.
    #[arg(long)]
    verdict: String,
    /// the bitstream that was flashed; its sha MUST match the package's bind.bit member.
    #[arg(long, default_value = "build/opensstore-bind/bind.bit")]
    bit: PathBuf,
    /// bind_action_key of the flown package (default: the live slot's bind_stats.json).
    #[arg(long)]
    key: Option<String>,
    #[arg(long, default_value = "basys3")]
    board: String,
    /// where the board was physically attached (remote HIL passes SHORTSHIFT_BOARD_HOST;
    /// default = this hostname).
    #[arg(long)]
    board_host: Option<String>,
    /// the test command that produced the verdict (provenance).
    #[arg(long, default_value = "")]
    test_cmd: String,
}

#[derive(Args, Clone)]
struct HilListArgs {
    /// show the passing binds that CONTAINED this gen impl (derived flight history).
    #[arg(long)]
    gen_impl: Option<String>,
    /// store root override (default: config/[store].root, else <cwd>/.sstore).
    #[arg(long)]
    store: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct SpecArgs {
    #[arg(long)]
    plan: PathBuf,
    #[arg(long)]
    floorplan: PathBuf,
    #[arg(long)]
    part: String,
    /// host nextpnr binary; GIVEN-but-missing is a hard error (arch key requires it).
    #[arg(long)]
    nextpnr_bin: Option<PathBuf>,
    /// store root (durable config, NOT an env knob). Default: <cwd>/.sstore.
    #[arg(long)]
    store: Option<PathBuf>,
    /// emit one partition only.
    #[arg(long)]
    partition: Option<String>,
}

#[derive(Args, Clone)]
struct ResolveArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// where obits materialize, e.g. build/opensstore-{partition_id}.
    #[arg(long, default_value = "build/opensstore-{partition_id}")]
    build_dir_template: String,
    /// on MISS, build the missing gens (one bounded-parallel make) and publish the results.
    #[arg(long)]
    build_misses: bool,
    /// parallelism bound for the miss build (0 = one job per miss). make's GEN_JOBS rides in
    /// here so the knob keeps one meaning across the no-cache and store paths.
    #[arg(long, default_value_t = 0)]
    jobs: usize,
    /// seed CONSTRAINT: only impls built with this seed fit. Falls back to the
    /// GEN_SEED env var when the flag is absent.
    #[arg(long)]
    seed: Option<String>,
    /// selection-record drop for bind_stats ingestion (additive provenance).
    #[arg(long)]
    selections_out: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct BuildArgs {
    #[command(flatten)]
    spec: SpecArgs, // --partition selects the one gen (required at runtime)
    #[arg(long, default_value = "build/opensstore-{partition_id}")]
    build_dir_template: String,
    /// nextpnr --seed; recorded on the published impl. Falls back to GEN_SEED env.
    #[arg(long)]
    seed: Option<String>,
}

#[derive(Args, Clone)]
struct BindCmdArgs {
    /// the plan json; defaults to $FRONTEND_PLAN_JSON then split_flow.json (so
    /// CONFIG-selectable examples keep working).
    #[arg(long)]
    plan: Option<PathBuf>,
    /// the compiled part (make's PART); must agree with the plan's `part` when both are set.
    /// Absent: the plan's `part`, else xc7a50tcpg236-1.
    #[arg(long)]
    part: Option<String>,
    /// compose the full step plan (knobs, freeze argv, native-import nextpnr argv+env) and print
    /// it as JSON — no subprocesses, no writes.
    #[arg(long)]
    print_plan: bool,
}

#[derive(Args, Clone)]
struct FrontendArgs {
    /// the plan json; defaults to $FRONTEND_PLAN_JSON then split_flow.json (the bind's order).
    #[arg(long)]
    plan: Option<PathBuf>,
    /// where wrappers materialize, e.g. build/opensstore-{partition_id} (the gen build slot).
    #[arg(long, default_value = "build/opensstore-{partition_id}")]
    build_dir_template: String,
    /// compute + print the frontend Action key (no docker, no build, no publish).
    #[arg(long)]
    print_key: bool,
}

#[derive(Args, Clone)]
struct GlueArgs {
    /// the plan json; defaults to $FRONTEND_PLAN_JSON then split_flow.json (the bind's order).
    #[arg(long)]
    plan: Option<PathBuf>,
    /// compute + print the glue Action key (stages glue_source.json; no synth, no publish).
    #[arg(long)]
    print_key: bool,
}

#[derive(Args, Clone)]
struct PartitionsArgs {
    /// the plan json; defaults to $FRONTEND_PLAN_JSON then split_flow.json.
    #[arg(long)]
    plan: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct FloorplanKeyArgs {
    /// Path to the floorplan JSON.
    #[arg(long)]
    floorplan: PathBuf,
}

#[derive(Args, Clone)]
struct OracleArgs {
    /// requested clock period (ns, literal token — key material; slack/fmax depend on it).
    #[arg(long, default_value = "10.0")]
    period: String,
    /// runner script (run_sta.sh contract: argv = <example> <period>; rc 2/3 = reconstruction
    /// failure, 4 = Vivado stage). Precedence: this flag > sstore.toml [oracle].runner >
    /// <repo>/tools/vivado_sta/run_sta.sh.
    #[arg(long)]
    runner: Option<PathBuf>,
    /// the RapidWright bridge jar (PIN 2022.2.1; its sha is key material; missing
    /// file = hard error). Precedence: flag > sstore.toml [oracle].rapidwright_jar >
    /// <repo>/tools/vivado_sta/rapidwright-new.jar.
    #[arg(long)]
    rapidwright_jar: Option<PathBuf>,
    /// declared Vivado version string (key material). Precedence: flag > sstore.toml
    /// [oracle].vivado_version > "2025.2" (the version the repo pins).
    #[arg(long)]
    vivado_version: Option<String>,
    /// the part's oracle-data package (shortshift's Dockerfile.oracle-data: conn.db, the
    /// RapidWright device file, identity.json) for a part other than the xc7a50t, whose
    /// data the STA image carries. Its files' shas join the key; the runner gets it as
    /// STA_ORACLE_DATA. Absent, the key is unchanged.
    #[arg(long)]
    oracle_data: Option<PathBuf>,
    /// compute + print the oracle Action key only (no run, no writes).
    #[arg(long)]
    print_key: bool,
    /// Measure a bare nextpnr FASM instead of the live bind package (no sidecar; the
    /// vault links the reading): build dir relative to the example, e.g. build/opensstore.
    /// Requires --artifact-fasm and --artifact-top.
    #[arg(long, requires = "artifact_fasm", requires = "artifact_top")]
    artifact_dir: Option<String>,
    /// FASM file name inside --artifact-dir (e.g. top.fasm).
    #[arg(long, requires = "artifact_dir")]
    artifact_fasm: Option<String>,
    /// design top the reconstruction is driven with (run_sta.sh STA_TOP).
    #[arg(long, requires = "artifact_dir")]
    artifact_top: Option<String>,
    /// output-file naming prefix inside the artifact dir (run_sta.sh STA_PREFIX).
    #[arg(long, default_value = "artifact")]
    artifact_prefix: String,
    /// re-measure even on a key HIT (e.g. after a fasm2bels image fix — the image id is
    /// recorded but deliberately not part of the key).
    #[arg(long)]
    force: bool,
}

#[derive(Args, Clone)]
struct PurgeArgs {
    /// the age policy, EXPLICIT by design (there is no default deletion policy): entries at
    /// least this many days old qualify. Age basis: impl.json timestamp for gen impls (dir
    /// mtime fallback), dir mtime for action packages — printed per candidate.
    #[arg(long)]
    older_than_days: u64,
    /// actually delete. Without it the plan is printed and NOTHING is touched.
    #[arg(long)]
    apply: bool,
    /// store root override (default <cwd>/.sstore).
    #[arg(long)]
    store: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct PublishArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// the obit directory to publish (default: the build slot for --partition).
    #[arg(long)]
    obit_dir: Option<PathBuf>,
    #[arg(long, default_value = "build/opensstore-{partition_id}")]
    build_dir_template: String,
    #[arg(long)]
    seed: Option<String>,
}

/// One command failure type, one exit edge:
/// `Setup` = repo/config discovery failed before any work (exit 2, message printed bare);
/// `Run` = the command itself failed (exit 1, printed "[sstore] <label> error: …").
enum CmdErr {
    Setup(String),
    Run(String),
}

impl From<String> for CmdErr {
    fn from(e: String) -> CmdErr {
        CmdErr::Run(e)
    }
}

impl From<&str> for CmdErr {
    fn from(e: &str) -> CmdErr {
        CmdErr::Run(e.to_string())
    }
}

/// ctx() in the ?-able world: discovery/config failures are Setup by definition.
fn setup() -> Result<Ctx, CmdErr> {
    ctx().map_err(CmdErr::Setup)
}

fn finish(label: &str, r: Result<i32, CmdErr>) -> i32 {
    match r {
        Ok(rc) => rc,
        Err(CmdErr::Setup(e)) => {
            eprintln!("[sstore] {e}");
            2
        }
        Err(CmdErr::Run(e)) => {
            eprintln!("[sstore] {label} error: {e}");
            1
        }
    }
}

pub fn run() -> i32 {
    let cli = Cli::parse();
    // floorplan-key is a pure content computation (no tools, no store) — it dispatches
    // before the runtime-config gate so pre-build probes need no runtime.toml.
    if let Cmd::FloorplanKey(a) = &cli.cmd {
        return finish("floorplan-key", cmd_floorplan_key(a));
    }
    if let Cmd::Vault(a) = &cli.cmd {
        return finish("vault", cmd_vault(a));
    }
    // kept Option in clap so THIS message (not clap's) teaches the fix
    let Some(rc) = cli.runtime_config.as_deref() else {
        eprintln!(
            "[sstore] --runtime-config is required: \
             `shortshift build` writes build/runtime.toml per project — point \
             at that, or compose your own (see bind.py)"
        );
        return 2;
    };
    if let Err(e) = crate::exec::runtime::init(rc) {
        eprintln!("[sstore] {e}");
        return 2;
    }
    match &cli.cmd {
        Cmd::Spec(a) => finish("spec", cmd_spec(a)),
        Cmd::Query(a) => finish("query", cmd_query(a)),
        Cmd::Resolve(a) => finish("resolve", resolve_flow(a)),
        Cmd::Gen(a) => finish("build", build_flow(a)),
        Cmd::Bind(a) => finish("bind", cmd_bind(a)),
        Cmd::Publish(a) => finish("publish", cmd_publish(a)),
        Cmd::Frontend(a) => finish("frontend", cmd_frontend(a)),
        Cmd::Glue(a) => finish("glue", cmd_glue(a)),
        Cmd::Partitions(a) => finish("partitions", cmd_partitions(a)),
        Cmd::Oracle(a) => finish("oracle", cmd_oracle(a)),
        Cmd::Purge(a) => finish("purge", cmd_purge(a)),
        Cmd::FloorplanKey(_) | Cmd::Vault(_) => {
            unreachable!("dispatched before the runtime-config gate")
        }
        // hil keeps per-subcommand labels ("hil record error: …" / "hil list error: …")
        Cmd::Hil(a) => match &a.cmd {
            HilCmd::Record(_) => finish("hil record", cmd_hil(a)),
            HilCmd::List(_) => finish("hil list", cmd_hil(a)),
        },
    }
}

/// Plan resolution shared by frontend/partitions: --plan, else $FRONTEND_PLAN_JSON, else
/// split_flow.json (so CONFIG-selectable examples keep working).
fn resolve_plan_path(plan: &Option<PathBuf>) -> String {
    plan.as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| {
            std::env::var("FRONTEND_PLAN_JSON")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "split_flow.json".to_string())
}
