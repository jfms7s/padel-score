#!/usr/bin/env bash
# Waits until a running container reports Docker health "healthy".
# Usage: wait-healthy.sh <container> [timeout-seconds, default 60]
#
# The image is distroless (no shell inside), so this reads the status of the image's own
# HEALTHCHECK (`padel-score healthcheck`) instead of exec-ing into the container.
# Prints the container state and logs, then exits 1, if it turns unhealthy, exits or times out.
set -eu

name="${1:?usage: wait-healthy.sh <container> [timeout-seconds]}"
timeout="${2:-60}"

fail() {
  echo "$1" >&2
  docker inspect -f '{{json .State}}' "$name" >&2 || true
  docker logs "$name" >&2 || true
  exit 1
}

for _ in $(seq "$timeout"); do
  running=$(docker inspect -f '{{.State.Running}}' "$name")
  [ "$running" = true ] || fail "container $name is not running"
  status=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name")
  case "$status" in
    healthy) echo "$name is healthy"; exit 0 ;;
    unhealthy) fail "container $name is unhealthy" ;;
    none) fail "container $name has no healthcheck" ;;
  esac
  sleep 1
done
fail "container $name not healthy after ${timeout}s"
