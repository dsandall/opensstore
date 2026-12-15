#!/usr/bin/env python3
"""gen_farm.py — generate a parameterized CPU design from a thin config layer.

One example, several configs (CONFIG = farm-<core>-n<N> | socket-<core>):

  farm profile: N `<core>_core_gen` instances + N `otter_checker`s + PASS=&all
  aggregation + inline USB-UART TX of {started[N-1:0],done[N-1:0]}. The farm is a CONSUMER of
  the content-addressed gen library: `make opensstore-bind` resolves each core from
  the shared store (HIT if {HDL,slot} match a prior build) and builds only misses.
    farm-otter-n4    8-BRAM otter cores in four_otter's slots (library HITs)
    farm-otter-n2    16-BRAM `otter_core_gen16` cores in two_otter_split's slots —
                     the N=2 CPU-bind coverage that subsumed two_otter_split
    farm-hazard3-n4  8-BRAM hazard3 cores

  socket profile (subsumes riscv-coreswap): ONE SoC swap socket —
  `cpu_core_gen` (CPU + 16-BRAM + UART-TX-in-gen, the {clk,rst,tx,led_we,led_data} face) +
  LED register / 7-seg / serial-TX rest. CORE=otter|hazard3 swaps the wrapped MCU only; the
  face, boundary, floorplan, firmware (test_main UART/ISA image) and test are identical.

Emits farm_top.v, split_flow.<CONFIG>.json, floorplan.json, farm_config.json for the config —
all into build/ (--out): generated artifacts never land in the source dir, which stays
git-clean across prepares (the committed floorplan reference set lives in floorplans/).
"""
import argparse
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))

# The otter gen's HDL sources + boundary API — identical to four_otter (-> same HDL identity).
OTTER_SOURCE = ("{gen}.v ../riscv-otter/OTTER_CPU.sv ../riscv-otter/CSR.sv "
                "../riscv-otter/Mult4to1.sv ../riscv-otter/ArithLogicUnit.sv "
                "../riscv-otter/CU_Decoder.sv ../riscv-otter/ControlUnit.sv "
                "../riscv-otter/bram_dualport.sv ../riscv-otter/registerFile.sv "
                "../riscv-otter/ProgCount.sv ../riscv-otter/programmer.sv "
                "../riscv-otter/uart_rx.sv ../riscv-otter/uart_rx_word.sv "
                "../riscv-otter/uart_tx.sv ../riscv-otter/uart_tx_word.sv")
# The hazard3 gen's HDL: a farm/socket wrapper + the hazard3 core sources from the
# riscv-hazard3 example dir (byte-identical to the former riscv-coreswap copies).
HAZARD3_SOURCE = ("{gen}.v " + " ".join(
    "../riscv-hazard3/" + f for f in (
        "hazard3_alu.v hazard3_branchcmp.v hazard3_core.v "
        "hazard3_cpu_1port.v hazard3_csr.v hazard3_decode.v hazard3_frontend.v "
        "hazard3_instr_decompress.v hazard3_irq_ctrl.v hazard3_mul_fast.v "
        "hazard3_muldiv_seq.v hazard3_onehot_encode.v hazard3_onehot_priority.v "
        "hazard3_onehot_priority_dynamic.v hazard3_pmp.v hazard3_power_ctrl.v "
        "hazard3_priority_encode.v hazard3_regfile_1w2r.v hazard3_shift_barrel.v "
        "hazard3_triggers.v HAZARD3_MCU.sv programmer.sv uart_rx.sv uart_rx_word.sv "
        "uart_tx.sv uart_tx_word.sv").split()))
CORE_SOURCE = {"otter": OTTER_SOURCE, "hazard3": HAZARD3_SOURCE}
W13_SOURCE = ("otter_core_gen_w13.v OTTER_CPU_w13.sv ../riscv-otter/CSR.sv "
              "../riscv-otter/Mult4to1.sv ArithLogicUnit_nomul.sv "
              "../riscv-otter/CU_Decoder.sv ../riscv-otter/ControlUnit.sv "
              "../riscv-otter/bram_dualport.sv ../riscv-otter/registerFile.sv "
              "../riscv-otter/ProgCount.sv ../riscv-otter/programmer.sv "
              "../riscv-otter/uart_rx.sv ../riscv-otter/uart_rx_word.sv "
              "../riscv-otter/uart_tx.sv ../riscv-otter/uart_tx_word.sv")
