#!/bin/bash
# Check the single public document selection used by the Aethyme trial.
# Advisory. Run at the checkout root. The CLI separately validates storage integrity.
set -euo pipefail
catalog=.aethyme/knowledge
selection=$catalog/selection.json
hash=$(jq -er --slurpfile s "$selection" '
    select(.schema_version == 2 and (.shards | length == 1))
    | .shards[$s[0].domain_id] | strings | select(test("^[a-f0-9]{64}$"))
' "$catalog/manifest.json")
shard="$catalog/$hash.jsonl"
jq -es --slurpfile s "$selection" '
    map(select(.node.kind=="document")) as $entries |
    $s[0].documents as $docs |
    ($docs | length > 0) and
    (($docs | map(.id) | sort) == ($entries | map(.node.id) | sort)) and
    all($docs[]; . as $d |
        any($entries[]; .node.id==$d.id and .node.home==$s[0].domain_id and
            .node.source.path==$d.path and .node.source.start_line==$d.first and
            .node.source.end_line==$d.last and .resource.editions[0].title==$d.title and
            .resource.editions[0].language==$d.language and
            .resource.lifecycle.visibility=="public" and
            .resource.lifecycle.authority=="advisory" and
            ([.links[].to] | sort) == ([$d.references[] as $slug |
                $docs[] | select(.slug==$slug) | .id] | sort)))
' "$shard" >/dev/null || { echo 'Selection and document metadata disagree.' >&2; exit 1; }
rows=$(jq -r 'select(.node.kind=="document") | .node.source |
    [.path,.start_line,.end_line] | @tsv' "$shard")
while IFS=$'\t' read -r file first last; do
    [[ "$file" =~ ^[a-zA-Z0-9_/-]+\.md$ && "$file" != /* && -f "$file" && ! -L "$file" ]]
    [[ "$first" =~ ^[1-9][0-9]*$ && "$last" =~ ^[1-9][0-9]*$ ]]
    sed -n "${first},${last}p" "$file" | jq -eRs --slurpfile entries "$shard" \
        --arg file "$file" --argjson first "$first" --argjson last "$last" '
        (gsub("\r\n";"\n") | rtrimstr("\n")) as $body |
        all($entries[] | select(.node.source.path==$file and .node.source.start_line==$first
            and .node.source.end_line==$last); .resource.editions[0].body==$body)
    ' >/dev/null || { echo "Refresh the public excerpt at $file lines $first-$last." >&2; exit 1; }
done <<< "$rows"
echo 'Catalogue excerpts match the checkout.'
