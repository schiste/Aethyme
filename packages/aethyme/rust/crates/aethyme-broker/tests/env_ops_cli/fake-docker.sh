#!/bin/sh
# A stand-in for `docker`: containers are files under `c/`, one per id, whose
# content is the compose project that made them (empty for `run`). `run` keeps
# the container's name in `n/<name>` and its labels in `l/<id>`. Every call
# is appended to `calls`. A `fail-<verb>` file makes that verb fail with its
# text on stderr.
d=$(dirname "$0")
printf '%s\n' "$*" >>"$d/calls"
fail() {
    if [ -f "$d/fail-$1" ]; then
        cat "$d/fail-$1" >&2
        exit 1
    fi
}
new() {
    n=$(($(cat "$d/next" 2>/dev/null || echo 0) + 1))
    echo "$n" >"$d/next"
    id=$(printf '%064d' "$n")
    printf '%s' "$1" >"$d/c/$id"
}
case "$1" in
run)
    # `fail-half-run` fails after the container exists.
    fail run
    name=
    labels=
    while [ $# -gt 0 ]; do
        if [ "$1" = --env-file ]; then
            cp "$2" "$d/env-file"
            ls -l "$2" | cut -c1-10 >"$d/env-mode"
        fi
        if [ "$1" = --name ]; then name=$2; fi
        if [ "$1" = --label ]; then
            labels="$labels${labels:+,}\"${2%%=*}\":\"${2#*=}\""
        fi
        shift
    done
    mkdir -p "$d/n" "$d/l"
    if [ -f "$d/n/$name" ] && [ -f "$d/c/$(cat "$d/n/$name")" ]; then
        echo "docker: Error response from daemon: Conflict. The container name \"/$name\" is already in use" >&2
        exit 125
    fi
    new ""
    echo "$id" >"$d/n/$name"
    echo "$labels" >"$d/l/$id"
    fail half-run
    if [ -f "$d/run-output" ]; then cat "$d/run-output"; else echo "$id"; fi
    ;;
ps)
    fail ps
    if [ -f "$d/ps-output" ]; then
        cat "$d/ps-output"
        exit 0
    fi
    for argument in "$@"; do
        case "$argument" in
        label=com.docker.compose.project=*)
            project=${argument#label=com.docker.compose.project=}
            for file in "$d"/c/*; do
                [ -f "$file" ] || continue
                read -r owner rest <"$file" || true
                if [ "$owner" = "$project" ]; then basename "$file"; fi
            done
            ;;
        esac
    done
    ;;
container)
    # `container inspect <name>`
    fail container-inspect
    id=$(cat "$d/n/$3" 2>/dev/null)
    [ -f "$d/c/${id:-none}" ] || { echo "Error response from daemon: No such container: $3" >&2; exit 1; }
    printf '[{"Id":"%s","Config":{"Labels":{%s}}}]\n' "$id" "$(cat "$d/l/$id")"
    ;;
start)
    fail start
    [ -f "$d/c/$2" ] || { echo "Error: No such container: $2" >&2; exit 1; }
    ;;
stop)
    fail stop
    [ -f "$d/c/$2" ] || { echo "Error: No such container: $2" >&2; exit 1; }
    ;;
rm)
    fail rm
    # `sticky`: the engine reports success and keeps the container.
    [ -f "$d/sticky" ] || rm -f "$d/c/$3"
    ;;
inspect)
    fail inspect
    [ -f "$d/c/$2" ] || { echo "Error: No such object: $2" >&2; exit 1; }
    ;;
compose)
    shift
    if [ "$1" = version ]; then
        [ -n "$STANDALONE" ] || fail compose-version
        exit 0
    fi
    project=
    verb=
    while [ $# -gt 0 ]; do
        case "$1" in
        -p)
            project=$2
            shift
            ;;
        -f) shift ;;
        config | up | stop | down)
            verb=$1
            break
            ;;
        esac
        shift
    done
    case "$verb" in
    config)
        fail compose-config
        echo db
        ;;
    up)
        # The container exists before a half-way failure is reported.
        new "$project"
        fail compose-up
        ;;
    stop) fail compose-stop ;;
    down)
        fail compose-down
        for file in "$d"/c/*; do
            [ -f "$file" ] || continue
            if [ "$(cat "$file")" = "$project" ]; then rm -f "$file"; fi
        done
        ;;
    esac
    ;;
esac
exit 0
