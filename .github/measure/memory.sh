#!/usr/bin/env bash
# Memory, load and compiler size every 15 seconds.
while :; do
  gb=$(ps -Ao rss,comm | awk '/rustc/ {s += $1} END {printf "%.1f", s / 1048576}')
  echo "MEM $(date -u +%T) swap: $(sysctl -n vm.swapusage) load: $(sysctl -n vm.loadavg) rustc_gb: $gb"
  sleep 15
done
