#!/usr/bin/env bash
# CI check (GitHub Actions): everything the build pulls in is pinned to an immutable reference.
# Every `uses:` in .github/workflows/*.yml|*.yaml is a local path (./...) or ends in @<40-hex commit
# SHA> (docker:// uses need @sha256:<64-hex>), and every Dockerfile FROM carries @sha256:<64-hex>
# (FROM scratch and FROM <earlier stage> are exempt). Usage: workflow-pins.sh [repo-root]
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/../.." && pwd)}"
bad=0
checked=0

offend() { # offend <file:line> <text>
  [ "$bad" -gt 0 ] || echo "workflow-pins: these references aren't pinned to a full SHA or digest:" >&2
  echo "  $1: $2" >&2
  bad=$((bad + 1))
}

shopt -s nullglob
for f in "$root"/.github/workflows/*.yml "$root"/.github/workflows/*.yaml; do
  n=0
  while IFS= read -r line || [ -n "$line" ]; do
    n=$((n + 1))
    [[ "$line" =~ ^[[:space:]]*(-[[:space:]]+)?([\"\']?)uses([\"\']?):[[:space:]]*(.*)$ ]] || continue
    val="${BASH_REMATCH[4]}"
    if [[ "$val" =~ ^\"([^\"]*)\" ]] || [[ "$val" =~ ^\'([^\']*)\' ]]; then
      val="${BASH_REMATCH[1]}"
    else
      val="${val%%[[:space:]]#*}"
      val="${val%"${val##*[![:space:]]}"}"
    fi
    checked=$((checked + 1))
    case "$val" in
      ./*) ;;
      docker://*) [[ "$val" =~ @sha256:[0-9a-f]{64}$ ]] || offend "${f#"$root"/}:$n" "$val" ;;
      *) [[ "$val" =~ @[0-9a-f]{40}$ ]] || offend "${f#"$root"/}:$n" "$val" ;;
    esac
  done <"$f"
done

df="$root/Dockerfile"
if [ -f "$df" ]; then
  n=0
  stages=" "
  while IFS= read -r line || [ -n "$line" ]; do
    n=$((n + 1))
    [[ "$line" =~ ^[[:space:]]*[Ff][Rr][Oo][Mm][[:space:]]+(.*)$ ]] || continue
    rest="${BASH_REMATCH[1]}"
    read -r -a words <<<"$rest"
    img=""
    for w in "${words[@]}"; do
      case "$w" in --*) ;; *) img="$w"; break ;; esac
    done
    alias=""
    for i in "${!words[@]}"; do
      if [[ "${words[$i]}" =~ ^[Aa][Ss]$ ]]; then alias="${words[$((i + 1))]:-}"; fi
    done
    lc_img="${img,,}"
    if [ "$lc_img" != scratch ] && [[ "$stages" != *" $lc_img "* ]]; then
      checked=$((checked + 1))
      [[ "$img" =~ @sha256:[0-9a-f]{64}$ ]] || offend "Dockerfile:$n" "$img"
    fi
    [ -z "$alias" ] || stages="$stages${alias,,} "
  done <"$df"
fi

if [ "$checked" -eq 0 ]; then
  echo "workflow-pins: found no references to check under $root (missing .github/workflows?)" >&2
  exit 1
fi
if [ "$bad" -gt 0 ]; then
  echo "workflow-pins: $bad of $checked failed. Pin actions to a commit SHA and images to an index digest." >&2
  exit 1
fi
echo "workflow-pins: $checked reference(s), all pinned"
