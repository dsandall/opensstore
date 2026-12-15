# opensstore.mk — the opensstore toolchain's MONOLITHIC flow. Self-contained: invoked via
# `make -f` by the shortshift launcher (`shortshift build --toolchain opensstore --flow mono`)
# with the design vars from shortshift.toml [design].

# Self-derived paths (module_gen.mk's idiom): this file lives in split_flow/.
OPENSSTORE_SPLIT_DIR := $(patsubst %/,%,$(dir $(lastword $(MAKEFILE_LIST))))
OPENSSTORE_DIR ?= $(abspath $(OPENSSTORE_SPLIT_DIR)/..)
OPENSSTORE_IMAGE  ?= opensstore:debian-trixie-yosys069

# Defaults when the launcher passes none.
PART ?= xc7a50tcpg236-1
# What the part names (sstore's part.rs): the device (chipdb name, the part without its
# speed grade) and the prjxray-db family directory bitgen reads.
CHIPDB_DEVICE = $(shell echo '$(firstword $(subst -, ,$(PART)))' | tr A-Z a-z)
PRJXRAY_FAMILY = $(or $(if $(filter xc7a%,$(CHIPDB_DEVICE)),artix7)$(if $(filter xc7k%,$(CHIPDB_DEVICE)),kintex7)$(if $(filter xc7z%,$(CHIPDB_DEVICE)),zynq7)$(if $(filter xc7s%,$(CHIPDB_DEVICE)),spartan7),$(error PART $(PART): not a 7-series part prjxray-db covers (xc7a/xc7k/xc7z/xc7s)))
BUILD ?= $(CURDIR)/build
EXAMPLE ?= $(notdir $(CURDIR))
YOSYS_EXTRA_FLAGS ?=
EXTRA_DEPS ?=
SHORTSHIFT_PYTHON_BIN ?= python3

# Allow an example to mount a larger tree into Docker when its design sources
# are shared from a sibling directory (the launcher computes these in mono flow).
OPENSSTORE_DOCKER_ROOT    ?= $(CURDIR)
OPENSSTORE_DOCKER_WORKDIR ?= /work

# Local nextpnr paths — override in config.mk if needed
OPENSSTORE_NEXTPNR_BIN   ?= $(OPENSSTORE_DIR)/nextpnr-xilinx/build/nextpnr-xilinx
OPENSSTORE_CHIPDB        ?= $(OPENSSTORE_DIR)/build/chipdb
OPENSSTORE_PRJXRAY_DB    ?= $(OPENSSTORE_DIR)/nextpnr-xilinx/xilinx/external/prjxray-db
# The nextpnr engine: legacy (the opensstore fork of nextpnr-xilinx, the default image) or
# himbaechel (openXC7/nextpnr, Dockerfile.himbaechel; the launcher passes it from the
# installed image's identity). himbaechel chipdbs are per die and its options are -o ones.
OPENSSTORE_ENGINE ?= legacy
OPENSSTORE_DIE = $(call opensstore_die,$(CHIPDB_DEVICE))
opensstore_die_raw = $(shell echo '$(1)' | sed -E 's/^(xc7z007s|xc7z012s|xc7z014s|xc7[azks][0-9]+t?|xc7vx[0-9]+t?).*/\1/')
opensstore_die = $(or $(word 2,$(subst :, ,$(filter $(call opensstore_die_raw,$(1)):%,xc7a35t:xc7a50t xc7z007s:xc7z010 xc7z035:xc7z045 xc7s75:xc7s100))),$(call opensstore_die_raw,$(1)))
# $(1) = xdc, $(2) = fasm: the chipdb, constraint and fasm arguments in the engine's spelling
ifeq ($(OPENSSTORE_ENGINE),himbaechel)
opensstore_pnr_io = --device $(PART) --chipdb $(OPENSSTORE_CHIPDB)/$(OPENSSTORE_DIE).bin -o xdc=$(1) -o fasm=$(2)
OPENSSTORE_IMAGE_PRJXRAY_DB ?= /usr/share/himbaechel/prjxray-db
else ifeq ($(OPENSSTORE_ENGINE),legacy)
opensstore_pnr_io = --chipdb $(OPENSSTORE_CHIPDB)/$(CHIPDB_DEVICE).bin --xdc $(1) --fasm $(2)
OPENSSTORE_IMAGE_PRJXRAY_DB ?= /usr/share/nextpnr-xilinx/external/prjxray-db
else
$(error OPENSSTORE_ENGINE must be legacy or himbaechel, not '$(OPENSSTORE_ENGINE)')
endif
# Extra flags forwarded to nextpnr-xilinx — useful for experiments, e.g.:
#   OPENSSTORE_NEXTPNR_FLAGS=--no-sa-refine
OPENSSTORE_NEXTPNR_FLAGS ?=
# Extra yosys -p commands run AFTER the sources are read but BEFORE synth_xilinx.
OPENSSTORE_YOSYS_PRE_P ?=

