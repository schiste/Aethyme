#!/bin/bash
# Retention for operator-installed knowledge trial bundles: keep the active and
# the previous one. `plan` only prints. `remove` deletes exactly what the plan
# printed, and only when given that plan's id.
set -euo pipefail
unset CDPATH

usage() {
    cat >&2 <<'USAGE'
Usage: knowledge-bundles.sh plan   <knowledge-dir> [--link <path>]...
       knowledge-bundles.sh remove <knowledge-dir> <plan-id> [--link <path>]...
<knowledge-dir> holds one directory per installed commit. --link names a symlink
selecting a bundle; default: ~/.local/bin/aethyme-knowledge, aethyme-agent and
<knowledge-dir>/../local-v3/current.
USAGE
    exit 2
}

# The bundle a selector link points into, or nothing.
selected() {
    local target name
    [[ -L "$1" ]] || return 0
    target=$(readlink "$1")
    [[ "$target" == "$root"/* ]] || return 0
    name=${target#"$root"/}
    printf '%s\n' "${name%%/*}"
}

# Prints "keep|remove <reason> <name>" for each bundle and its companions.
plan() {
    local link name active='' previous='' newest=0 at running path reason
    for link in "${links[@]}"; do
        active="$active $(selected "$link")"
    done
    [[ -n "${active// /}" ]] || { echo 'No link selects a bundle here; nothing is safe to remove.' >&2; exit 2; }
    running=$(ps -axww -o command=)
    for path in "$root"/*; do
        name=${path##*/}
        [[ -d "$path" && ! -L "$path" && "$name" =~ ^[0-9a-f]{40}$ ]] || continue
        [[ " $active " == *" $name "* ]] && continue
        at=$(stat -c %Y "$path/common-dir" 2>/dev/null || stat -f %m "$path/common-dir" 2>/dev/null || echo 0)
        if ((at > newest)); then newest=$at previous=$name; fi
    done
    for path in "$root"/*; do
        name=${path##*/}
        [[ -d "$path" && ! -L "$path" && "$name" =~ ^(review-)?([0-9a-f]{40})(-editor)?$ ]] || continue
        name=${BASH_REMATCH[2]}
        reason=''
        if [[ " $active " == *" $name "* ]]; then
            reason=active
        elif [[ "$name" == "$previous" ]]; then
            reason=previous
        elif [[ "$running" == *"$root/$name"* ]]; then
            reason=running
        fi
        if [[ -n "$reason" ]]; then
            printf 'keep %s %s\n' "$reason" "${path##*/}"
        else
            printf 'remove unused %s\n' "${path##*/}"
        fi
    done
}

[[ $# -ge 2 ]] || usage
mode=$1
root=$(cd "$2" && pwd -P)
shift 2
wanted=''
if [[ "$mode" == remove ]]; then
    [[ $# -ge 1 ]] || usage
    wanted=$1
    shift
elif [[ "$mode" != plan ]]; then
    usage
fi
links=()
while [[ $# -gt 0 ]]; do
    [[ "$1" == --link && $# -ge 2 ]] || usage
    links+=("$2")
    shift 2
done
((${#links[@]})) || links=("$HOME/.local/bin/aethyme-knowledge" "$HOME/.local/bin/aethyme-agent" "${root%/*}/local-v3/current")

report=$(plan)
id=$(printf '%s\n%s\n' "$root" "$report" | git hash-object --stdin)
if [[ "$mode" == plan ]]; then
    printf '%s\n' "$report"
    while read -r verb _ name; do
        [[ "$verb" == remove ]] && du -sh "$root/$name"
    done <<<"$report"
    printf 'Plan id: %s\nNothing was deleted. To delete the "remove" rows: %s remove %q %s\n' "$id" "$0" "$root" "$id"
    exit 0
fi
[[ "$wanted" == "$id" ]] || { echo 'The plan changed. Run plan again and review it.' >&2; exit 2; }
while read -r verb _ name; do
    [[ "$verb" == remove && -n "$name" ]] || continue
    # Installed bundles are read-only.
    chmod -R u+w "${root:?}/${name:?}"
    rm -rf -- "${root:?}/${name:?}"
    printf 'removed %s\n' "$name"
done <<<"$report"
