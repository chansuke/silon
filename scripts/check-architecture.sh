#!/usr/bin/env bash
# Checks the boundaries from AGENTS.md: pure crates and engines link neither
# gpui nor tokio, silon-introspect links no gpui, silon-gpui without `introspect` links
# neither silon-introspect nor axum, silon-ui links no silon-introspect,
# silon-mcp links neither gpui nor other Silon crates (it only speaks HTTP),
# an app built without the `introspect` feature links no axum, no app links
# rmcp, app views take colors from silon-ui tokens instead of raw color
# literals, and app screens use FeatureView + FeatureRoot instead of manual
# gpui::Render impls.
set -euo pipefail

status=0

forbid() {
  local package=$1 pattern=$2
  local extra_args=("${@:3}")
  local found
  found=$(cargo tree --locked -p "$package" -e normal --prefix none "${extra_args[@]}" |
    grep -E "^($pattern) v" | sort -u || true)
  if [[ -n $found ]]; then
    echo "error: $package depends on forbidden crates:" >&2
    while read -r crate; do echo "  $crate" >&2; done <<<"$found"
    status=1
  else
    echo "ok: $package has no ${pattern//|/, }"
  fi
}

crates=$("$(dirname "$0")/workspace-crates.sh")

# Each crate has a rule below by its name.
unruled=$(grep -vE '^(silon-(introspect|gpui|ui|mcp)|.+-(core|engine|app))$' <<<"$crates" || true)
if [[ -n $unruled ]]; then
  echo "error: crates with no boundary rule; name them <app>-core, <app>-engine or <app>-app:" >&2
  while read -r crate; do echo "  $crate" >&2; done <<<"$unruled"
  status=1
fi

while read -r crate; do
  forbid "$crate" 'gpui|tokio' --all-features
done < <(grep -E -- '-(core|engine)$' <<<"$crates")
forbid silon-introspect 'gpui' --all-features
forbid silon-gpui 'silon-introspect|axum'
forbid silon-ui 'silon-introspect' --all-features
forbid silon-mcp 'gpui|silon-core|silon-gpui|silon-introspect|silon-ui' --all-features
while read -r crate; do
  forbid "$crate" 'axum'
  forbid "$crate" 'rmcp' --all-features
done < <(grep -E -- '-app$' <<<"$crates")

raw_colors=$(grep -rnE '\b(rgb|rgba|hsla)\(' examples/*/*-app/src || true)
if [[ -n $raw_colors ]]; then
  echo "error: app sources use raw colors; use silon-ui tokens instead:" >&2
  while read -r line; do echo "  $line" >&2; done <<<"$raw_colors"
  status=1
else
  echo "ok: app sources use no raw colors"
fi

manual_render=$(grep -rnE 'impl.*Render\b.*for' examples/*/*-app/src || true)
if [[ -n $manual_render ]]; then
  echo "error: app sources implement Render manually; use FeatureView + FeatureRoot instead:" >&2
  while read -r line; do echo "  $line" >&2; done <<<"$manual_render"
  status=1
else
  echo "ok: app sources have no manual Render impls"
fi

exit "$status"