# read_slang is the ONE user-HDL frontend engine-wide: mono parses with the same sv-elab
# the split flow and the store's hasher use, so key and build never elaborate differently.
# The cells_sim preload + blackbox mirrors the split frontend: sv-elab's
# no-unknown-modules policy needs primitive declarations in scope; $(1) = the yosys
# share dir (in-image vs bundle layout).
OPENSSTORE_SLANG_READ = read_verilog $(1)/xilinx/cells_sim.v; blackbox *; read_slang $(DESIGN_SOURCES) --top $(TOP) --timescale 1ns/1ns --relax-enum-conversions
OPENSSTORE_YOSYS_BIN ?= yosys
OPENSSTORE_YOSYS_DATDIR ?=
OPENSSTORE_FASM2FRAMES_BIN ?= fasm2frames
OPENSSTORE_FRAMES2BIT_BIN ?= xc7frames2bit

SHORTSHIFT_ROOT ?= $(abspath $(OPENSSTORE_SPLIT_DIR)/../../..)
# Package commons (first included package supplies them; later packages skip — the
# SHORTSHIFT_HUB_LOADED guard): build-dir rule, clean, mega-tester path.
ifneq ($(SHORTSHIFT_HUB_LOADED),1)
SHORTSHIFT_HUB_LOADED := 1
$(BUILD)/%:
	mkdir -p $@
export PYTHONPATH := $(SHORTSHIFT_ROOT)/tools/mega-tester:$(PYTHONPATH)
.PHONY: clean
clean:
	rm -rf $(BUILD)
endif

.PHONY: opensstore opensstore-docker

ifneq ($(filter binary source,$(SHORTSHIFT_DISTRIBUTION_BACKEND)),)
opensstore: $(EXTRA_DEPS) | $(BUILD)/opensstore
	@date +%s > $(BUILD)/opensstore/.start_time
	$(if $(OPENSSTORE_YOSYS_DATDIR),YOSYS_DATDIR=$(OPENSSTORE_YOSYS_DATDIR)) $(OPENSSTORE_YOSYS_BIN) \
	  -p "$(call OPENSSTORE_SLANG_READ,$(if $(OPENSSTORE_YOSYS_DATDIR),$(OPENSSTORE_YOSYS_DATDIR),$(dir $(OPENSSTORE_YOSYS_BIN))../share/yosys))" \
	  $(OPENSSTORE_YOSYS_PRE_P) \
	  -p "synth_xilinx -flatten -family xc7 $(YOSYS_EXTRA_FLAGS) -top $(TOP)" \
	  -l build/opensstore/yosys.log -o build/opensstore/$(TOP).json
	$(if $(SHORTSHIFT_PYTHONHOME),PYTHONHOME=$(SHORTSHIFT_PYTHONHOME)) $(OPENSSTORE_NEXTPNR_BIN) \
	  $(call opensstore_pnr_io,$(XDC),build/opensstore/$(TOP).fasm) \
	  --json build/opensstore/$(TOP).json \
	  --write build/opensstore/$(TOP)_routed.json \
	  --log build/opensstore/nextpnr.log --timing-allow-fail \
	  $(OPENSSTORE_NEXTPNR_FLAGS)
	$(SHORTSHIFT_PYTHON_BIN) $(OPENSSTORE_FASM2FRAMES_BIN) \
	  --part $(PART) --db-root $(OPENSSTORE_PRJXRAY_DB)/$(PRJXRAY_FAMILY) \
	  build/opensstore/$(TOP).fasm > build/opensstore/$(TOP).frames
	$(OPENSSTORE_FRAMES2BIT_BIN) \
	  --part-file $(OPENSSTORE_PRJXRAY_DB)/$(PRJXRAY_FAMILY)/$(PART)/part.yaml \
	  --part-name $(PART) --frm-file build/opensstore/$(TOP).frames \
	  --output-file build/opensstore/$(TOP).bit
	@$(SHORTSHIFT_PYTHON_BIN) -c "import time; print(round(time.time()-float(open('$(BUILD)/opensstore/.start_time').read()),1))" \
	    > $(BUILD)/opensstore/runtime.txt
