# himbaechel: the nextpnr recipe the openxc7 image builds

Vendored, byte for byte, from the XC7K480T lane's integration (`designs/pnr-eval` of the
kintex480t repository, commit c913279, lock dated 2026-11-30). The 480T flow and this image
build one nextpnr from these files. Every file is pinned in `SHA256SUMS`, which the image
build checks first; `integrate.sh` fetches only the lock's full SHAs and stops on any drift.
To move the pin, copy the lane's new files, update `SHA256SUMS`, and rebuild.

| file | what it is |
|---|---|
| `integration.lock` | openXC7/nextpnr main 389574c, jrrk2's route-import tip and pr252 split series, PRs #275/#276/#277 (merge order), then four `am` patches pinned by sha256 |
| `integrate.sh` | assembles the source from the lock (union retry for adjacent insertions, generator and router2 from route-import, GCC 14 and test-fixture fixups), then `git am`s the patches |
| `patches/` | the lock's `am` patches (below) |
| `run-tests.sh` | the CTest gate (fails on failed, missing or unlogged tests) |
| `hb-patches/mkpatch_hb_k480t.py` | the 480T's FASM-writer fixes upstream still lacks (below); applied after `integrate.sh`, each one checked by its marker in `fasm.cc` |
| `chipdb-key.sh` | hashes the chipdb generator inputs; the image refuses to build if the key differs from its `CHIPDB_FAMILY` |

## Which fix comes from where

From `integration.lock` (merges and `am` patches):

- jrrk2's pr252 series: placer heap, PR windows, timing calibration, router2 speedup and
  join rule, physopt, carry linking and packing, LUT route-through on O6, placement import,
  sparse refine, fasm2netlist, porting docs; route-import's router2 (includes 949dd1d6,
  marked by its author as needing regression testing; in every image the 480T card passed on).
- #275 (BUFH region placement), #276, #277.
- `xdc-selectors.patch`: XDC port globs and hierarchical NAME filters.
- `mmcm-output-reach.patch`: MMCM output-reach guard (the himbaechel port of the 0.8.2 fix).
- `router2-mode1-termination.patch`: openXC7/nextpnr #280 (upstream 363d2edb).
- `himbaechel-fast-pip-delays.patch`: YosysHQ/nextpnr 68d0d07a (stale pip delays after the
  router's fast phase).

From `hb-patches/mkpatch_hb_k480t.py` (FASM writer only; the chipdb is unchanged):

- #1 SSTL internal VREF per bank standard (SSTL15 750 mV, SSTL135 675, SSTL12 600); upstream
  writes 675 mV for every SSTL bank, which is wrong for DDR3 SSTL15.
- #7 LVDS_25 in a stepped-down (1.5 V) HR bank.
- #10 IBUF_LOW_PWR FALSE on HR inputs.

Not taken: the lane's re-blocks overlay (extra PHY/CMT pips in the prjxray-db and generator)
and timing-calibrated chipdbs. Those change the chipdb; this image's chipdbs are generated
from plain openXC7/prjxray-db 6ce4c9ce.

Pending in the lane: rb6 (router2 join-rule stagnation safeguard restore), likely another
`am` line. Until then `-o join-rule=off` is the workaround for an overuse plateau
(`OPENXC7_NEXTPNR_EXTRA`).
