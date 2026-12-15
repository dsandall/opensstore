#!/usr/bin/env bash
# integrate.sh <scratch clone dir> -- assemble the source base of k480t-rb.
# All upstream inputs and the merge order live in integration.lock beside this script.
# No moving refs, image builds, or pushes. A successful source assembly is NOT test
# qualification: Dockerfile.int must build and pass its mandatory test gate.
set -euo pipefail
HERE=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
D=${1:?scratch clone dir}
die() { echo "FATAL: $*" >&2; exit 1; }
[[ ${PINS_FROM_BRANCHES:-0} == 0 ]] || die "moving-ref mode removed; review and edit integration.lock"
MAIN='' ROUTE_IMPORT=''
PINS=()
AMS=()
declare -A COMMITS=()
while read -r role ref sha extra; do
  [[ -n $role && $role != \#* ]] || continue
  if [[ $role == am ]]; then
    # A patch that exists only as a local commit (not fetchable from GitHub), kept in the repo and pinned by sha256.
    [[ -z $extra && $sha =~ ^[0-9a-f]{64}$ && -f $HERE/$ref ]] || die "malformed am entry: $ref $sha $extra"
    [[ $(sha256sum "$HERE/$ref" | cut -d' ' -f1) == "$sha" ]] || die "am patch $ref does not match its sha256"
    AMS+=("$HERE/$ref"); continue
  fi
  [[ -z $extra && $sha =~ ^[0-9a-f]{40}$ && -n $ref ]] || die "malformed lock entry: $role $ref $sha $extra"
  [[ -z ${COMMITS[$ref]:-} ]] || die "duplicate lock ref: $ref"
  COMMITS[$ref]=$sha
  case "$role:$ref" in
    base:main) MAIN=$sha ;;
    source:route-import) ROUTE_IMPORT=$sha ;;
    merge:*) PINS+=("$ref" "$sha") ;;
    *) die "unknown lock entry: $role $ref" ;;
  esac