CORE_SOURCE["otter-w13"] = W13_SOURCE
# The socket profile keeps riscv-coreswap's exact OTTER_CPU.sv (local copy: fixed 16-BRAM,
# no MEM_ADDR_WIDTH parameter) rather than ../riscv-otter's parameterized variant, so the
# socket-otter gen netlist reproduces the coreswap dataset exactly. (The parameterized MCU
# emits one extra memory-decode LUT, which was enough to tip the legacy full-lock bind's
# analytic placer into an assertion.)
SOCKET_CORE_SOURCE = {"otter": OTTER_SOURCE.replace("../riscv-otter/OTTER_CPU.sv", "OTTER_CPU.sv"),
                      "hazard3": HAZARD3_SOURCE}
# Rest-side SoC peripherals for the socket profile (7-seg display driven by the LED value).
DISPLAY_SOURCES = ["../riscv-otter/SevSegDisp.sv", "../riscv-otter/CathodeDriver.sv",
                   "../riscv-otter/BCD.sv"]

# Farm face: write-only LED launch boundary (the contract proven on silicon).
EXPECTED_PORTS = [
    {"name": "clk", "role": "clock", "direction": "input", "width": 1},
    {"name": "rst", "role": "reset", "direction": "input", "width": 1},
    {"name": "led_data", "role": "launch", "direction": "output", "width": 16},
    {"name": "led_we", "role": "launch", "direction": "output", "width": 1},
]
# two_otter_split parity (farm-otter-n2): same face with per-interface tags so
# the v_iface_edges floorplan variant (interfaces: leds/ctrl) resolves edge membership.
EXPECTED_PORTS_IFACE = [
    {"name": "clk", "role": "clock", "direction": "input", "width": 1},
    {"name": "rst", "role": "reset", "direction": "input", "width": 1},
    {"name": "led_data", "role": "launch", "direction": "output", "width": 16, "iface": "leds"},
    {"name": "led_we", "role": "launch", "direction": "output", "width": 1, "iface": "ctrl"},
]
# Socket face: the riscv-coreswap swap-socket ABI (UART TX inside the gen).
SOCKET_EXPECTED_PORTS = [
    {"name": "clk", "role": "clock", "direction": "input", "width": 1},
    {"name": "rst", "role": "reset", "direction": "input", "width": 1},
    {"name": "tx", "role": "launch", "direction": "output", "width": 1},
    {"name": "led_we", "role": "launch", "direction": "output", "width": 1},
    {"name": "led_data", "role": "launch", "direction": "output", "width": 16},
]
CORE_GEN = {"otter": "otter_core_gen", "hazard3": "hazard3_core_gen",
            "otter-w13": "otter_core_gen_w13"}

# ── Floorplan slot sets ──────────────────────────────────────────────────────────────────
# The committed floorplans/<config>/baseline.json is the SINGLE source of a config's slot
# layout (the floorplan axis is named files; region names = the plan's
# core0..N-1). n2 still embeds its layout below — its committed baseline has drifted from
# the parity content and switching the read would change what gets built.


def committed_blocks(config, n):
    path = os.path.join(HERE, "floorplans", config, "baseline.json")
    regions = json.load(open(path))["gen_regions"]
    missing = [f"core{i}" for i in range(n) if f"core{i}" not in regions]
    if missing:
        raise SystemExit(
            f"[gen_farm] {path} lacks region(s) {missing} — the committed baseline "
            "must use the plan's core0..N-1 names")
    return {f"core{i}": regions[f"core{i}"] for i in range(n)}


# two_otter_split's baseline (coreA/coreB -> core0/core1): core0 = LEFT tall region
# (BRAM column 19), core1 = RIGHT region (BRAM columns 75+95). 16-BRAM cores.
TWO_OTTER_BLOCKS = {
    "core0": {"nextpnr_grid": {"x0": 10, "x1": 52, "y0": 56, "y1": 155},
              "boundary_zone": {"strategy": "manual",
                                "nextpnr_grid": {"x0": 10, "x1": 52, "y0": 49, "y1": 51}}},
    "core1": {"nextpnr_grid": {"x0": 56, "x1": 104, "y0": 107, "y1": 155},
              "boundary_zone": {"strategy": "manual",
                                "nextpnr_grid": {"x0": 56, "x1": 104, "y0": 106, "y1": 108}}},
}
# riscv-coreswap's single-socket slot: whole-width region, boundary band below.
SOCKET_BLOCKS = {
    "core": {"nextpnr_grid": {"x0": 14, "x1": 104, "y0": 107, "y1": 155},
             "boundary_zone": {"strategy": "manual",
                               "nextpnr_grid": {"x0": 10, "x1": 104, "y0": 106, "y1": 107}}},
}

