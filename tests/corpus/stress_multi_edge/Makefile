FRONTEND_PLAN_JSON:=split_flow.json
EXAMPLE:=stress_multi_edge
TOP:=stress_multi_edge_top
DESIGN_SOURCES:=stress_multi_edge_top.sv mesh_node.sv
XDC:=../basys3.gen_hub.xdc
EXTRA_DEPS:=split_flow.json floorplans/auto.json

include ../../../examples/shortshift.mk
split_flow.json floorplans/auto.json &: ../stress_plan.py
	$(SHORTSHIFT_PYTHON_BIN) ../stress_plan.py multi-edge
sim:
	iverilog -g2012 -DSTRESS_CHECK_COUNT="28'd2000" -o /tmp/stress_multi_edge_sim $(DESIGN_SOURCES) tb.sv
	vvp /tmp/stress_multi_edge_sim
.PHONY: sim
