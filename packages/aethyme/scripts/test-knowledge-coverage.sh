#!/bin/sh
set -eu
cd "$(dirname "$0")"
control='{"knowledge_coverage":{"schema_version":1,"surface":"indexing","terminal":"success","duration_ms":42,"expected":4,"observed":4,"open":0}}'
printf '%s\n' "$control" | jq -Rn -f knowledge-coverage.jq | jq -e '.samples == 1 and .coverage == 1 and (.warning | not)'
printf '%s\n' "$control" | sed 's/"observed":4/"observed":2/' | jq -Rn -f knowledge-coverage.jq | jq -e '.drop_rate == 0.5 and .warning'
printf '%s\n' "$control" | sed 's/indexing/private-path/' | jq -Rn -f knowledge-coverage.jq | jq -e '.invalid == 1 and .warning and (tostring | contains("private") | not)'
printf '%s\n' '{}' '{' | jq -Rn -f knowledge-coverage.jq | jq -e '.coverage == null and .invalid == 1 and .absent == 1'
