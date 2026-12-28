#!/usr/bin/env bash
# Is a new program scanned on its first launch here, and what does a launch cost?
csrutil status || true
xprotect status || true
d=$(mktemp -d); cd "$d"
for i in 1 2 3 4 5; do
  printf 'int main(void){return %s-%s;}\n' "$i" "$i" > a.c && cc -o "a$i" a.c
  echo "new program $i, first launch then second:"
  { time "./a$i"; } 2>&1 | grep real; { time "./a$i"; } 2>&1 | grep real
done
echo "200 launches of one program:"; time (for _ in $(seq 200); do ./a1; done)
