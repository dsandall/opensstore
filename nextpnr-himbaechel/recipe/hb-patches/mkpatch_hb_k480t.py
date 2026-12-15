#!/usr/bin/env python3
"""The 480T's nextpnr fixes that openXC7/nextpnr (himbaechel xilinx) still lacks, ported from
designs/ddr3/patches (nextpnr-xilinx) to the himbaechel tree. Idempotent; each anchor must match
once or the script stops. Upstream status per fix: docs/upstream-reconcile.md.

    mkpatch_hb_k480t.py <nextpnr checkout> [MARKER...]   # only these fixes (default: all)

  #1  VREF: internal VREF from the bank's SSTL standard (SSTL15 750 mV, SSTL135 675, SSTL12 600);
      upstream writes V_675_MV for every SSTL bank.                  (was mkpatch_vref.py)
  (#3, MMCM feedback tied to VCC: not needed on himbaechel, see the note at the end.)
  #7  LVDS_25 in a stepped-down (1.5 V) HR bank: no ONLY_DIFF_IN_USE while the bank has a
      single-ended input, no LVDS_25_IN_USE, STEPDOWN on the LVDS IOBs (Vivado oracle variant
      `lvds`).                                    (was mkpatch_onlydiff.py + mkpatch_lvdsbank.py)
  (#9b/#9c XDC wildcards and -filter: no longer here; integrate.sh cherry-picks Codex q40's dafc94f, with 13 tests.)
  #10 IBUF_LOW_PWR FALSE on HR inputs: ZIBUF_LOW_PWR (SSTL) / DIFF.ZIBUF_LOW_PWR (differential),
      nothing for LVCMOS (Vivado oracle).                            (was mkpatch_ibuf_low_pwr.py)
"""
import sys
from pathlib import Path

root = Path(sys.argv[1]) / "himbaechel/uarch/xilinx"
only = set(sys.argv[2:])


def patch(name, marker, reps):
    if only and marker not in only:
        return
    p = root / name
    s = p.read_text()
    if marker in s:
        print(f"{name} {marker}: already applied")
        return
    for old, new in reps:
        n = s.count(old)
        assert n == 1, f"{name} {marker}: anchor found {n} times:\n{old}"
        s = s.replace(old, new)
    p.write_text(s)
    print(f"{name} {marker}: applied")


# ---- fasm.cc: #1, #7, #10 -------------------------------------------------------------------
patch("fasm.cc", "K480T_VREF_MV", [
    ("""        bool vref = false;
        bool tmds_33 = false;""",
     """        bool vref = false;
        int vref_mv = 0; // K480T_VREF_MV: internal VREF of the bank's SSTL standard, 0 = none
        bool tmds_33 = false;"""),
    ("""                if (is_sstl) {
                    ioconfig_by_hclk[hclk].vref = true;""",
     """                if (is_sstl) {
                    ioconfig_by_hclk[hclk].vref = true;
                    // Internal VREF = VCCO/2 of the standard: Vivado writes V_750_MV for SSTL15 whatever
                    // INTERNAL_VREF says, so 0.675 V for every bank put DDR3 (SSTL15) inputs 75 mV low.
                    const int mv = iostandard == "SSTL15" ? 750 : iostandard == "SSTL135" ? 675 : 600;
                    int &bank_mv = ioconfig_by_hclk[hclk].vref_mv;
                    const bool bank_mixes_vrefs = bank_mv != 0 && bank_mv != mv;
                    if (bank_mixes_vrefs)
                        log_error("IO %s: %s needs internal VREF %d mV, its bank already uses %d mV\\n",
                                  ctx->nameOf(pad), iostandard.c_str(), mv, bank_mv);
                    bank_mv = mv;"""),
    ("""            write_bit("VREF.V_675_MV", hclk.second.vref);""",
     """            if (hclk.second.vref)
                write_bit("VREF.V_" + std::to_string(hclk.second.vref_mv) + "_MV");"""),
])

