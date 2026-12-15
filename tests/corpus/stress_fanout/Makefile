FRONTEND_PLAN_JSON := split_flow.json
EXAMPLE := stress_fanout
TOP := stress_fanout_top
DESIGN_SOURCES := stress_fanout_top.sv fanout_source.sv fanout_sink.sv
XDC := ../basys3.gen_hub.xdc
EXTRA_DEPS := split_flow.json floorplans/auto.json

include ../../../examples/shortshift.mk
split_flow.json floorplans/auto.json &: ../stress_plan.py
	$(SHORTSHIFT_PYTHON_BIN) ../stress_plan.py fanout
sim:
	iverilog -g2012 -DSTRESS_CHECK_COUNT="28'd2000" -o /tmp/stress_fanout_sim $(DESIGN_SOURCES) tb.sv
	vvp /tmp/stress_fanout_sim
.PHONY: sim
