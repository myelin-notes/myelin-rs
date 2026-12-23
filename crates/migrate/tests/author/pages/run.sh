#!/bin/sh
set -e
cd "$(dirname "$0")"
MYELIN="${MYELIN:-$HOME/Dev/myelin}"
out=$(mktemp -d)
trap 'rm -r "$out"' EXIT
for name in normalize anchors; do
  NODE_PATH="$MYELIN/node_modules:$MYELIN/packages/editor/node_modules" "$MYELIN/node_modules/.bin/esbuild" "$name.ts" --bundle --platform=node --alias:myelin="$MYELIN" --tsconfig="$MYELIN/tsconfig.json" --define:import.meta.env="{}" --outfile="$out/$name.cjs" --log-level=warning
  node "$out/$name.cjs"
done
