#!/usr/bin/env bash
# Model-checks the V5 TLA+ model of the collar-backend protocol (formal/).
#
#   1. InternetOfDogsProtocol.cfg must pass: no invariant, property or deadlock
#      violation. Prints the states generated, the distinct states, the depth
#      of the state graph and the time taken.
#   2. Every deliberately broken variant in broken/*.cfg must be rejected
#      with exactly the violation its "\* EXPECT:" line names. A variant that
#      passes, or that fails for another reason (a parse error, another
#      property, a deadlock), fails this script. Each variant must differ from
#      the main configuration by exactly one guard set to FALSE.
#   3. Every known firmware gap in gaps/*.cfg must still be reproduced, with
#      the violation its "\* EXPECT:" line names.
#
# "\* EXPECT: Invariant X is violated." requires TLC exit status 12 and the
# line "Error: Invariant X is violated.". "\* EXPECT: Temporal property X was
# violated." requires the configuration's PROPERTIES to list X and nothing
# else, TLC exit status 13, and either "Error: Temporal properties were
# violated." (TLC v1.7.4, which does not name the property) or "Error:
# Temporal property X was violated." (later TLC releases). With X the only
# property checked, a temporal violation can only be a violation of X.
#
# Usage: scripts/check.sh [--summary-file PATH]
#
# In Docker (the default):
#   docker build -t internet-of-dogs-formal formal && docker run --rm internet-of-dogs-formal
# Locally: Java 11 or later, and TLA2TOOLS_JAR=/path/to/tla2tools.jar.
#
# Environment:
#   TLA2TOOLS_JAR  path to tla2tools.jar (default: /opt/tla/tla2tools.jar)
#   SUMMARY_FILE   also append a Markdown summary to this file, like
#                  --summary-file (in GitHub Actions: $GITHUB_STEP_SUMMARY)
#   TLC_WORKERS    TLC workers for complete explorations (default: auto)
#
# Determinism: liveness is checked once, on the complete state graph
# (-lncheck final), and variants that stop at an invariant violation run
# with one worker, so the states generated and the distinct states are the
# same on every run. The depth of a complete exploration with several
# workers can vary: a worker may reach a state first by a longer path.
#
# Each TLC run works in a fresh directory under a temporary directory, on
# copies of the spec and the configuration, so nothing TLC writes (states/,
# a trace spec such as *_TTrace_* or SpecTE.tla) ever lands in formal/.

set -euo pipefail

FORMAL_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SPEC=InternetOfDogsProtocol
MAIN_CFG=InternetOfDogsProtocol.cfg
TLA2TOOLS_JAR="${TLA2TOOLS_JAR:-/opt/tla/tla2tools.jar}"
TLC_WORKERS="${TLC_WORKERS:-auto}"
SUMMARY_FILE="${SUMMARY_FILE:-}"

usage() { awk 'NR > 1 && !/^#/ { exit } NR > 1 { sub(/^# ?/, ""); print }' "$0"; }

while [ $# -gt 0 ]; do
  case "$1" in
    --summary-file)
      [ $# -ge 2 ] || { echo "error: --summary-file needs a path" >&2; exit 2; }
      SUMMARY_FILE="$2"
      shift 2
      ;;
    --summary-file=*) SUMMARY_FILE="${1#*=}"; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "error: unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

