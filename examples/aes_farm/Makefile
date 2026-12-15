# aes_farm — one parameterized AES-128 split design.
#
#   make bind                 # the plan shortshift.toml declares (N=2)
#   make sim                  # iverilog testbench (tb_aes_farm.v)
#   make split_flow.n4.json N=4   # regenerate for another N, then point [design] plan at it
#
# Authored sweep floorplans are retained under floorplans/n1 and floorplans/n2.
N ?= 2
CONFIG := n$(N)

EXAMPLE            := aes_farm
TOP                := aes_farm_top
FRONTEND_PLAN_JSON := split_flow.$(CONFIG).json
DESIGN_SOURCES     := aes_farm_top.sv aes_core_gen.v
XDC                := basys3.xdc
EXTRA_DEPS         := aes_farm_config.svh $(FRONTEND_PLAN_JSON) floorplans/auto-$(CONFIG).json aes_farm_config.json

SIM_TOP     := tb_aes_farm
SIM_SOURCES := aes_farm_top.sv aes_core_gen.v tb_aes_farm.v
SIM_FLAGS   := -I.
SIM_DEPS    := aes_farm_config.svh

include ../shortshift.mk

.PHONY: force-config
force-config:
	@printf '%s\n' '$(CONFIG)' > .config_stamp.tmp; \
	 cmp -s .config_stamp.tmp .config_stamp 2>/dev/null || mv .config_stamp.tmp .config_stamp; \
	 rm -f .config_stamp.tmp

.config_stamp: force-config ;
aes_farm_config.svh split_flow.$(CONFIG).json floorplans/auto-$(CONFIG).json aes_farm_config.json &: \
    aes_farm_gen.py aes_core_gen.v .config_stamp
	$(SHORTSHIFT_PYTHON_BIN) aes_farm_gen.py --n $(N)
