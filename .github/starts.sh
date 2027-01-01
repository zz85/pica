#!/bin/bash
# Whether a finished Pica starts, and keeps running: .github/starts.sh <program>
set -euo pipefail

folder=$(mktemp -d)
"$1" --library "$folder/library" > "$folder/said.txt" 2>&1 &
pica=$!
sleep 20
if ! kill -0 "$pica" 2> /dev/null; then
  wait "$pica" || echo "It ended with $?"
  cat "$folder/said.txt"
  exit 1
fi
kill "$pica"
cat "$folder/said.txt"
ls -l "$folder/library"
