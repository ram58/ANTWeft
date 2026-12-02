#!/usr/bin/env bash
# gate: fuzz every fixture under AddressSanitizer (Linux; macOS needs a Python without
# the hardened runtime). Usage: tests/gate/fuzz/run_all.sh <antweft binary> [cases per fixture] [seed]
set -uo pipefail
A="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
CASES="${2:-4400}"
SEED="${3:-11}"
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK="$(mktemp -d)"
failed=0
for d in "$ROOT"/tests/fixtures/*/; do
  n=$(basename "$d")
  cp -R "$d" "$WORK/$n" && rm -rf "$WORK/$n/typings" && cp "$ROOT/tests/gate/fuzz/fuzz.py" "$WORK/$n/"
  (
    cd "$WORK/$n" || exit 1
    "$A" build --sanitize address . > build.log 2>&1 || { cat build.log; exit 1; }
    ANTWEFT_FUZZ_LOG=cases.log timeout 900 "$A" run --sanitize address fuzz.py "$CASES" "$SEED" > out.txt 2> err.txt
  )
  rc=$?
  echo "$n: exit $rc · $(tail -1 "$WORK/$n/out.txt" 2>/dev/null)"
  if [ $rc -ne 0 ]; then
    failed=1
    echo "  last case: $(tail -1 "$WORK/$n/cases.log" 2>/dev/null)"
    grep -m8 -E "^FAIL|ERROR: AddressSanitizer|SUMMARY|#[0-9] .* in " "$WORK/$n/err.txt" | sed 's/^/  /'
  fi
done
echo "Fuzz under ASan: $([ $failed -eq 0 ] && echo PASS || echo FAIL)"
exit $failed