patch("fasm.cc", "K480T_LVDS_HR", [
    ("""        bool only_diff = false;
    };""",
     """        bool only_diff = false;
        bool se_in_use = false; // K480T_LVDS_HR: a single-ended input keeps ONLY_DIFF_IN_USE off
    };

    // HCLKs of HR banks with a low-voltage single-ended standard (LVCMOS12/15/18, SSTL135/15):
    // VCCO <= 1.8 V, so the bank is stepped down. An LVDS_25 input there takes STEPDOWN on its IOBs
    // and the bank gets no LVDS_25_IN_USE, as Vivado writes it (2025.2, xc7k70t-2).
    pool<int> stepdown_hclk_cache;
    bool stepdown_hclk_done = false;
    const pool<int> &stepdown_hclks()
    {
        if (!stepdown_hclk_done) {
            for (auto &cell : ctx->cells) {
                CellInfo *ci = cell.second.get();
                if (ci->type != id_PAD || ci->bel == BelId())
                    continue;
                const std::string tile = uarch->tile_name(ci->bel.tile);
                const bool not_an_hr_iob = boost::starts_with(tile, "RIOB18") || boost::starts_with(tile, "LIOB18") ||
                                           boost::starts_with(tile, "GT");
                if (not_an_hr_iob)
                    continue;
                std::string st = str_or_default(ci->attrs, id_IOSTANDARD, "LVCMOS33");
                if (boost::starts_with(st, "DIFF_"))
                    st.erase(0, 5);
                const bool low_vcco = st == "LVCMOS12" || st == "LVCMOS15" || st == "LVCMOS18" || st == "SSTL135" ||
                                      st == "SSTL15";
                if (low_vcco)
                    stepdown_hclk_cache.insert(uarch->hclk_for_iob(ci->bel));
            }
            stepdown_hclk_done = true;
        }
        return stepdown_hclk_cache;
    }"""),
    ("""        if (is_lvds25)
            ioconfig_by_hclk[hclk].lvds_25 = true;
""",
     """        if (is_lvds25)
            ioconfig_by_hclk[hclk].lvds_25 = true;
        if (is_input && !is_diff)
            ioconfig_by_hclk[hclk].se_in_use = true;
"""),
    ("""        bool standard_uses_stepdown = is_low_volt_lvcmos || is_sstl;""",
     """        bool standard_uses_stepdown =
                is_low_volt_lvcmos || is_sstl || (is_lvds25 && !is_hp_bank && stepdown_hclks().count(hclk));"""),
    ("""            write_bit("ONLY_DIFF_IN_USE", hclk.second.only_diff);""",
     """            write_bit("ONLY_DIFF_IN_USE", hclk.second.only_diff && !hclk.second.se_in_use);"""),
    ("""            write_bit("LVDS_25_IN_USE", hclk.second.lvds_25);""",
     """            write_bit("LVDS_25_IN_USE", hclk.second.lvds_25 && !stepdown_hclks().count(hclk.first));"""),
])

patch("fasm.cc", "K480T_HR_IBUF_LOW_PWR", [
    ("""        write_bit("PULLTYPE." + pulltype);
        pop(); // IOB_YN
""",
     """        // K480T_HR_IBUF_LOW_PWR (a Z feature: set means low-power mode off)
        const bool hr_low_pwr_off = is_input && !is_hp_bank &&
                                    str_or_default(pad->attrs, ctx->id("IBUF_LOW_PWR"), "TRUE") == "FALSE";
        if (hr_low_pwr_off && !is_diff && is_sstl)
            write_bit("ZIBUF_LOW_PWR");
        write_bit("PULLTYPE." + pulltype);
        pop(); // IOB_YN
        if (hr_low_pwr_off && is_diff)
            write_bit("DIFF.ZIBUF_LOW_PWR");
"""),
])

# ---- #3 (MMCM feedback tied to VCC) is NOT ported: in himbaechel, pack_plls() retypes MMCME2_ADV to
# MMCME2_ADV_MMCME2_ADV, and the fix-up loop that ties CLKFBIN to VCC tests for MMCM_MMCM_TOP (the
# nextpnr-xilinx type), so it never runs; CLKFBIN stays on CLKFBOUT and the FASM writer defaults
# COMPENSATION to INTERNAL, which is what Vivado does. (docs/upstream-reconcile.md)
