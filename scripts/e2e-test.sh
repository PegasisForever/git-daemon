#!/usr/bin/env bash
# End-to-end smoke test. Works from a devcontainer with docker-outside-of-docker:
# reach the service via the container bridge IP, not published host ports.
set -euo pipefail

cd "$(dirname "$0")/.."

IMAGE="${IMAGE:-git-daemon-git-daemon}"
CONTAINER="${CONTAINER:-git-daemon-e2e}"
GITHUB_URL="${GITHUB_URL:-octocat/Hello-World}"
GH_TOKEN="${GH_TOKEN:-${GITHUB_TOKEN:-}}"

docker rm -f "$CONTAINER" 2>/dev/null || true
docker build -t "$IMAGE" .

# No -p: with docker-outside-of-docker, published ports bind on the Docker host,
# not inside the devcontainer. Use the container bridge IP instead.
RUN_ARGS=()
if [[ -n "$GH_TOKEN" ]]; then
  RUN_ARGS+=(-e "GH_TOKEN=${GH_TOKEN}")
fi
docker run -d --name "$CONTAINER" "${RUN_ARGS[@]}" "$IMAGE"

cleanup() { docker rm -f "$CONTAINER" >/dev/null 2>&1 || true; }
trap cleanup EXIT

ip() {
  docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$CONTAINER"
}

echo "Waiting for container..."
for _ in $(seq 1 30); do
  addr=$(ip 2>/dev/null || true)
  if [[ -n "$addr" ]] && curl -fsS "http://${addr}:28741/health" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

ADDR=$(ip)
BASE_URL="http://${ADDR}:28740"
MGMT_URL="http://${ADDR}:28741"

echo "Container IP: $ADDR"
curl -fsS "${MGMT_URL}/health" | grep -q '"ok"'

if [[ -n "$GH_TOKEN" ]]; then
  echo "Creating repo via POST /repos (${GITHUB_URL})..."
  RESP=$(curl -fsS -X POST "${MGMT_URL}/repos" \
    -H 'Content-Type: application/json' \
    -d "{\"github_url\":\"${GITHUB_URL}\"}")
  echo "$RESP"
  REPO_PATH=$(echo "$RESP" | python3 -c 'import json,sys; print(json.load(sys.stdin)["path"].lstrip("/"))')
else
  echo "GH_TOKEN not set; seeding repo with git clone --bare (POST /repos needs gh auth)..."
  REPO_PATH="e2e-seed.git"
  docker exec "$CONTAINER" git clone --bare "https://github.com/${GITHUB_URL}.git" "/repos/${REPO_PATH}"
  docker exec "$CONTAINER" chown -R www-data:www-data "/repos/${REPO_PATH}"
  docker exec "$CONTAINER" git --git-dir="/repos/${REPO_PATH}" config http.receivepack true
fi

CLONE_URL="${BASE_URL}/${REPO_PATH}"

WORKDIR=$(mktemp -d)
trap 'rm -rf "$WORKDIR"; cleanup' EXIT

git clone "$CLONE_URL" "$WORKDIR/repo"
cd "$WORKDIR/repo"
git config user.email "test@example.com"
git config user.name "test"
git commit --allow-empty -m "e2e push test"
git push origin HEAD

echo "E2E OK: clone and push succeeded"
