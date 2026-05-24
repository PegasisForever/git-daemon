#!/usr/bin/env bash

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

PUSH=false
for arg in "$@"; do
  case $arg in
    --push) PUSH=true ;;
  esac
done

cd "$ROOT_DIR"

docker build -t pegasis0/git-daemon:latest .
if [ "$PUSH" = true ]; then
  docker push pegasis0/git-daemon:latest
fi