else
opensstore:
	@echo "opensstore: select the binary/source launcher, or use the explicit opensstore-docker developer target" >&2
	@exit 2
endif

# Fully Docker build — no local tools needed (the mono flow the launcher drives).
opensstore-docker: $(EXTRA_DEPS) | $(BUILD)/opensstore
	@test "$(SHORTSHIFT_ARBITRATED)" = "1" || { \
	  echo "opensstore (mono) is shortshift-driven: use \`shortshift build --toolchain opensstore --flow mono\`" >&2; exit 2; }
	@date +%s > $(BUILD)/opensstore/.start_time
	docker run --rm --entrypoint /bin/sh \
	  -u $(shell id -u):$(shell id -g) -e HOME=/tmp \
	  -v $(OPENSSTORE_DOCKER_ROOT):/repo -w $(OPENSSTORE_DOCKER_WORKDIR) \
	  -v $(BUILD)/opensstore:$(OPENSSTORE_DOCKER_WORKDIR)/build/opensstore \
	  $(OPENSSTORE_IMAGE) \
	  -c '\
	    yosys -p "$(call OPENSSTORE_SLANG_READ,/usr/local/share/yosys)" $(OPENSSTORE_YOSYS_PRE_P) \
	           -p "synth_xilinx -flatten -family xc7 $(YOSYS_EXTRA_FLAGS) -top $(TOP)" \
	           -o build/opensstore/$(TOP).json && \
	    nextpnr-xilinx --chipdb /opt/chipdb/$(CHIPDB_DEVICE).bin \
	           --xdc $(XDC) --json build/opensstore/$(TOP).json \
	           --write build/opensstore/$(TOP)_routed.json \
	           --fasm build/opensstore/$(TOP).fasm $(OPENSSTORE_NEXTPNR_FLAGS) && \
	    fasm2frames --part $(PART) --db-root /usr/share/nextpnr-xilinx/external/prjxray-db/$(PRJXRAY_FAMILY) \
	           build/opensstore/$(TOP).fasm > build/opensstore/$(TOP).frames && \
	    xc7frames2bit --part-file /usr/share/nextpnr-xilinx/external/prjxray-db/$(PRJXRAY_FAMILY)/$(PART)/part.yaml \
	           --part-name $(PART) --frm-file build/opensstore/$(TOP).frames \
	           --output-file build/opensstore/$(TOP).bit'
	@$(SHORTSHIFT_PYTHON_BIN) -c "import time; print(round(time.time()-float(open('$(BUILD)/opensstore/.start_time').read()),1))" \
	    > $(BUILD)/opensstore/runtime.txt

