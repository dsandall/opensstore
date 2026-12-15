# shortshift.mk — the make entry points every example shares. Each target drives the
# `shortshift` launcher, which runs the toolchains from their installed images; nothing
# here needs a toolchain checkout. Include it from an example's Makefile.
#
#   make bind        split flow: cached gens + one bind pass (opensstore)
#   make gens        build/refresh the gens only (opensstore)
#   make mono        opensstore monolithic flow
#   make openxc7     stock openXC7
#   make vivado      Vivado (needs `vivado` on PATH or VIVADO_BIN)
#   make flash       program the board with the newest bitstream (BIT=… to choose)
#   make sim         the example's testbench, if it defines SIM_TOP + SIM_SOURCES
#
# Pass launcher options through SS_ARGS, e.g. `make bind SS_ARGS="--param n=2"`.

SHORTSHIFT ?= shortshift
# generator rules run python inside the toolchain image (no host python needed)
SHORTSHIFT_PYTHON_BIN ?= $(SHORTSHIFT) run -- python3
SS_ARGS ?=
BOARD ?= basys3
BIT ?=

.PHONY: bind gens mono openxc7 vivado flash sim help
bind:
	$(SHORTSHIFT) build --toolchain opensstore --flow bind $(SS_ARGS)
gens:
	$(SHORTSHIFT) build --toolchain opensstore --flow gens $(SS_ARGS)
mono:
	$(SHORTSHIFT) build --toolchain opensstore --flow mono $(SS_ARGS)
openxc7:
	$(SHORTSHIFT) build --toolchain openxc7 $(SS_ARGS)
vivado:
	$(SHORTSHIFT) build --toolchain vivado $(SS_ARGS)
flash:
	$(SHORTSHIFT) flash --board $(BOARD) $(if $(BIT),--bit $(BIT))

# The simulator runs inside an installed toolchain image (`shortshift run`), so the host
# needs none. SIM_TOOL is iverilog (default) or verilator. SIM_DEPS are generated inputs
# to make first (e.g. a config header).
SIM_TOOL ?= iverilog
SIM_TOP ?=
SIM_SOURCES ?=
SIM_FLAGS ?=
SIM_DEPS ?=
sim: $(SIM_DEPS)
	@test -n "$(SIM_TOP)" || { echo "this example has no testbench (SIM_TOP unset)" >&2; exit 2; }
	@mkdir -p build
ifeq ($(SIM_TOOL),verilator)
	$(SHORTSHIFT) run -- verilator --binary --timing -sv -Wno-fatal $(SIM_FLAGS) \
	  --top-module $(SIM_TOP) -Mdir build/sim_obj -o Vsim $(SIM_SOURCES)
	$(SHORTSHIFT) run -- build/sim_obj/Vsim
else
	$(SHORTSHIFT) run -- iverilog -g2012 $(SIM_FLAGS) -s $(SIM_TOP) -o build/sim_$(SIM_TOP) $(SIM_SOURCES)
	$(SHORTSHIFT) run -- vvp build/sim_$(SIM_TOP)
endif

.DEFAULT_GOAL := help
.PHONY: help
help:
	@echo "targets: mono openxc7 vivado flash sim   (SS_ARGS=… passes launcher options)"
	@echo "preview (split flow, needs a plan): bind gens"
