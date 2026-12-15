"""splice_gen.py and replay_gen.py: the himbaechel bind's netlist and replay files (path B)."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bind"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import replay_gen  # noqa: E402
import splice_gen  # noqa: E402

PLAN = {"partitions": [{
    "partition_id": "g", "instance_path": "u_g", "wrapper_top": "g_wrapper",
    "expected_ports": [
        {"name": "clk", "role": "clock"}, {"name": "rst", "role": "reset"},
        {"name": "q", "role": "launch"}, {"name": "ready", "role": "capture"},
    ],
}]}


def cell(t, conns, dirs):
    return {"type": t, "connections": conns, "port_directions": dirs, "attributes": {}}


def wrapper():
    # clk pad 2 -> BUFG -> 10; rst pad 3 -> IBUF -> 11; q (launch) = 20 from ff_q;
    # ready (capture) = 21, driven by the stimulus ff_stim, read by ff_q.
    return {"modules": {"g_wrapper": {
        "attributes": {"top": "00000000000000000000000000000001"},
        "ports": {"clk": {"direction": "input", "bits": [2]},
                  "rst": {"direction": "input", "bits": [3]}},
        "cells": {
            "bufg": cell("BUFG", {"I": [2], "O": [10]}, {"I": "input", "O": "output"}),
            "ibuf": cell("IBUF", {"I": [3], "O": [11]}, {"I": "input", "O": "output"}),
            "ff_q": cell("FDRE", {"C": [10], "R": [11], "D": [21], "CE": ["1"], "Q": [20]},
                         {"C": "input", "R": "input", "D": "input", "CE": "input", "Q": "output"}),
            "ff_stim": cell("FDRE", {"C": [10], "R": ["0"], "D": [22], "CE": ["1"], "Q": [21]},
                            {"C": "input", "R": "input", "D": "input", "CE": "input", "Q": "output"}),
            "inv": cell("LUT1", {"I0": [21], "O": [22]}, {"I0": "input", "O": "output"}),
            "inner": cell("LUT1", {"I0": [20], "O": [23]}, {"I0": "input", "O": "output"}),
            "ff_in": cell("FDRE", {"C": [10], "R": ["0"], "D": [23], "CE": ["1"], "Q": [24]},
                          {"C": "input", "R": "input", "D": "input", "CE": "input", "Q": "output"}),
            "use_in": cell("LUT1", {"I0": [24], "O": [20]}, {"I0": "input", "O": "output"}),
        },
        "netnames": {"q": {"bits": [20]}, "ready": {"bits": [21]}, "mid": {"bits": [23]},
                     "clk": {"bits": [2]}, "rst": {"bits": [3]}},
    }}}


def glue():
    return {"modules": {
        "g_wrapper": {"attributes": {"blackbox": "1"}, "ports": {}, "cells": {}, "netnames": {}},
        "top": {"attributes": {"top": "1"}, "ports": {},
                "cells": {"u_g": {"type": "g_wrapper", "connections": {
                    "clk": [5], "rst": [6], "q": [7], "ready_i": [8]}},
                    "sink": cell("LUT1", {"I0": [7], "O": [8]}, {"I0": "input", "O": "output"})},
                "netnames": {"gclk": {"bits": [5]}, "q_glue": {"bits": [7]}}},
    }}


def test_splice_joins_ports_prefixes_cells_and_prunes_the_stimulus():
    out, report = splice_gen.splice(glue(), "top", [("g", "u_g", "g_wrapper", wrapper())], PLAN)
    t = out["modules"]["top"]
    assert "g_wrapper" not in out["modules"]          # the blackbox is gone
    assert "u_g" not in t["cells"]
    names = set(t["cells"])
    assert {"u_g.ff_q", "u_g.inner", "u_g.ff_in", "u_g.use_in", "sink"} <= names
    # stripped IO / clock buffers and the stimulus cone (ff_stim, inv)
    assert not names & {"u_g.bufg", "u_g.ibuf", "u_g.ff_stim", "u_g.inv"}
    ff = t["cells"]["u_g.ff_q"]["connections"]
    assert ff["C"] == [5] and ff["R"] == [6] and ff["D"] == [8]   # clk, rst, ready_i
    # launch net q is the glue's net 7, under the glue's name only
    assert t["cells"]["u_g.use_in"]["connections"]["O"] == [7]
    assert "u_g.q" not in t["netnames"]
    # an internal net keeps its (prefixed) name on a fresh bit
    mid = t["netnames"]["u_g.mid"]["bits"][0]
    assert mid not in (5, 6, 7, 8) and t["cells"]["u_g.inner"]["connections"]["O"] == [mid]
    assert report[0]["pruned"] == 2


def routed():
    def rc(t, conns, dirs, bel=None):
        c = cell(t, conns, dirs)
        if bel:
            c["attributes"]["NEXTPNR_BEL"] = bel
        return c
    return {"modules": {"g_wrapper": {
        "attributes": {"top": "1"},
        "cells": {
            "ff_q": rc("SLICE_FFX", {"D": [30], "Q": [31], "CK": [40]},
                       {"D": "input", "Q": "output", "CK": "input"}, "SLICE_X1Y1/AFF"),
            "inner": rc("SLICE_LUTX", {"A1": [31], "O6": [32]}, {"A1": "input", "O6": "output"},
                        "SLICE_X1Y1/A6LUT"),
            # a packer feed-through named after a net: addressed through its netlist load
            "mid$LUT$ff_in$D": rc("SLICE_LUTX", {"A1": [32], "O6": [33]},
                                  {"A1": "input", "O6": "output"}, "SLICE_X1Y1/B6LUT"),
            "ff_in": rc("SLICE_FFX", {"D": [33], "CK": [40]}, {"D": "input", "CK": "input"},
                        "SLICE_X1Y1/BFF"),
            "carry$PACKED_CARRY4$": rc("CARRY4", {"S0": [31]}, {"S0": "input"}, "SLICE_X1Y1/CARRY4"),
            "bufg": rc("BUFGCTRL", {"O": [40]}, {"O": "output"}, None),
        },
        "netnames": {
            "q": {"bits": [31], "attributes": {"ROUTING": "r_q"}},
            "mid": {"bits": [32], "attributes": {"ROUTING": "r_mid"}},
            "mid$LUT$ff_in$D$O": {"bits": [33], "attributes": {"ROUTING": "r_ft"}},
            "clk": {"bits": [40], "attributes": {"ROUTING": "r_clk"}},
        },
    }}}


def test_replay_prefixes_netlist_names_and_addresses_packer_cells():
    netlist = {"modules": {"g_wrapper": {"attributes": {"top": "1"},
               "cells": {"ff_q": {}, "inner": {}, "ff_in": {}, "carry": {}},
               "netnames": {"q": {}, "mid": {}}}}}
    placed, routes, skipped, unaddressed = replay_gen.replay(routed(), "u_g.", netlist)
    placed = dict(placed)
    assert placed["u_g.ff_q"] == "SLICE_X1Y1/AFF"
    assert placed["u_g.carry$PACKED_CARRY4$"] == "SLICE_X1Y1/CARRY4"   # named after a cell
    assert placed["@u_g.ff_in/D"] == "SLICE_X1Y1/B6LUT"                  # named after a net
    routes = dict(routes)
    assert routes["u_g.q"] == "r_q" and routes["u_g.mid"] == "r_mid"
    assert routes["@u_g.ff_in/D"] == "r_ft"                              # packer-made net
    assert "u_g.clk" not in routes and skipped >= 1                      # a clock-buffer pin
    assert unaddressed == 0