# ── mono-fp: monolithic P&R with the authored floorplan applied.
# One yosys run whose ABC-island structure mirrors the placement scope (mono_fp_synth.py
# emits the script from the plan), then ONE nextpnr with pre_place_mono.py constraining
# gen cells to the floorplan (union | per-gen). Glue rides the shared confine_rest knob
# (SPLIT_BIND_CONFINE_REST env, outside | interspersed; default interspersed).
# yosys + bitgen run in the pinned image; nextpnr runs beside make (the hook needs the
# fork's python bindings — same binary the gen builds use).
MONOFP_SCOPE ?=
SPLIT_BIND_CONFINE_REST ?= interspersed
export SPLIT_BIND_CONFINE_REST
MONOFP_BUILD := build/opensstore-mono-fp
# yosys + bitgen: `docker run` the pinned image from a host checkout, or run directly when
# make itself already runs inside the image (SHORTSHIFT_DISTRIBUTION_BACKEND=binary).
ifneq ($(filter binary source,$(SHORTSHIFT_DISTRIBUTION_BACKEND)),)
MONOFP_IMAGE_SH = /bin/sh -c
else
MONOFP_IMAGE_SH = docker run --rm --entrypoint /bin/sh \
	  -u $(shell id -u):$(shell id -g) -e HOME=/tmp \
	  -v $(OPENSSTORE_DOCKER_ROOT):/repo -w $(OPENSSTORE_DOCKER_WORKDIR) \
	  -v $(BUILD)/opensstore-mono-fp:$(OPENSSTORE_DOCKER_WORKDIR)/$(MONOFP_BUILD) \
	  $(OPENSSTORE_IMAGE) -c
endif

.PHONY: opensstore-mono-fp
opensstore-mono-fp: $(EXTRA_DEPS) | $(BUILD)/opensstore-mono-fp
	@test "$(SHORTSHIFT_ARBITRATED)" = "1" || { \
	  echo "opensstore (mono-fp) is shortshift-driven: use \`shortshift build --toolchain opensstore --flow mono-fp\`" >&2; exit 2; }
	@test -n "$(MONOFP_SCOPE)" || { echo "opensstore-mono-fp: MONOFP_SCOPE is required (union | per-gen)" >&2; exit 2; }
	@test -n "$(FRONTEND_PLAN_JSON)" || { echo "opensstore-mono-fp: FRONTEND_PLAN_JSON is required (mono-fp derives gens from the plan)" >&2; exit 2; }
	@date +%s > $(BUILD)/opensstore-mono-fp/.start_time
	$(SHORTSHIFT_PYTHON_BIN) $(OPENSSTORE_SPLIT_DIR)/mono/mono_fp_synth.py \
	  --plan $(FRONTEND_PLAN_JSON) --scope $(MONOFP_SCOPE) --top $(TOP) \
	  --share /usr/local/share/yosys --build-dir $(MONOFP_BUILD) \
	  --sources $(DESIGN_SOURCES) --yosys-extra "$(YOSYS_EXTRA_FLAGS)" \
	  -o $(BUILD)/opensstore-mono-fp/synth.ys
	$(MONOFP_IMAGE_SH) 'yosys -s $(MONOFP_BUILD)/synth.ys -l $(MONOFP_BUILD)/yosys.log'
	SPLIT_MONOFP_SCOPE=$(MONOFP_SCOPE) \
	  SPLIT_MONOFP_BUILD_DIR=$(MONOFP_BUILD) \
	  FRONTEND_PLAN_JSON=$(FRONTEND_PLAN_JSON) \
	  $(if $(FLOORPLAN_JSON),SPLIT_FLOORPLAN_JSON=$(FLOORPLAN_JSON)) \
	  $(if $(SHORTSHIFT_PYTHONHOME),PYTHONHOME=$(SHORTSHIFT_PYTHONHOME)) \
	  $(OPENSSTORE_NEXTPNR_BIN) \
	  $(call opensstore_pnr_io,$(XDC),$(MONOFP_BUILD)/$(TOP).fasm) \
	  --json $(MONOFP_BUILD)/$(TOP).json \
	  --pre-place $(OPENSSTORE_SPLIT_DIR)/mono/pre_place_mono.py \
	  --write $(MONOFP_BUILD)/$(TOP)_routed.json \
	  --log $(MONOFP_BUILD)/nextpnr.log --timing-allow-fail \
	  $(OPENSSTORE_NEXTPNR_FLAGS)
	@# Gate: router2-unbound arcs "handled" by the router1 tail have shipped
	@# bitstreams whose FF-bypass site routing is dead on silicon while the
	@# fasm2bels reconstruction patches the gap and sims clean. Until the fork
	@# encodes that class faithfully, a mono-fp build with
	@# unbound arcs REFUSES to produce a bitstream — an honest failure, not a lie.
	@if grep -q "unbound arc" $(MONOFP_BUILD)/nextpnr.log; then \
	  echo "opensstore-mono-fp: REFUSING bitgen — router2 left unbound arc(s) (see \
	$(MONOFP_BUILD)/nextpnr.log); this class ships silicon-dead FF-bypass routing" >&2; \
	  grep "unbound arc" $(MONOFP_BUILD)/nextpnr.log | head -3 >&2; exit 2; fi
	$(MONOFP_IMAGE_SH) 'fasm2frames --part $(PART) --db-root $(OPENSSTORE_IMAGE_PRJXRAY_DB)/$(PRJXRAY_FAMILY) \
	        $(MONOFP_BUILD)/$(TOP).fasm > $(MONOFP_BUILD)/$(TOP).frames && \
	      xc7frames2bit --part-file $(OPENSSTORE_IMAGE_PRJXRAY_DB)/$(PRJXRAY_FAMILY)/$(PART)/part.yaml \
	        --part-name $(PART) --frm-file $(MONOFP_BUILD)/$(TOP).frames \
	        --output-file $(MONOFP_BUILD)/$(TOP).bit'
	@$(SHORTSHIFT_PYTHON_BIN) -c "import time; print(round(time.time()-float(open('$(BUILD)/opensstore-mono-fp/.start_time').read()),1))" \
	    > $(BUILD)/opensstore-mono-fp/runtime.txt
	@D="out/default/mono-fp-$(MONOFP_SCOPE)-$$SPLIT_BIND_CONFINE_REST"; mkdir -p "$$D"; \
	 for f in $(TOP).bit $(TOP).fasm runtime.txt monofp_preplace.json; do \
	   cp -f "$(BUILD)/opensstore-mono-fp/$$f" "$$D/" 2>/dev/null || true; done; \
	 echo "[export] mono-fp-$(MONOFP_SCOPE)-$$SPLIT_BIND_CONFINE_REST -> $$D"

