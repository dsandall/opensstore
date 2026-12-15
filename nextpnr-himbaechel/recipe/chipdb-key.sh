#!/usr/bin/env bash
# chipdb-key.sh <nextpnr source tree> -- the identity of everything a himbaechel xilinx chipdb is
# generated from inside nextpnr: the generator (gen/*.py), constids.inc, the site metadata
# (meta/), the chipdb writer (himbaechel_dbgen/) and the assembler (bba/). Prints 12 hex digits.
# Two trees with the same key produce the same chipdb from the same prjxray-db; the prjxray-db
# pin is named next to the key in the chipdb family (hb-<key>-db<prjxray-db8>).
set -euo pipefail
cd -- "${1:?nextpnr source tree}"
X=himbaechel/uarch/xilinx
for p in "$X/gen" "$X/constids.inc" "$X/meta" himbaechel/himbaechel_dbgen bba; do
  [[ -e $p ]] || { echo "chipdb-key: missing $p" >&2; exit 1; }
done
find "$X/gen" "$X/constids.inc" "$X/meta" himbaechel/himbaechel_dbgen bba -type f \
    -not -path '*/.git/*' -not -name .git -not -path '*/__pycache__/*' -print0 |
  LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -c1-12