# four_otter's proven otter_checker, embedded verbatim (HIL-validated).
CHECKER = '''module otter_checker (
    input  wire        sclk,
    input  wire        rst,
    input  wire        led_we,
    input  wire [15:0] led_data,
    output wire        pass,
    output wire        fail,
    output wire        done,
    output wire        running,
    output wire        started_o
);
    reg [15:0] expected;
    reg  [7:0] good;
    reg        started, r_pass, r_fail, r_done, r_running;

    always @(posedge sclk) begin
        if (rst) begin
            expected <= 16'd0; good <= 8'd0;
            started  <= 1'b0; r_pass <= 1'b0; r_fail <= 1'b0; r_done <= 1'b0; r_running <= 1'b0;
        end else if (!r_done) begin
            r_running <= 1'b1;
            if (led_we) begin
                if (!started) begin
                    started  <= 1'b1;
                    expected <= led_data + 16'd1;   // sync to first value
                end else if (led_data == expected) begin
                    expected <= expected + 16'd1;
                    good     <= good + 8'd1;
                    if (good == 8'd32) begin r_pass <= 1'b1; r_done <= 1'b1; r_running <= 1'b0; end
                end else begin
                    r_fail <= 1'b1; r_done <= 1'b1; r_running <= 1'b0;
                end
            end
        end
    end

    assign pass = r_pass;  assign fail = r_fail;  assign done = r_done;  assign running = r_running;  assign started_o = started;
endmodule
`default_nettype wire
'''


def config_name(profile, core, n):
    return f"socket-{core}" if profile == "socket" else f"farm-{core}-n{n}"