# Remote HIL for mono-fp, as in module_gen.mk's test-opensstore-bind (build host != board
# host; never flash through usbip). Local fallback when SHORTSHIFT_BOARD_HOST is unset;
# it must not ignore the host and test the build host's unrelated ttyACM0.
SHORTSHIFT_BOARD_HOST ?=
SHORTSHIFT_BOARD_REPO ?= .shortshift
SHORTSHIFT_BOARD_PYTHON_BIN ?= python3

.PHONY: test-opensstore-mono-fp
test-opensstore-mono-fp: $(BUILD)/opensstore-mono-fp/$(TOP).bit
	@if [ -n "$(SHORTSHIFT_BOARD_HOST)" ]; then \
	  BIT=$(BUILD)/opensstore-mono-fp/$(TOP).bit; \
	  SHA=$$(sha256sum $$BIT | cut -d' ' -f1); \
	  echo "[remote-hil] scp $$BIT -> $(SHORTSHIFT_BOARD_HOST):/tmp/$(EXAMPLE)_monofp.bit (sha256 $$SHA)"; \
	  scp -q $$BIT "$(SHORTSHIFT_BOARD_HOST):/tmp/$(EXAMPLE)_monofp.bit"; \
	  ssh "$(SHORTSHIFT_BOARD_HOST)" \
	    "cd \$$HOME/$(SHORTSHIFT_BOARD_REPO)/examples/$(EXAMPLE) && \
	     sha256sum /tmp/$(EXAMPLE)_monofp.bit && \
	     PYTHONPATH=../../tools/mega-tester $(SHORTSHIFT_BOARD_PYTHON_BIN) test.py --bitstream /tmp/$(EXAMPLE)_monofp.bit"; \
	else \
	  $(SHORTSHIFT_PYTHON_BIN) test.py --bitstream $(BUILD)/opensstore-mono-fp/$(TOP).bit; \
	fi

# ── HIL test ──
.PHONY: test-opensstore
test-opensstore: $(BUILD)/opensstore/$(TOP).bit
	$(SHORTSHIFT_PYTHON_BIN) test.py --bitstream $<
