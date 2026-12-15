# gen_pipeline — one N-parameterized linear split pipeline (authored floorplans: N=2,3).
N ?= 3
CONFIG := n$(N)

EXAMPLE            := gen_pipeline
TOP                := gen_pipeline_top
FRONTEND_PLAN_JSON := split_flow.$(CONFIG).json
DESIGN_SOURCES     := gen_pipeline_top.sv pipeline_head.v pipeline_relay.v pipeline_tail.v
XDC                := basys3.xdc
EXTRA_DEPS         := gen_pipeline_config.svh $(FRONTEND_PLAN_JSON) floorplans/auto-$(CONFIG).json gen_pipeline_config.json

SIM_TOP     := tb_gen_pipeline
SIM_SOURCES := tb_gen_pipeline.v $(DESIGN_SOURCES)
SIM_FLAGS   := -I. -DGEN_PIPELINE_CHECK_COUNT="28'd2000"
SIM_DEPS    := gen_pipeline_config.svh

include ../shortshift.mk

.PHONY: force-config
force-config:
	@printf '%s\n' '$(CONFIG)' > .config_stamp.tmp; \
	 cmp -s .config_stamp.tmp .config_stamp 2>/dev/null || mv .config_stamp.tmp .config_stamp; \
	 rm -f .config_stamp.tmp
.config_stamp: force-config ;

gen_pipeline_config.svh split_flow.$(CONFIG).json floorplans/auto-$(CONFIG).json gen_pipeline_config.json &: \
    gen_pipeline.py pipeline_head.v pipeline_relay.v pipeline_tail.v .config_stamp
	$(SHORTSHIFT_PYTHON_BIN) gen_pipeline.py --n $(N)