command -v java >/dev/null 2>&1 || { echo "error: java is not installed" >&2; exit 2; }
[ -f "$TLA2TOOLS_JAR" ] || { echo "error: TLA2TOOLS_JAR=$TLA2TOOLS_JAR does not exist" >&2; exit 2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/internet-of-dogs-tlc.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
cd "$FORMAL_DIR"

SUMMARY="$WORK/summary.md"
: >"$SUMMARY"

now_ms() {
  if [ -n "${EPOCHREALTIME:-}" ]; then
    local secs="${EPOCHREALTIME%[.,]*}" frac="${EPOCHREALTIME#*[.,]}000"
    echo $((secs * 1000 + 10#${frac:0:3}))
  else
    echo $(($(date +%s) * 1000))
  fi
}

fmt_ms() { printf '%d.%d s' $(($1 / 1000)) $((($1 % 1000) / 100)); }

# 1234567 -> 1,234,567
fmt_int() { printf '%s\n' "$1" | sed -E -e ':a' -e 's/^([0-9]+)([0-9]{3})/\1,\2/' -e 'ta'; }

# run_tlc CFG WORKERS LOG: runs TLC on copies of the spec and of CFG in a
# fresh directory under $WORK, which is then deleted, so nothing TLC writes
# (states/, the standard modules it unpacks into java.io.tmpdir, a trace
# spec) lands in formal/ or elsewhere. Returns TLC's exit status.
run_tlc() {
  local run rc=0
  run="$(mktemp -d "$WORK/run.XXXXXX")"
  cp "$FORMAL_DIR/$SPEC.tla" "$FORMAL_DIR/$1" "$run/"
  (
    cd "$run" \
      && java -Djava.io.tmpdir="$run" -XX:+UseParallelGC -cp "$TLA2TOOLS_JAR" tlc2.TLC \
        -workers "$2" -cleanup -lncheck final \
        -metadir "$run/states" -config "$(basename "$1")" "$SPEC.tla"
  ) >"$3" 2>&1 || rc=$?
  rm -rf "$run"
  return "$rc"
}

# Statistics of a TLC log, as "generated distinct depth tlc_time". TLC v1.7.4
# prints no "depth of the complete state graph" line after a temporal
# violation; the depth is then N of its last "Progress(N)" line with an empty
# queue (the same number: both report the level the search reached).
tlc_stats() {
  local line generated distinct depth tlc_time
  line="$(grep -E '^[0-9]+ states generated, [0-9]+ distinct states found, [0-9]+ states left on queue\.$' "$1" | tail -n 1 || true)"
  generated="$(printf '%s' "$line" | sed -E 's/^([0-9]+) states generated.*/\1/')"
  distinct="$(printf '%s' "$line" | sed -E 's/.* ([0-9]+) distinct states found.*/\1/')"
  depth="$(grep -E '^The depth of the complete state graph search is [0-9]+\.$' "$1" | tail -n 1 | sed -E 's/.* is ([0-9]+)\./\1/' || true)"
  if [ -z "$depth" ]; then
    depth="$(grep -E '^Progress\([0-9]+\) at .*, 0 states left on queue\.$' "$1" | tail -n 1 | sed -E 's/^Progress\(([0-9]+)\).*/\1/' || true)"
  fi
  tlc_time="$(grep -E '^Finished in [^ ]+ at ' "$1" | tail -n 1 | sed -E 's/^Finished in ([^ ]+) at .*/\1/' || true)"
  echo "${generated:-?} ${distinct:-?} ${depth:-?} ${tlc_time:-?}"
}

# "NAME = VALUE" for every constant a configuration assigns, sorted.
constants_of() {
  grep -E '^[[:space:]]+[A-Za-z][A-Za-z0-9_]*[[:space:]]*=' "$1" \
    | sed -E 's/[[:space:]]*\\\*.*$//; s/^[[:space:]]+//; s/[[:space:]]+$//; s/[[:space:]]*=[[:space:]]*/ = /' \
    | sort
}

# The names listed in the PROPERTY and PROPERTIES sections of a
# configuration, one per line ("\*" comments removed).
properties_of() {
  awk '
    { sub(/\\\*.*$/, "") }
    {
      for (i = 1; i <= NF; i++) {
        if ($i ~ /^(CONSTANTS?|INIT|NEXT|SPECIFICATION|INVARIANTS?|PROPERTY|PROPERTIES|SYMMETRY|VIEW|CONSTRAINTS?|ACTION_CONSTRAINTS?|CHECK_DEADLOCK|POSTCONDITION|ALIAS)$/) {
          in_props = ($i == "PROPERTY" || $i == "PROPERTIES")
        } else if (in_props) {
          print $i
        }
      }
    }
  ' "$1"
}

# The single "\* EXPECT: ..." line of a configuration.
expectation_of() {
  local lines
  lines="$(sed -n 's/^\\\* EXPECT: //p' "$1")"
  if [ -z "$lines" ] || [ "$(printf '%s\n' "$lines" | wc -l | tr -d ' ')" != 1 ]; then
    return 1
  fi
  printf '%s\n' "$lines"
}

write_summary() {
  if [ -n "$SUMMARY_FILE" ]; then
    cat "$SUMMARY" >>"$SUMMARY_FILE"
  fi
}

fail() {
  echo "FAIL: $*" >&2
  {
    echo
    echo "**FAIL:** $*"
  } >>"$SUMMARY"
  write_summary
  exit 1
}

total_start="$(now_ms)"

# --- 1. Main model -----------------------------------------------------------

constants_of "$MAIN_CFG" >"$WORK/main.constants"
main_guards="$(grep -E '^Enable[A-Za-z0-9]* = ' "$WORK/main.constants" || true)"
[ -n "$main_guards" ] || fail "$MAIN_CFG sets no Enable* guard"
if printf '%s\n' "$main_guards" | grep -qv ' = TRUE$'; then
  fail "$MAIN_CFG must enable every guard: $(printf '%s\n' "$main_guards" | grep -v ' = TRUE$' | tr '\n' ' ')"
fi

echo "== 1/3 Main model: $MAIN_CFG (all guards enabled)"
start="$(now_ms)"
rc=0
run_tlc "$MAIN_CFG" "$TLC_WORKERS" "$WORK/main.log" || rc=$?
elapsed=$(($(now_ms) - start))
version="$(grep -m 1 '^TLC2 Version ' "$WORK/main.log" || true)"
echo "${version:-TLC2 version unknown}"
read -r generated distinct depth tlc_time <<<"$(tlc_stats "$WORK/main.log")"
if [ "$rc" -ne 0 ] || ! grep -qx 'Model checking completed. No error has been found.' "$WORK/main.log"; then
  echo "---- TLC output (last 80 lines) ----" >&2
  tail -n 80 "$WORK/main.log" >&2
  fail "TLC exited with status $rc on $MAIN_CFG"
fi
echo "PASS: no invariant, property or deadlock violation"
echo "  states generated:      $(fmt_int "$generated")"
echo "  distinct states:       $(fmt_int "$distinct")"
echo "  depth of state graph:  $depth"
echo "  time:                  $(fmt_ms "$elapsed") (TLC: $tlc_time)"

{
  echo "### Formal protocol verification (TLA+)"
  echo
  echo "${version:-TLC2 version unknown}. Main model \`$MAIN_CFG\`: **passed**: $(fmt_int "$distinct") distinct states ($(fmt_int "$generated") generated), state graph depth $depth, $(fmt_ms "$elapsed")."
} >>"$SUMMARY"

# --- 2. Broken variants and 3. known gaps -----------------------------------

check_expected_failure() { # KIND CFG -> prints a table row; returns 1 on failure
  local kind="$1" cfg="$2" name expect expect_rc workers guard changed removed added
  local prop props line matched rc log start elapsed generated distinct depth tlc_time
  local -a error_lines
  name="$(basename "$cfg" .cfg)"
  log="$WORK/$kind-$name.log"

  expect="$(expectation_of "$cfg")" || { echo "  $name: no single '\\* EXPECT:' line" >&2; return 1; }
  case "$expect" in
    "Invariant "*" is violated." | "Action property "*" is violated.")
      expect_rc=12
      error_lines=("Error: $expect")
      workers=1 # stops at the first violation: one worker keeps it reproducible
      ;;
    "Temporal property "*" was violated.")
      # TLC v1.7.4 prints "Temporal properties were violated." without the
      # property's name, so the configuration must check that property alone.
      prop="${expect#Temporal property }"
      prop="${prop% was violated.}"
      if ! [[ "$prop" =~ ^[A-Za-z][A-Za-z0-9_]*$ ]]; then
        echo "  $name: unsupported EXPECT line: $expect" >&2
        return 1
      fi
      if grep -qF '(*' "$cfg"; then
        echo "  $name: a configuration with a temporal EXPECT line must not use (* *) comments" >&2
        return 1
      fi
      props="$(properties_of "$cfg")"
      if [ "$props" != "$prop" ]; then
        echo "  $name: PROPERTIES must list exactly $prop and nothing else; it lists: $(printf '%s\n' "$props" | tr '\n' ' ')" >&2
        return 1
      fi
      expect_rc=13
      error_lines=("Error: $expect" "Error: Temporal properties were violated.")
      workers="$TLC_WORKERS" # complete exploration
      ;;
    *) echo "  $name: unsupported EXPECT line: $expect" >&2; return 1 ;;
  esac

  constants_of "$cfg" >"$WORK/$name.constants"
  removed="$(comm -23 "$WORK/main.constants" "$WORK/$name.constants")"
  added="$(comm -13 "$WORK/main.constants" "$WORK/$name.constants")"
  if [ "$kind" = broken ]; then
    # Exactly one guard flipped from TRUE to FALSE, nothing else changed.
    guard="${removed% = TRUE}"
    if [ "$(printf '%s\n' "$removed" | grep -c .)" != 1 ] || [ "$(printf '%s\n' "$added" | grep -c .)" != 1 ] \
      || [ "$removed" != "$guard = TRUE" ] || [ "$added" != "$guard = FALSE" ] \
      || ! printf '%s\n' "$guard" | grep -qE '^Enable[A-Za-z0-9]*$'; then
      echo "  $name: must differ from $MAIN_CFG by exactly one Enable* guard set to FALSE; differs by: $(printf '%s\n' "$removed" "$added" | tr '\n' ';')" >&2
      return 1
    fi
  else
    # A known gap keeps every guard enabled.
    if grep -qE '^Enable[A-Za-z0-9]* = FALSE$' "$WORK/$name.constants"; then
      echo "  $name: a known-gap configuration must keep every guard enabled" >&2
      return 1
    fi
    changed="$(printf '%s\n' "$added" | tr '\n' ' ')"
    guard="${changed% }" # the changed constants
  fi

  start="$(now_ms)"
  rc=0
  run_tlc "$cfg" "$workers" "$log" || rc=$?
  elapsed=$(($(now_ms) - start))
  read -r generated distinct depth tlc_time <<<"$(tlc_stats "$log")"

  local verdict="REJECTED" ok=0
  matched=""
  for line in "${error_lines[@]}"; do
    if grep -qxF -- "$line" "$log"; then
      matched="$line"
      break
    fi
  done
  if [ "$rc" -eq 0 ]; then
    verdict="SURVIVED"
    ok=1
  elif [ "$rc" -ne "$expect_rc" ] || [ -z "$matched" ]; then
    verdict="WRONG-FAILURE"
    ok=1
  fi
  printf '  %-26s %-26s %-14s %10s %6s %8s  %s\n' "$name" "$guard" "$verdict" "$(fmt_int "$distinct")" "$depth" "$(fmt_ms "$elapsed")" "$expect"
  printf '| `%s` | `%s` | %s | %s | %s | %s | %s |\n' "$name" "$guard" "$expect" "$verdict" "$(fmt_int "$distinct")" "$depth" "$(fmt_ms "$elapsed")" >>"$SUMMARY"
  if [ "$ok" -ne 0 ]; then
    {
      echo "---- $cfg: expected TLC exit status $expect_rc and one of the lines"
      printf "     '%s'\n" "${error_lines[@]}"
      echo "     got exit status $rc. TLC output (last 60 lines):"
      tail -n 60 "$log"
      echo "----"
    } >&2
  fi
  return "$ok"
}

