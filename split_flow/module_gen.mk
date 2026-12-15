# module_gen.mk — the opensstore SPLIT flow (gens + bind). Self-contained: the shortshift
# launcher invokes it via `make -f` with the design vars from shortshift.toml [design], and
# the recipes hard-require SSTORE_RUNTIME_CONFIG (the launcher's execution contract).
# Expert mode: drive `sstore` directly with handcrafted inputs.
#
# make is a thin shim over `sstore`. The frontend is an exact-key store Action (`sstore
# frontend`, keyed on {plan bytes, design-source closure, TOP, yosys image id}) that
# materializes its results into build/. A gen build's product is genX.obit, the
# content-addressed ".o" the bind links.

SPLIT_DIR := $(patsubst %/,%,$(dir $(lastword $(MAKEFILE_LIST))))
# Sub-makes inherit -j and command-line VARS through MAKEFLAGS but NOT -f — without this,
# the gen fan-out below would re-read whatever Makefile sits in the example dir.
THIS_MK := $(abspath $(lastword $(MAKEFILE_LIST)))
# The store engine (frontend, gen resolver, gen pipeline, bind). SSTORE_BIN in the
# environment overrides. The checkout is one cargo workspace, so it builds to the
# workspace root's target/.
OPENSSTORE_DIR := $(abspath $(SPLIT_DIR)/..)
SSTORE_BIN ?= $(OPENSSTORE_DIR)/target/debug/sstore
# Reuse the launcher-written contract when present: `shortshift build` writes
# build/runtime.toml, and a later raw `make test-opensstore-bind` picks it up. No file,
# no build. The contract is per-flow and build/ is wipeable scratch: another flow's
# `ss build` (e.g. --flow mono) wipes it, so run `ss build --toolchain opensstore
# --flow bind` first, THEN `make test-opensstore-bind`.
SSTORE_RUNTIME_CONFIG ?= $(wildcard build/runtime.toml)
SSTORE_CMD = $(SSTORE_BIN) --runtime-config $(SSTORE_RUNTIME_CONFIG)
define REQUIRE_RUNTIME_CONFIG
@test -n "$(SSTORE_RUNTIME_CONFIG)" || { \
  echo "opensstore is shortshift-driven (no build/runtime.toml here): run \`shortshift build --toolchain opensstore [--flow bind|gens|mono]\` first" >&2; \
  echo "  (expert mode: drive \`sstore --runtime-config ...\` directly)" >&2; exit 2; }
endef

# Defaults when the launcher passes none.
PART ?= xc7a50tcpg236-1
BUILD ?= $(CURDIR)/build
EXTRA_DEPS ?=
SHORTSHIFT_PYTHON_BIN ?= python3
SHORTSHIFT_ROOT ?= $(abspath $(SPLIT_DIR)/../../..)
export PYTHONPATH := $(SHORTSHIFT_ROOT)/tools/mega-tester:$(PYTHONPATH)

FRONTEND_PLAN_JSON ?= split_flow.json

# ── Plan-derived make vars ──
# The plan is the single source of truth; `sstore` reads it directly. make needs a few
# fields only for the non-split flows, the `--floorplan` arg, and the export variant.
# `_plan_get` reads one field (a list joins on spaces). Kept LAZY (`?=`, recursively
# expanded) so a REGENERATED plan (cpu_farm's gen_farm) is read at recipe time, never at
# parse time, and an example's own setting or a command-line override still wins.
_plan_get = $(shell $(SHORTSHIFT_PYTHON_BIN) -c 'import json,sys; d=json.load(open("$(FRONTEND_PLAN_JSON)")); v=d.get(sys.argv[1]); print(" ".join(v) if isinstance(v,list) else (v or ""))' $(1))
TOP            ?= $(call _plan_get,top)
DESIGN_SOURCES ?= $(call _plan_get,design_sources)
XDC            ?= $(call _plan_get,xdc)
# PART comes from the launcher ([design] part) or the default above; `sstore bind --part`
# refuses a plan whose `part` names a different device.
# The plan's floorplan_json pointer is PLAN-DIR-relative (as in module_gen_frontend.py:
# a generated plan in build/ names its sibling build/floorplan.json). An explicit
# FLOORPLAN_JSON override is a plain cwd/absolute path. Empty stays empty (inline floorplan).
_plan_floorplan = $(call _plan_get,floorplan_json)
FLOORPLAN_JSON ?= $(if $(_plan_floorplan),$(abspath $(dir $(FRONTEND_PLAN_JSON))$(_plan_floorplan)))

# Gens are independent P&R jobs; build them concurrently. GEN_JOBS=0 means "auto" — `sstore
# resolve` reads it as one job per miss; the recipe-time sub-makes below expand it to the
# partition count. Override to cap (e.g. GEN_JOBS=4).
GEN_JOBS ?= 0

