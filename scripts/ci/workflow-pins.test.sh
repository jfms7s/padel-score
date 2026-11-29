#!/usr/bin/env bash
# Tests workflow-pins.sh: the real repo passes; tag-pinned or short-SHA actions and a digest-less
# FROM fail; SHA-pinned, local, commented and quoted uses pass.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
sha=0123456789abcdef0123456789abcdef01234567
dig=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef

check() { # check <pass|fail> <name> <root>
  local rc=0
  bash "$here/workflow-pins.sh" "$3" >/dev/null 2>&1 || rc=$?
  if [[ "$1" == pass && $rc -ne 0 ]]; then echo "FAIL: should pass: $2"; fail=1
  elif [[ "$1" == fail && $rc -eq 0 ]]; then echo "FAIL: should fail: $2"; fail=1
  else echo "ok: $2"; fi
}
scratch() { # scratch <name> <workflow-uses-line> <FROM line>; prints the root
  local d="$tmp/$1"
  mkdir -p "$d/.github/workflows"
  printf 'jobs:\n  a:\n    steps:\n%s\n' "$2" >"$d/.github/workflows/w.yml"
  printf '%s\nRUN true\n' "$3" >"$d/Dockerfile"
  echo "$d"
}
good_from="FROM docker.io/library/rust:1@sha256:$dig AS b"

check pass "real repo" "$repo"
check fail "tag-pinned action" "$(scratch tag "      - uses: actions/checkout@v4" "$good_from")"
check fail "short SHA" "$(scratch short "      - uses: actions/checkout@0123456" "$good_from")"
check fail "FROM without digest" "$(scratch nodigest "      - uses: actions/checkout@$sha" "FROM docker.io/library/rust:1 AS b")"
check fail "docker:// without digest" "$(scratch dockeruses "      - uses: docker://alpine:3" "$good_from")"
check pass "SHA-pinned and local uses" "$(scratch ok "      - uses: actions/checkout@$sha
      - uses: ./.github/actions/x" "$good_from")"
check pass "trailing comment" "$(scratch comment "      - uses: actions/checkout@$sha # v4" "$good_from")"
check pass "quoted value" "$(scratch quoted "        uses: \"actions/checkout@$sha\"" "$good_from")"
check pass "FROM earlier stage and scratch" "$(scratch stage "      - uses: ./x" "$good_from
FROM b AS c
FROM scratch")"
check pass "FROM earlier stage with different case" "$(scratch stagecase "      - uses: ./x" "FROM docker.io/library/rust:1@sha256:$dig AS Build
FROM build AS c")"
check fail "quoted key with tag-pinned action" "$(scratch quotedkey "      - \"uses\": actions/checkout@v4" "$good_from")"
check fail "single-quoted key with tag-pinned action" "$(scratch squotedkey "        'uses': actions/checkout@v4" "$good_from")"
mkdir -p "$tmp/empty"
check fail "empty root" "$tmp/empty"
exit $fail