def farm_design(n, core):
    """farm profile: top text + plan partitions/sources + floorplan blocks."""
    gen = CORE_GEN[core]
    ports = EXPECTED_PORTS
    if n == 6 and core == "otter-w13":
        blocks = committed_blocks("farm-otter-w13-n6", 6)
        note = "cpu_farm otter-w13 N=6 — former six_otter_split 96%-BRAM floorplan"
    elif n == 4:
        blocks, note = committed_blocks("farm-otter-n4", 4), (
            f"cpu_farm {core} N={n} — N=4 reuses four_otter's slots so gens HIT the library")
    elif n == 2:
        # Floorplans are CORE-TYPE AGNOSTIC: the N-keyed slot layouts
        # serve any core; only the highest-N layout is core-tuned (the n6 96%-BRAM case
        # above). The otter-specific bits below are the two_otter parity config, not the
        # floorplan.
        blocks, note = TWO_OTTER_BLOCKS, (
            f"cpu_farm {core} N=2 — two_otter_split's slots "
            "(coreA/coreB -> core0/core1)")
        if core == "otter":
            gen = "otter_core_gen16"   # 16-BRAM wrapper: the two_otter parity config
            ports = EXPECTED_PORTS_IFACE
            note = ("cpu_farm otter N=2 — two_otter_split's slots "
                    "(coreA/coreB -> core0/core1), 16-BRAM otter_core_gen16 cores")
    else:
        raise SystemExit(f"[gen_farm] farm-{core}-n{n} floorplan not defined "
                         "(slot layouts are core-agnostic: n2/n4 any core; n6 otter-w13 only)")
    band = lambda op, p: (" " + op + " ").join(f"{p}{i}" for i in range(n))
    tick = chr(96)

    cores = "".join(
        f'    (* SHORTSHIFT_GEN = "core{i}" *)\n'
        f'    {gen} u_core{i} (.clk(sclk), .rst(rst), .led_data(led_data_{i}), .led_we(led_we_{i}));\n\n'
        for i in range(n))
    chks = "".join(
        f'    otter_checker chk{i} (.sclk(sclk), .rst(rst), .led_we(led_we_{i}), .led_data(led_data_{i}),\n'
        f'                        .pass(pass{i}), .fail(fail{i}), .done(done{i}), .running(run{i}),\n'
        f'                        .started_o(st{i}));\n'
        for i in range(n))
    decl = "\n".join(f"    wire pass{i}, fail{i}, done{i}, run{i}, st{i};" for i in range(n))
    # status byte {started[N-1:0], done[N-1:0]} zero-padded to 8 bits (N<=4)
    st_bits = "".join(f"st{i}, " for i in reversed(range(n)))
    dn_bits = "".join(f"done{i}" + (", " if i else "") for i in reversed(range(n)))
    pad = 8 - 2 * n
    if n > 4:
        status = "{4'b0, running, done, fail, pass}"
    else:
        status = ("{" + (f"{pad}'b0, " if pad else "") + st_bits + dn_bits + "}")

    top = f'''{tick}default_nettype none
// farm_top — parameterized {core} CPU farm (N={n}), generated by gen_farm.py.
// Consumes the content-addressed gen library: each core is a {gen} gen resolved from the store.
// PASS only when ALL cores' MMIO LED-write sequences verify (a dead core can never pass).
module farm_top (
    input  wire       clk,
    input  wire       rst,
    output wire [3:0] led,
    output wire [3:0] jc,
    output wire       RsTx
);
    wire bufg; BUFG bufgctrl (.I(clk), .O(bufg));
    reg sclk = 1'b0; always @(posedge bufg) sclk <= ~sclk;   // ~50 MHz core clock

    wire [15:0] {", ".join(f"led_data_{i}" for i in range(n))};
    wire        {", ".join(f"led_we_{i}" for i in range(n))};

{cores}{decl}

{chks}
    wire pass    = {band("&", "pass")};
    wire fail    = {band("|", "fail")};
    wire done    = {band("&", "done")};
    wire running = {band("|", "run")};
    assign jc  = {{running, done, fail, pass}};
    assign led = {{fail, pass, running, done}};

    // ── Per-core status over USB-UART: {{started,done}} on RsTx=A18 -> /dev/ttyUSB1 ──
    wire [7:0] status = {status};
    localparam integer CPB = 868;
    reg  [9:0]  baud = 10'd0; wire tick = (baud == CPB-1);
    reg  [3:0]  bitpos = 4'd0; reg [9:0] frame = 10'h3FF; reg txr = 1'b1; reg [23:0] gap = 24'd0;
    always @(posedge bufg) begin
        baud <= tick ? 10'd0 : baud + 10'd1;
        if (tick) begin
            if (bitpos == 4'd0) begin
                txr <= 1'b1; gap <= gap + 24'd1;
                if (gap == 24'd50) begin gap <= 24'd0; frame <= {{1'b1, status, 1'b0}}; bitpos <= 4'd1; end
            end else begin
                txr <= frame[0]; frame <= {{1'b1, frame[9:1]}};
                bitpos <= (bitpos == 4'd10) ? 4'd0 : bitpos + 4'd1;
            end
        end
    end
    assign RsTx = txr;
endmodule

{CHECKER}'''

    source = CORE_SOURCE[core].format(gen=gen)
    parts = [{
        "partition_id": f"core{i}", "module": gen, "instance_path": f"u_core{i}",
        "wrapper_top": f"core{i}_wrapper", "source": source, "expected_ports": ports,
    } for i in range(n)]
    plan_extra = {
        "rest_sources": ["farm_top.v"], "xdc": "basys3.xdc",
        "clock_ports": ["clk", "CLK", "sclk", "clock"],
        "reset_ports": ["rst", "reset", "EXT_RESET"],
    }
    return top, source.split(), parts, plan_extra, blocks, note