.PHONY: frontend-plan frontend-check opensstore-gens opensstore-obits opensstore-bind test-opensstore-bind

# ── Bind pass ──
# Imports each frozen gen's placement (and optionally routing) and routes the merged design in
# ONE coherent nextpnr pass with real STA. Depends only on the gen obits.
#   make opensstore-bind                          placement lock + gen signal-routing reuse
#                                                (routing reuse is the DEFAULT)
#   SPLIT_BIND_REUSE_ROUTING=0 make opensstore-bind   placement-only, route from scratch
#                                                (diagnostic baseline / dataset axis)
# Output: build/opensstore-bind/bind.bit ; stats: build/opensstore-bind/bind_stats.json
# $(EXTRA_DEPS): example-declared prerequisites (generated sources, firmware .mem images,
# config regeneration). They MUST complete BEFORE any sstore call that hashes sources:
# a missing firmware .mem makes yosys synthesize BRAM without its init, and the gens
# silently diverge. frontend-plan carries $(EXTRA_DEPS) too, so `sstore frontend` (which
# hashes the source closure incl. $readmem firmware) never sees a stale tree.
opensstore-bind: frontend-plan $(EXTRA_DEPS)
	@if [ ! -x "$(SSTORE_BIN)" ]; then \
	  echo "[module_gen.mk] ERROR: sstore not built at $(SSTORE_BIN)."; \
	  echo "  build it:   cargo build --release --manifest-path $(SPLIT_DIR)/store/Cargo.toml"; \
	  exit 1; \
	fi
	@# Resolve each gen from the content-addressed store (<example>/.sstore):
	@# HITs are integrity-verified and materialized, MISSes built through the gen pipeline
	@# (bounded-parallel) and published; the selection record lands in
	@# build/sstore_selections.json (bind_stats ingests it). SPLIT_NO_GEN_CACHE=1 bypasses
	@# resolution entirely (plain pipeline build of every gen; the selections drop is removed so
	@# bind_stats never ingests a stale record).
	@#
	@# The glue HOIST: the glue-synth Action's only input is the frontend
	@# elaboration (glue_source.json = a byte copy of build/module_gen_frontend.glue.json), so
	@# `sstore glue` runs in the BACKGROUND beside gen resolution — cold critical path =
	@# max(gen P&R, glue synth), not their sum; the bind below HITs the pre-populated Action.
	@# Its log replays after the gens (readable output); BOTH must pass.
	@mkdir -p $(BUILD); \
	$(SSTORE_CMD) glue --plan $(FRONTEND_PLAN_JSON) > $(BUILD)/glue_hoist.log 2>&1 & \
	glue_pid=$$!; \
	if [ -n "$(SPLIT_NO_GEN_CACHE)" ]; then \
	  echo "[module_gen.mk] SPLIT_NO_GEN_CACHE=1 -> build-all (no resolution; pipeline per gen)"; \
	  rm -f $(BUILD)/sstore_selections.json; \
	  $(MAKE) opensstore-gens; gens_rc=$$?; \
	else \
	  SPLIT_GEN_SYNTH_FLAGS='$(SPLIT_GEN_SYNTH_FLAGS)' \
	  SPLIT_GEN_RESERVE_CORRIDOR='$(SPLIT_GEN_RESERVE_CORRIDOR)' \
	  $(SSTORE_CMD) resolve \
	    --plan $(FRONTEND_PLAN_JSON) --floorplan $(FLOORPLAN_JSON) --part $(PART) \
	    $(if $(GEN_SEED),--seed $(GEN_SEED),) \
	    --build-dir-template 'build/opensstore-{partition_id}' \
	    --build-misses --jobs $(GEN_JOBS) \
	    --selections-out $(BUILD)/sstore_selections.json; gens_rc=$$?; \
	fi; \
	wait $$glue_pid; glue_rc=$$?; \
	sed 's/^/[glue-hoist] /' $(BUILD)/glue_hoist.log; \
	if [ $$gens_rc -ne 0 ]; then exit $$gens_rc; fi; \
	if [ $$glue_rc -ne 0 ]; then \
	  echo "[module_gen.mk] ERROR: hoisted glue synth failed (rc=$$glue_rc; log above)"; \
	  exit $$glue_rc; \
	fi
	@# The bind pass (`sstore bind`): one coherent nextpnr solve over the
	@# combined netlist, published as a keyed package. The runtime config selects native
	@# nextpnr or the container fallback.
	FRONTEND_PLAN_JSON=$(FRONTEND_PLAN_JSON) \
	$(SSTORE_CMD) bind --plan $(FRONTEND_PLAN_JSON) --part $(PART)
	@# Deliverables export: build/** is wipeable scratch; out/<variant>/<mode>/ keeps the
	@# bitstream, FASM, stats and route report across a build wipe.
	@V="$(if $(FLOORPLAN_JSON),$(basename $(notdir $(FLOORPLAN_JSON))),default)"; \
	 case "$$V" in floorplan) V=default;; esac; \
	 M=reuse; case "$${SPLIT_BIND_REUSE_ROUTING-1}" in ""|0) M=placement;; esac; \
	 case "$${SPLIT_BIND_FUZZY_HOPS:-}" in ""|0) ;; *) M=reuse-fuzzy;; esac; \
	 D="out/$$V/$$M"; mkdir -p "$$D"; \
	 for f in bind.fasm bind.bit bind_stats.json bind_top.v bind_route.out; do \
	   cp -f "$(BUILD)/opensstore-bind/$$f" "$$D/" 2>/dev/null || true; done; \
	 echo "[export] $$V/$$M -> $$D"