done < "$HERE/integration.lock"
[[ -n $MAIN && -n $ROUTE_IMPORT && ${#PINS[@]} == 32 && -n ${COMMITS[pr252-09b-lut-routethru-o6]:-} ]] || die "incomplete lock file"

# Initialise an empty clone, rather than cloning a moving default branch.
if [[ ! -e $D/.git ]]; then
  [[ ! -e $D || -z $(ls -A -- "$D") ]] || die "destination must be empty or a clean scratch clone"
  git init -q "$D"
  git -C "$D" remote add origin https://github.com/openXC7/nextpnr
fi
cd -- "$D"
[[ -d .git ]] || die "use a dedicated clone, not a worktree"
[[ -z $(git status --porcelain) ]] || die "scratch clone is dirty"
[[ ! -e .git/MERGE_HEAD && ! -e .git/CHERRY_PICK_HEAD && ! -d .git/rebase-merge && ! -d .git/rebase-apply ]] || die "unfinished git operation"
[[ ! -e .git/info/attributes ]] || die "scratch clone has custom info/attributes"
G=(git -c user.name=k480t -c user.email=k480t@localhost -c commit.gpgsign=false
   -c core.attributesFile=/dev/null -c rerere.enabled=false -c merge.renames=true)
export GIT_ATTR_NOSYSTEM=1
cleanup() { rm -f .git/info/attributes; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
have() {
  if ! git cat-file -e "$1^{commit}" 2>/dev/null; then
    git fetch -q --no-tags origin "$1" || die "pinned commit $1 not fetchable"
  fi
  [[ $(git rev-parse "$1^{commit}") == "$1" ]] || die "not a commit: $1"
}
# Fetch every pin before changing the integration branch; never fall back to a ref.
for c in "$MAIN" "$ROUTE_IMPORT"; do have "$c"; done
for ((i = 1; i < ${#PINS[@]}; i += 2)); do have "${PINS[i]}"; done

git checkout -q -B k480t-int "$MAIN"
for ((i = 0; i < ${#PINS[@]}; i += 2)); do
  r=${PINS[i]}; c=${PINS[i + 1]}
  if "${G[@]}" merge -q --no-ff --no-edit -m "Merge $r ($c)" "$c" >/dev/null 2>&1; then
    [[ -z $(git ls-files -u) ]] || die "unresolved merge: $r"
    echo "MERGED   $r ${c:0:9}"; continue
  fi
  files=$(git diff --name-only --diff-filter=U | tr '\n' ' ')
  [[ -n $files ]] || die "merge failed without conflicts: $r"
  git merge --abort
  # Keep both sides: in this series the remaining conflicts are adjacent insertions (option registrations,
  # declarations, tests) after main's #267/#268. Every one is listed, and the fixups + build + unit tests
  # (Dockerfile.int) are the check. A merge that still conflicts stops the script.
  printf '* merge=union\n' > .git/info/attributes
  if "${G[@]}" merge -q --no-ff --no-edit -m "Merge $r ($c), keep-both" "$c" >/dev/null 2>&1; then
    [[ -z $(git ls-files -u) ]] || die "unresolved union merge: $r"
    rm -f .git/info/attributes; echo "UNION    $r ${c:0:9}: $files"
  else
    git merge --abort; rm -f .git/info/attributes
    echo "FATAL: $r ${c:0:9} still conflicts: $files" >&2; exit 1
  fi
done

# Real (not adjacent) conflicts in the chipdb generator and router2 (03 windows vs 04 timing-cal rewrite the
# same node-class block): take jrrk2's own combined version from his umbrella tip. Checked at the pins: main
# has not touched these files since route-import branched. NOTE: this also brings route-import's router2
# commits that are not in the split series, among them 949dd1d6 "router2: a net's own bound pips are its
# way on in the wire reservation (NEEDS REGRESSION TESTING)".
TAKE=(himbaechel/uarch/xilinx/gen/xilinx_gen.py himbaechel/uarch/xilinx/gen/xilinx_timing.py common/route/router2.cc)
BASE=$(git merge-base "$MAIN" "$ROUTE_IMPORT")
MAIN_CHANGES=$(git log --format=%h "$BASE..$MAIN" -- "${TAKE[@]}")
if [ -n "$MAIN_CHANGES" ]; then
  echo "FATAL: main changed ${TAKE[*]} since route-import branched; taking them would drop main's work" >&2; exit 1
fi
git checkout "$ROUTE_IMPORT" -- "${TAKE[@]}"
"${G[@]}" commit -q -m "k480t-int: generator and router2 as on jrrk2's route-import ${ROUTE_IMPORT:0:9}" -- "${TAKE[@]}"
echo "TOOK     ${TAKE[*]} from route-import ${ROUTE_IMPORT:0:9}"
python3 -m py_compile himbaechel/uarch/xilinx/gen/*.py
echo "py_compile gen: ok"

python3 - "$MAIN" "${COMMITS[pr252-09b-lut-routethru-o6]}" <<'EOF'
import re, subprocess, sys
MAIN, CARRY = sys.argv[1:]
def commit(msg, *paths):
    subprocess.run(["git", "-c", "user.name=k480t", "-c", "user.email=k480t@localhost", "commit", "-q", "-m", msg, *paths], check=True)
def show(ref, path):
    return subprocess.run(["git", "show", f"{ref}:{path}"], capture_output=True, text=True, check=True).stdout

# 1. A union merge keeps a declaration both sides added (assign_cell_tags in xilinx.h): drop exact repeats.
for h in ("himbaechel/uarch/xilinx/xilinx.h", "himbaechel/uarch/xilinx/pack.h"):
    lines = open(h).read().split("\n"); seen = set(); out = []; dropped = []
    for l in lines:
        code = re.sub(r"\s*//.*$", "", l)
        is_decl = re.fullmatch(r"\s+[\w:<>,*& ]+\s[\w~]+\([^;{}]*\)( const)?;", code) is not None
        if is_decl and code.strip() in seen:
            dropped.append(l.strip()); continue
        if is_decl:
            seen.add(code.strip())
        out.append(l)
    if dropped:
        open(h, "w").write("\n".join(out)); print("DEDUP   ", h, dropped)
        commit("k480t-int: drop declarations the union merge repeated", h)

# 2. #263 runs std::any_of over NetInfo::users (indexed_store, no iterator_traits): GCC 14 rejects it.
p = "himbaechel/uarch/xilinx/pack_carry.cc"; s = open(p).read()
old = """std::any_of(mux_ci->users.begin(), mux_ci->users.end(), [](const PortRef &usr) {
                            return !((usr.cell->type == id_MUXCY || usr.cell->type == id_XORCY) && usr.port == id_CI);
                        }))) {"""
new = """[&]() {
                            for (const PortRef &usr : mux_ci->users)
                                if (!((usr.cell->type == id_MUXCY || usr.cell->type == id_XORCY) && usr.port == id_CI))
                                    return true;
                            return false;
                        }())) {"""
if s.count(old) != 1:
    sys.exit("FATAL: pack_carry.cc anchor for the GCC 14 fixup is gone")
open(p, "w").write(s.replace(old, new)); print("FIXUP    pack_carry.cc std::any_of over indexed_store -> loop")
commit("k480t-int: pack_carry, no std::any_of over indexed_store (GCC 14)", p)

# 3. pack_test.cc: the keep-both merge matched the setup_nets() lines that main's XilinxReplicateTest
#    (#267) and #264's XilinxRouteThruTest share, and spliced one class into the other. Rebuild it as: the
#    merged head up to the replication section (it holds main's ICAP and #265's preplaced_share tests),
#    main's whole replication section, then #264's carry/route-through tail.
t = "himbaechel/uarch/xilinx/tests/pack_test.cc"
REP = "// ---------------------------------------------------------------------------\n// Replication of a flip-flop"
CAR = "// ---------------------------------------------------------------------------\n// Carry DI inputs"
merged, main, rt = open(t).read(), show(MAIN, t), show(CARRY, t)
for name, txt, mark in (("merged", merged, REP), ("main", main, REP), ("09b", rt, CAR)):
    if txt.count(mark) != 1:
        sys.exit(f"FATAL: pack_test.cc rebuild: {name} has {txt.count(mark)} '{mark.splitlines()[1]}' sections")
fixed = merged[:merged.index(REP)] + main[main.index(REP):].rstrip("\n") + "\n\n" + rt[rt.index(CAR):]
# Fail if reconstruction dropped any test from either pinned parent or the merge.
def test_names(text):
    return set(re.findall(r"\bTEST(?:_F|_P)?\s*\(\s*(\w+)\s*,\s*(\w+)", text))
missing = (test_names(main) | test_names(rt) | test_names(merged)) - test_names(fixed)
if missing:
    sys.exit(f"FATAL: pack_test.cc reconstruction lost tests: {sorted(missing)}")
open(t, "w").write(fixed); print("FIXUP    pack_test.cc rebuilt (merged head + main's replication section + #264's carry/route-through tail)")
commit("k480t-int: pack_test.cc rebuilt after the keep-both merge spliced two fixtures", t)
EOF
[[ -z $(git ls-files -u) && ! -e .git/MERGE_HEAD ]] || die "unresolved final merge"
# Union can return success yet leave text that is not valid source. Reject markers
# here; compilation and the mandatory unit tests remain the semantic gate.
python3 - <<'EOF'
import pathlib, re, subprocess
for name in subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0"):
    if name.endswith((".cc", ".h", ".py")):
        if re.search(rb"^(?:<<<<<<< |=======$|>>>>>>> )", pathlib.Path(name).read_bytes(), re.M):
            raise SystemExit(f"FATAL: conflict marker in {name}")
EOF
# Locally kept patches (role am), after the fixups, in lock order; each must apply cleanly.
for patch in "${AMS[@]}"; do
  "${G[@]}" am -q --keep-cr "$patch" || { git am --abort 2>/dev/null; die "am patch does not apply: $patch"; }
  echo "AM       $(basename "$patch")"
done
git rev-parse HEAD > .k480t-int-head
cp "$HERE/integration.lock" .k480t-integration.lock
cp "$HERE/run-tests.sh" .k480t-run-tests.sh
echo "SOURCE_READY k480t-int $(git rev-parse HEAD) on main ${MAIN:0:9}; unit tests not yet run"
