# seam_drain — the drain-sweep example: wide_relay made
# width-parameterizable so drain_sweep.py can sweep the corridor width W until
# routing-reuse mode drains at the region seam.
#   make opensstore-bind                 # W=64 (default)
#   make opensstore-bind WIDTH=128       # regenerates + rebuilds at W=128
#   make sim WIDTH=96                   # behavioral self-check at W=96
# gen_relay.py emits genA.v/genB.v/seam_drain_top.v/split_flow.json for the WIDTH;
# floorplans are static (floorplans/*.json — the seam geometry is the experiment's
# independent variable, W the sweep variable).
WIDTH    ?= 64
PRESSURE ?= 0
CONFIG := w$(WIDTH)p$(PRESSURE)

# The config guard (cpu_farm pattern): `-include` makes the
# stamp an *included makefile*, so GNU make remakes it before anything else runs.
# The stamp rule compares the on-disk generated design (seam_config.json) against
# the requested CONFIG and cleans the config-specific build state on mismatch —
# a stale W would otherwise silently drive the build.
-include build/.config_stamp

EXAMPLE            := seam_drain
TOP                := seam_drain_top
FRONTEND_PLAN_JSON := split_flow.json
DESIGN_SOURCES     := seam_drain_top.v genA.v genB.v
XDC                := basys3.xdc
EXTRA_DEPS         := seam_drain_top.v genA.v genB.v split_flow.json

include ../../../examples/shortshift.mk

# Generate the design for the current WIDTH. `&:` is a grouped target: ONE run of the recipe
# produces ALL of these files (a plain `:` would run it once per file). It regenerates when the
# GENERATOR (gen_relay.py) changes; a CONFIG switch is handled by the config-stamp recipe below
# (which regenerates in make's remaking phase so the stamp converges).
seam_drain_top.v genA.v genB.v split_flow.json seam_config.json &: gen_relay.py
	python3 gen_relay.py --width $(WIDTH) --pressure $(PRESSURE)

# See the -include comment above: runs every invocation (FORCE); on a CONFIG mismatch it cleans,
# REGENERATES the design (so seam_config.json converges to CONFIG within this recipe), then
# rewrites the stamp. Regenerating INSIDE the recipe is what makes the guard converge across
# make's makefile-remaking restart.
build/.config_stamp: FORCE
	@mkdir -p build
	@gen=$$(python3 -c "import json;print(json.load(open('seam_config.json'))['config'])" 2>/dev/null); \
	 if [ ! -f $@ ] || [ "$$gen" != "$(CONFIG)" ]; then \
	   echo "[seam_drain] CONFIG=$(CONFIG) (on-disk design: '$$gen') — cleaning config-specific build state"; \
	   rm -rf build/opensstore build/opensstore-gen* build/opensstore-bind \
	          build/opensstore-merged build/opensstore-rest build/module_gen_frontend.*; \
	   python3 gen_relay.py --width $(WIDTH) --pressure $(PRESSURE); \
	   printf 'LAST_CONFIG := %s\n' '$(CONFIG)' > $@; \
	 fi

FORCE:

# Behavioral self-check (rung 1): the on-chip checker runs to its verdict with a
# short CHECK_COUNT (>> 2W so every ring lane toggles); the tb prints SIM_PASS/FAIL.
sim: seam_drain_top.v genA.v genB.v
	@mkdir -p build
	iverilog -g2012 -DSEAM_CHECK_COUNT="28'd4000" -o build/tb_seam_drain \
	  -s tb_seam_drain tb_seam_drain.v seam_drain_top.v genA.v genB.v
	vvp build/tb_seam_drain | tail -3
.PHONY: sim