# Remote HIL: when SHORTSHIFT_BOARD_HOST is set, build HERE but flash + mega-test on the
# machine the board is physically plugged into — scp the .bit over and run that repo's
# test.py there. NEVER flash through a usbip-forwarded programmer: pushing a whole
# bitstream over the tunneled virtual USB takes minutes (vs seconds locally).
# `?=` only sets a variable if it isn't already set, so the environment can override both.
SHORTSHIFT_BOARD_HOST ?=
# board-host checkout, relative to $HOME there.
SHORTSHIFT_BOARD_REPO ?= .shortshift
# board-host python for test.py (needs pyserial). Must not be empty, or the remote
# command degenerates to a bare `test.py`.
SHORTSHIFT_BOARD_PYTHON_BIN ?= python3

test-opensstore-bind: opensstore-bind
	@# `ifneq` is evaluated at parse time; a shell `if` keeps the choice at run time so
	@# `SHORTSHIFT_BOARD_HOST=... make test-opensstore-bind` works without re-parsing.
	@# The observed verdict lands in the flown bind package's hil.json
	@# sidecar (`sstore hil record`, sha-guarded against the run-nonced bind.bit member).
	@# Recording is ADDITIVE and FAIL-OPEN — a missing sstore or unpublished package prints
	@# one line and never changes the test's own exit code; a FAIL verdict is recorded just
	@# like a PASS. The remote-HIL branch records on THIS (build) host with
	@# --board-host = where the board physically was.
	@if [ -n "$(SHORTSHIFT_BOARD_HOST)" ]; then \
	  BIT=build/opensstore-bind/bind.bit; \
	  SHA=$$(sha256sum $$BIT | cut -d' ' -f1); \
	  echo "[remote-hil] scp $$BIT -> $(SHORTSHIFT_BOARD_HOST):/tmp/$(EXAMPLE)_bind.bit (sha256 $$SHA)"; \
	  scp -q $$BIT "$(SHORTSHIFT_BOARD_HOST):/tmp/$(EXAMPLE)_bind.bit"; \
	  if ssh "$(SHORTSHIFT_BOARD_HOST)" \
	    "cd \$$HOME/$(SHORTSHIFT_BOARD_REPO)/examples/$(EXAMPLE) && \
	     sha256sum /tmp/$(EXAMPLE)_bind.bit && \
	     PYTHONPATH=../../tools/mega-tester $(SHORTSHIFT_BOARD_PYTHON_BIN) test.py --bitstream /tmp/$(EXAMPLE)_bind.bit"; \
	  then RC=0; else RC=$$?; fi; \
	  HOSTARG="--board-host $(SHORTSHIFT_BOARD_HOST)"; \
	  TCMD="ssh $(SHORTSHIFT_BOARD_HOST) test.py --bitstream /tmp/$(EXAMPLE)_bind.bit"; \
	else \
	  if $(SHORTSHIFT_PYTHON_BIN) test.py --bitstream build/opensstore-bind/bind.bit; \
	  then RC=0; else RC=$$?; fi; \
	  HOSTARG=""; \
	  TCMD="test.py --bitstream build/opensstore-bind/bind.bit"; \
	fi; \
	if [ $$RC -eq 0 ]; then V=PASS; else V=FAIL; fi; \
	if [ -x "$(SSTORE_BIN)" ]; then \
	  $(SSTORE_CMD) hil record --verdict $$V --bit build/opensstore-bind/bind.bit \
	    --test-cmd "$$TCMD" $$HOSTARG \
	    || echo "[module_gen.mk] hil verdict NOT recorded (fail-open; see error above)"; \
	else \
	  echo "[module_gen.mk] sstore not built — hil verdict NOT recorded (fail-open)"; \
	fi; \
	exit $$RC