table_header() { # TITLE COLUMN
  printf '  %-26s %-26s %-14s %10s %6s %8s  %s\n' "CONFIGURATION" "$(printf '%s' "$2" | tr '[:lower:]' '[:upper:]')" "RESULT" "DISTINCT" "DEPTH" "TIME" "EXPECTED VIOLATION"
  {
    echo
    echo "$1"
    echo
    echo "| Configuration | $2 | Expected violation | Result | Distinct states | Depth | Time |"
    echo "| --- | --- | --- | --- | --- | --- | --- |"
  } >>"$SUMMARY"
}

failures=0
broken_count=0
for cfg in broken/*.cfg; do
  [ -e "$cfg" ] || fail "no broken variant in broken/"
done
echo
echo "== 2/3 Broken variants: each must be rejected with its expected violation"
table_header "Broken variants: each disables one guard and must be rejected with exactly the expected violation (\`REJECTED\`). A configuration that expects a temporal violation lists only that property in \`PROPERTIES\`, because TLC v1.7.4 reports \`Temporal properties were violated.\` without naming the property." "Disabled guard"
for cfg in broken/*.cfg; do
  broken_count=$((broken_count + 1))
  check_expected_failure broken "$cfg" || failures=$((failures + 1))
done

gap_count=0
echo
echo "== 3/3 Known firmware gaps: each must still be reproduced"
table_header "Known firmware gaps (all guards enabled), reproduced: \`REJECTED\` means TLC still finds the gap." "Changed constant"
for cfg in gaps/*.cfg; do
  [ -e "$cfg" ] || continue
  gap_count=$((gap_count + 1))
  check_expected_failure gap "$cfg" || failures=$((failures + 1))
done

total=$(($(now_ms) - total_start))
echo
if [ "$failures" -ne 0 ]; then
  fail "$failures configuration(s) did not fail as expected (see above)"
fi
echo "OK: main model passed ($(fmt_int "$distinct") distinct states); $broken_count/$broken_count broken variants rejected; $gap_count/$gap_count known gaps reproduced; total $(fmt_ms "$total")."
{
  echo
  echo "All checks passed in $(fmt_ms "$total")."
} >>"$SUMMARY"
write_summary
