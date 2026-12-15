# bind_of_binds — probe: hierarchical bind (bind-of-binds).
#
# The `super` partition is NOT built from RTL (two_gen_super.v is a frontend-
# elaboration stub): its obit is packaged from the gen_pipeline N=2 BIND RESULT.
# So the plain `make opensstore-bind` gen-resolution path does not apply here —
# use the probe target below, which:
#   1. builds the INNER bind (examples/gen_pipeline N=2) with the routing-dump knob,
#   2. packages it as build/opensstore-super/super.obit (pack_bind_obit.py),
#   3. builds the fresh genC obit through the normal gen flow,
#   4. runs the live sstore bind pipeline directly (the obits are its only gen-side inputs).

FRONTEND_PLAN_JSON := split_flow.json

EXAMPLE        := bind_of_binds
TOP            := bind_of_binds_top
DESIGN_SOURCES := bind_of_binds_top.v two_gen_super.v genC.v
XDC            := basys3.xdc

INNER_DIR  := ../../../examples/gen_pipeline
INNER_BIND := $(INNER_DIR)/build/opensstore-bind

include ../../../examples/shortshift.mk

.PHONY: opensstore-bind-of-binds inner-bind super-obit
opensstore-bind-of-binds: frontend-plan super-obit opensstore-genC
	FRONTEND_PLAN_JSON=$(FRONTEND_PLAN_JSON) $(SSTORE_LEGACY_EXEC_ENV) \
	  $(SSTORE_CMD) bind --plan $(FRONTEND_PLAN_JSON)

# Inner bind with the SAME-RUN routing sidecar (SPLIT_BIND_DUMP_STATE) that
# pack_bind_obit needs. The inner example's own opensstore-bind target handles gen
# resolution/caching; the env knob rides through make into the bind.
inner-bind:
	SPLIT_BIND_DUMP_STATE=build/opensstore-bind/bind_state.json \
	  $(MAKE) -C $(INNER_DIR) opensstore-bind N=2

super-obit: inner-bind
	$(SHORTSHIFT_PYTHON_BIN) $(SPLIT_BIND_DIR)/pack_bind_obit.py \
	  --inner-bind-dir $(INNER_BIND) \
	  --plan $(FRONTEND_PLAN_JSON) \
	  --partition super \
	  --out build/opensstore-super/super.obit
