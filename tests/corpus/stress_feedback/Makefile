FRONTEND_PLAN_JSON:=split_flow.json
EXAMPLE:=stress_feedback
TOP:=stress_feedback_top
DESIGN_SOURCES:=stress_feedback_top.sv ring_node.sv
XDC:=../basys3.gen_hub.xdc
EXTRA_DEPS:=split_flow.json floorplans/auto.json

include ../../../examples/shortshift.mk
split_flow.json floorplans/auto.json &: ../stress_plan.py
	$(SHORTSHIFT_PYTHON_BIN) ../stress_plan.py feedback
sim:
	iverilog -g2012 -DSTRESS_CHECK_COUNT="28'd2000" -o /tmp/stress_feedback_sim $(DESIGN_SOURCES) tb.sv
	vvp /tmp/stress_feedback_sim
.PHONY: sim
