#!/usr/bin/env bash
# Tests every workspace crate whose name ends in `-SUFFIX`, such as `core`.
set -euo pipefail

suffix=$1
args=()
while read -r crate; do
  args+=(-p "$crate")
done < <("$(dirname "$0")/workspace-crates.sh" | grep -E -- "-$suffix\$")
if [[ ${#args[@]} -eq 0 ]]; then
  echo "error: no crate ends in -$suffix" >&2
  exit 1
fi
cargo test --locked "${args[@]}"
