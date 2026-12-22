# jq -Rn -f scripts/knowledge-coverage.jq < .aethyme/logs/command-metrics.jsonl
# Single pass, bounded state. Never print an untrusted label or input line.
def known($labels): . as $v | ($labels | index($v)) != null;
def count: type == "number" and . >= 0 and . == floor;
def valid:
  type == "object" and .schema_version == 1 and
  (keys == ["duration_ms","expected","observed","open","schema_version","surface","terminal"]) and
  (.surface | type == "string" and known(["discovery","indexing","context","graph_updates","coordination","reviews","evidence","cleanup","client_delivery","unknown"])) and
  (.terminal | type == "string" and known(["success","skip","partial","refusal","cancellation","timeout","crash","failure","unknown"])) and
  ([.expected,.observed,.open,.duration_ms] | all(count)) and
  (.expected == 2 or .expected == 4) and .observed <= .expected;
reduce inputs as $line (
  {rows:0,samples:0,absent:0,invalid:0,unknown:0,expected:0,observed:0,open:0,bytes:0,surfaces:{}};
  .rows += 1 |
  (try ($line | fromjson | if type == "object" then . else false end) catch false) as $row |
  if $row == false then .invalid += 1
  elif ($row | has("knowledge_coverage") | not) then .absent += 1
  else $row.knowledge_coverage as $v |
    if ($v | valid) then
      .samples += 1 | .surfaces[$v.surface] += 1 |
      .bytes += ($v | tojson | utf8bytelength) |
      .expected += $v.expected | .observed += $v.observed | .open += $v.open |
      if $v.surface == "unknown" or $v.terminal == "unknown" then .unknown += 1 else . end
    else .invalid += 1 end
  end
) |
.coverage = (if .expected > 0 then .observed / .expected else null end) |
.drop_rate = (if .coverage != null then 1 - .coverage else null end) |
.sample_fraction = (if .rows > 0 then .samples / .rows else null end) |
.warning = (.invalid > 0 or .unknown > 0 or .open > 0 or .observed < .expected or .samples == 0)