def socket_design(core):
    """socket profile: the riscv-coreswap SoC swap socket, one cpu_core_gen."""
    top = '''`default_nettype none
// farm_top (socket profile) — the CPU swap-socket SoC (ex-riscv-coreswap):
// a RISC-V core gen + shared peripherals (the rest), generated by gen_farm.py.
//
// GEN  (cpu_core_gen): CPU + 16-BRAM memory + UART TX  (the swappable core).
// REST (here):         LED register, 7-seg display, serial-TX pin, clock divider.
// Boundary is launch-only + latency-tolerant (tx serial, decoded LED write), so the
// UART/ISA test runs across the split. Same ports/XDC/firmware/test as riscv-otter.
module farm_top (
    input  wire        clk,
    input  wire        BTNL,
    input  wire        BTNC,
    input  wire [15:0] SWITCHES,
    input  wire        RX,
    input  wire        rst,        // active-high reset from the Arduino (JC pin 7)
    output wire        TX,
    output wire [15:0] LEDS,
    output wire [7:0]  CATHODES,
    output wire [3:0]  ANODES
);
    wire bufg;
    BUFG bufgctrl (.I(clk), .O(bufg));

    reg sclk = 1'b0;                    // 50 MHz core clock (clk/2), as in riscv-otter
    always @(posedge bufg) sclk <= ~sclk;

    // ── Core gen (CPU + BRAM + UART) ─────────────────────────────────────────
    wire        tx_g, led_we;
    wire [15:0] led_data;
    (* SHORTSHIFT_GEN = "core" *)
    cpu_core_gen u_core (
        .clk(sclk), .rst(rst),
        .tx(tx_g), .led_we(led_we), .led_data(led_data)
    );

    // ── Rest: shared SoC peripherals ─────────────────────────────────────────
    reg [15:0] r_leds = 16'b0;
    always @(posedge sclk) if (led_we) r_leds <= led_data;
    assign LEDS = r_leds;
    assign TX   = tx_g;

    // 7-seg display driven by the LED value — real SoC logic living in the rest.
    SevSegDisp ssd (
        .DATA_IN(r_leds), .CLK(bufg), .MODE(1'b0),
        .CATHODES(CATHODES), .ANODES(ANODES)
    );

    wire _unused = &{1'b0, BTNL, BTNC, SWITCHES, RX};
endmodule
`default_nettype wire
'''
    source = SOCKET_CORE_SOURCE[core].format(gen=f"cpu_core_gen.{core}")
    parts = [{
        "partition_id": "core", "module": "cpu_core_gen", "instance_path": "u_core",
        "wrapper_top": "core_wrapper", "source": source,
        "expected_ports": SOCKET_EXPECTED_PORTS,
    }]
    plan_extra = {
        "rest_sources": ["farm_top.v"] + DISPLAY_SOURCES, "xdc": "basys3.socket.xdc",
        "clock_ports": ["clk", "CLK", "sclk", "clock"],
        "reset_ports": ["rst", "EXT_RST", "reset"],
    }
    note = f"cpu_farm socket-{core} — riscv-coreswap's swap-socket slot"
    return top, source.split() + DISPLAY_SOURCES, parts, plan_extra, SOCKET_BLOCKS, note


def prepare_cleanup(config, outdir):
    """The .config_stamp guard, owned by the generator (not the Makefile):
    a stale materialization from another config would linger, so on a config
    mismatch drop the config-specific build state + memory images before regenerating."""
    import shutil, glob
    try:
        gen = json.load(open(os.path.join(outdir, "farm_config.json")))["config"]
    except Exception:
        gen = None
    stamp = os.path.join(outdir, ".config_stamp")
    if os.path.exists(stamp) and gen == config:
        return
    print(f"[gen_farm] CONFIG={config} (on-disk design: {gen!r}) — cleaning config-specific build state")
    for pat in ("build/opensstore", "build/opensstore-core*", "build/opensstore-bind",
                "build/opensstore-merged", "build/opensstore-rest"):
        for d in glob.glob(os.path.join(HERE, pat)):
            shutil.rmtree(d, ignore_errors=True)
    # NOT the memory .mem files: prepare_outputs unconditionally rewrites the requested
    # core's image, and the OTHER core's image is a sibling config's declared data leaf
    # (cpu_socket hashes ../cpu_farm/<core>_memory.mem into its design identity) —
    # deleting it here yanked the leaf mid-window and broke vault recording.
    for f in glob.glob(os.path.join(HERE, "build/module_gen_frontend.*")):
        if os.path.exists(f):
            os.remove(f)