# ── Frontend: an exact-key store Action ──
# `sstore frontend` runs container yosys elaboration -> validate -> emit-wrapper per
# partition as ONE keyed Action, materializing build/module_gen_frontend.resolved.json +
# build/opensstore-<pid>/<wrapper>.v (the paths the gen pipeline consumes). $(EXTRA_DEPS)
# must complete BEFORE the frontend hashes the source closure.
frontend-plan: $(EXTRA_DEPS)
	$(REQUIRE_RUNTIME_CONFIG)
	@if [ ! -x "$(SSTORE_BIN)" ]; then \
	  echo "[module_gen.mk] ERROR: sstore not built at $(SSTORE_BIN)."; \
	  echo "  build it:   cargo build --release --manifest-path $(SPLIT_DIR)/store/Cargo.toml"; \
	  exit 1; \
	fi
		$(SSTORE_CMD) frontend --plan $(FRONTEND_PLAN_JSON) \
	    --build-dir-template 'build/opensstore-{partition_id}'

# frontend-check: source files must be SHORTSHIFT-only; the GENERATED wrappers carry the
# BOUNDARY attributes. Partition sources/wrappers are read from the plan at recipe time.
frontend-check: frontend-plan
	@srcs=$$($(SHORTSHIFT_PYTHON_BIN) -c 'import json;d=json.load(open("$(FRONTEND_PLAN_JSON)"));print(" ".join(s for p in d["partitions"] for s in (p.get("source") or "").split()))'); \
	 ! grep -R 'BOUNDARY' $$srcs >/dev/null
	@wraps=$$($(SHORTSHIFT_PYTHON_BIN) -c 'import json;d=json.load(open("$(FRONTEND_PLAN_JSON)"));print(" ".join("build/opensstore-%s/%s.v"%(p["partition_id"],p.get("wrapper_top") or p["partition_id"]+"_wrapper") for p in d["partitions"]))'); \
	 grep -R 'BOUNDARY' $$wraps >/dev/null
	@echo "[module_gen.mk] frontend-check passed: source SHORTSHIFT-only; generated BOUNDARY present"

# ── Per-gen build: a generic pattern shim over `sstore gen` ──
# `opensstore-<pid>` builds ONE gen through the store pipeline (wrapper emit, split-xdc,
# yosys synth, boundary_map, nextpnr + the three hooks, boundary contract, expose, pack), one
# clean-room run per gen; sstore reads the rest from the plan. Explicit targets
# (opensstore-bind/-gens/-obits, opensstore/-docker) override this pattern, so only real
# partition ids reach it. $(EXTRA_DEPS) stays a prerequisite AHEAD of the sstore call.
opensstore-%: frontend-plan $(EXTRA_DEPS)
	@if [ ! -x "$(SSTORE_BIN)" ]; then \
	  echo "[module_gen.mk] ERROR: sstore not built at $(SSTORE_BIN)."; \
	  echo "  build it:   cargo build --release --manifest-path $(SPLIT_DIR)/store/Cargo.toml"; \
	  exit 1; \
	fi
		SPLIT_GEN_SYNTH_FLAGS='$(SPLIT_GEN_SYNTH_FLAGS)' \
	SPLIT_GEN_RESERVE_CORRIDOR='$(SPLIT_GEN_RESERVE_CORRIDOR)' \
	$(SSTORE_CMD) gen \
	    --plan $(FRONTEND_PLAN_JSON) --floorplan $(FLOORPLAN_JSON) --part $(PART) \
	    $(if $(GEN_SEED),--seed $(GEN_SEED),) \
	    --partition $* \
	    --build-dir-template 'build/opensstore-{partition_id}'

# The gen product is the obit; opensstore-gens/opensstore-obits build every gen fresh
# through the pipeline (make -j parallelizes them). The partition list comes from `sstore
# partitions` at RECIPE time (the plan may be gen_farm-regenerated for cpu_farm, so it cannot be
# a parse-time include). A sub-make fans the per-gen pattern targets out with -j.
opensstore-gens opensstore-obits: frontend-plan $(EXTRA_DEPS)
	@if [ ! -x "$(SSTORE_BIN)" ]; then \
	  echo "[module_gen.mk] ERROR: sstore not built at $(SSTORE_BIN)."; \
	  echo "  build it:   cargo build --release --manifest-path $(SPLIT_DIR)/store/Cargo.toml"; \
	  exit 1; \
	fi
	@pids="$$($(SSTORE_CMD) partitions --plan $(FRONTEND_PLAN_JSON))"; \
	 targets=""; for p in $$pids; do targets="$$targets opensstore-$$p"; done; \
	 jobs="$(GEN_JOBS)"; case "$$jobs" in ""|0) jobs=$$(echo $$pids | wc -w);; esac; \
	 echo "[module_gen.mk] building gens ($$pids) with -j$$jobs"; \
	 $(MAKE) -f $(THIS_MK) -j$$jobs $$targets
