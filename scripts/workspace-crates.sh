#!/usr/bin/env bash
# Prints the names of the workspace crates, one per line, sorted, so that the
# checks cover a new crate without being edited.
set -euo pipefail

cargo tree --locked --workspace --depth 0 --prefix none -e normal | awk 'NF { print $1 }' | sort -u