def prepare_outputs(config, profile, core, plan, outdir):
    """The rest of the prepare contract: firmware image (built by the firmware sub-make —
    make stays a build tool here, not the flow arbiter), the config stamp
    (still readable by the make path), and build/prepared.toml — the generator's
    resolved outputs the launcher overlays onto [design]."""
    import subprocess
    img = "test_main.mem" if profile == "socket" else "blink.mem"
    memory = "hazard3_memory.mem" if core == "hazard3" else "otter_memory.mem"
    fw = os.path.join(HERE, "firmware", img)
    if not os.path.exists(fw):
        subprocess.run(["make", "-C", os.path.join(HERE, "firmware"), img], check=True)
    import shutil
    # The memory image stays at the example root: the gen HDL $readmemh's the bare
    # filename, resolved against the build cwd (untracked scratch, not a git-clean concern).
    shutil.copyfile(fw, os.path.join(HERE, memory))
    with open(os.path.join(outdir, ".config_stamp"), "w") as f:
        f.write(f"LAST_CONFIG := {config}\n")
    plan_rel = os.path.relpath(os.path.join(outdir, f"split_flow.{config}.json"), HERE)
    lines = [
        "# generated by gen_farm.py --prepare; the launcher overlays this onto [design]",
        f'plan = "{plan_rel}"',
        'top = "farm_top"',
        "sources = [" + ", ".join(f'"{s}"' for s in plan["design_sources"]) + "]",
        f'data = ["{memory}"]',
    ]
    with open(os.path.join(outdir, "prepared.toml"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"[gen_farm] prepared: plan={plan_rel} memory={memory}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=4)
    ap.add_argument("--core", choices=["otter", "hazard3", "otter-w13"], default="otter")
    ap.add_argument("--profile", choices=["farm", "socket"], default="farm")
    ap.add_argument("--prepare", action="store_true",
                    help="prepare-contract mode: own the config-stamp cleanup, "
                         "build the firmware image, write build/prepared.toml")
    ap.add_argument("--out", default=os.path.join(HERE, "build"),
                    help="output dir for the generated artifacts (default: build/ — "
                         "generated files never land in the source dir)")
    args = ap.parse_args()
    n, core, profile = args.n, args.core, args.profile
    if profile == "socket":
        n = 1
    config = config_name(profile, core, n)
    outdir = os.path.abspath(args.out)
    os.makedirs(outdir, exist_ok=True)
    if args.prepare:
        prepare_cleanup(config, outdir)

    if profile == "socket":
        top, design_sources, parts, plan_extra, blocks, note = socket_design(core)
    else:
        top, design_sources, parts, plan_extra, blocks, note = farm_design(n, core)

    open(os.path.join(outdir, "farm_top.v"), "w").write(top)

    # Consumers (yosys, sstore, the bind) resolve source paths against the example dir, so
    # the generated top rides its outdir-relative name (build/farm_top.v by default).
    top_rel = os.path.relpath(os.path.join(outdir, "farm_top.v"), HERE)
    rest_sources = [top_rel if s == "farm_top.v" else s for s in plan_extra["rest_sources"]]
    # generated floorplan gets a STABLE NAME under the example's floorplans/ dir
    # (survives build wipes; names the stats axis); the plan points at it relative
    # to wherever the plan itself lands.
    floorplan_rel = os.path.relpath(
        os.path.join(HERE, "floorplans", f"auto-{config}.json"), outdir)
    plan = {"version": 1, "top": "farm_top",
            # design_sources drives the frontend synth (module_gen_frontend generates DESIGN_SOURCES
            # from this) — must include the gen sources, not just the top, or the gen module is
            # absent from the yosys JSON.
            "design_sources": [top_rel] + design_sources,
            "rest_sources": rest_sources, "xdc": plan_extra["xdc"],
            "floorplan_json": floorplan_rel, "part": "xc7a50tcpg236-1",
            "clock_ports": plan_extra["clock_ports"],
            "reset_ports": plan_extra["reset_ports"], "partitions": parts}
    json.dump(plan, open(os.path.join(outdir, f"split_flow.{config}.json"), "w"), indent=2)

    # _config: the floorplan carries its own NAME (content-key-neutral — the normalizer
    # drops underscore keys, verified 2026-07-30). Every vault-pinned snapshot of this
    # generated file stays nameable after build/ is wiped; viewers read it directly.
    fp = {"version": 1, "_config": config, "_expect": "pass", "_note": note,
          "gen_regions": blocks}
    _fpdir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "floorplans")
    os.makedirs(_fpdir, exist_ok=True)
    json.dump(fp, open(os.path.join(_fpdir, f"auto-{config}.json"), "w"), indent=2)

    cfg = {"config": config, "profile": profile, "core": core, "n": n,
           "plan": f"split_flow.{config}.json",
           "test": "uart-isa" if profile == "socket" else "jc-checker"}
    json.dump(cfg, open(os.path.join(outdir, "farm_config.json"), "w"), indent=2)
    rel = os.path.relpath(outdir, HERE)
    print(f"[gen_farm] wrote {rel}/{{farm_top.v, split_flow.{config}.json, floorplan.json, "
          f"farm_config.json}} for {config}")
    if args.prepare:
        prepare_outputs(config, profile, core, plan, outdir)


if __name__ == "__main__":
    main()
