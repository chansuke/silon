#!/usr/bin/env bash
# Checks that the jobs in mutants.yml test every mutant once: each crate except
# silon-ui and the *-app crates is in one list of packages, and the jobs with
# that list have every shard. Takes another workflow file for testing.
set -euo pipefail

workflow=${1:-.github/workflows/mutants.yml}
status=0

fail() {
  echo "error: $1" >&2
  status=1
}

# One "shard package..." line for each job.
jobs=$(sed -nE 's|^ +- \{ name: [^,]+, shard: ([0-9]+/[0-9]+), packages: ([^,}]+) \}$|\1 \2|p' "$workflow")
if [[ $(grep -cE '^ +- \{? ?name: [^,]+, shard:' "$workflow") -ne $(grep -c . <<<"$jobs") ]]; then
  fail "$workflow has a job this script cannot read"
fi

crates=$(cargo tree --locked --workspace --depth 0 --prefix none -e normal | awk 'NF { print $1 }' | sort -u)
expected=$(grep -vE '^silon-ui$|-app$' <<<"$crates")
listed=$(cut -d' ' -f2- <<<"$jobs" | tr ' ' '\n' | sort -u)

while read -r crate; do
  fail "$crate has no job in $workflow"
done < <(comm -23 <(echo "$expected") <(echo "$listed") | grep . || true)
while read -r crate; do
  fail "$crate in $workflow is not a crate to mutate"
done < <(comm -13 <(echo "$expected") <(echo "$listed") | grep . || true)

# A crate in two lists would be tested twice.
while read -r crate; do
  fail "$crate is in more than one list of packages"
done < <(cut -d' ' -f2- <<<"$jobs" | sort -u | tr ' ' '\n' | sort | uniq -d)

while read -r packages; do
  shards=$(while read -r shard list; do
    if [[ $list == "$packages" ]]; then echo "$shard"; fi
  done <<<"$jobs" | sort)
  count=$(head -n 1 <<<"$shards")
  count=${count#*/}
  wanted=$(for ((i = 0; i < count; i++)); do echo "$i/$count"; done | sort)
  if [[ $shards != "$wanted" ]]; then
    fail "$packages needs shards ${wanted//$'\n'/, } but has ${shards//$'\n'/, }"
  fi
done < <(cut -d' ' -f2- <<<"$jobs" | sort -u)

if [[ $status -eq 0 ]]; then
  echo "ok: the jobs in $workflow test every mutant once"
fi
exit "$status"
