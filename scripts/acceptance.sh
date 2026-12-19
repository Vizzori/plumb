#!/usr/bin/env bash
# Run plumb's acceptance suite at the given levels (default: all four) and merge the cucumber
# JSON reports into target/acceptance/report.json, the answer sheet for
#   loam verify FEAT-1 --service plumb --results target/acceptance/report.json
#
# Integration and contract levels need the test stores:
#   docker compose -f docker-compose.test.yml up -d
# The model level needs the family docs (scripts/docs-checkout.sh) and the LikeC4 CLI
# (`likec4` on PATH, or LIKEC4_BIN).
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
levels=("$@")
[ ${#levels[@]} -eq 0 ] && levels=(integration contract unit model)
status=0
for level in "${levels[@]}"; do
  echo "== acceptance: $level"
  PLUMB_TEST_LEVEL="$level" cargo test -p plumb --test acceptance || status=1
done
python3 - "${levels[@]}" <<'PY'
import json, sys, pathlib
out = []
for level in sys.argv[1:]:
    path = pathlib.Path(f"target/acceptance/{level}.json")
    if path.exists():
        out.extend(json.loads(path.read_text() or "[]"))
pathlib.Path("target/acceptance/report.json").write_text(json.dumps(out, indent=1))
print(f"merged {len(out)} feature report(s) into target/acceptance/report.json")
PY
exit $status
