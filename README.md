# git-daemon

Docker image that serves multiple bare Git repositories over HTTP (smart transport) and exposes a small Rust management API to register repos cloned from GitHub.

## Ports

| Port | Env | Purpose |
|------|-----|---------|
| `28740` | `GIT_HTTP_PORT` | Git HTTP remote (`git clone` / `git push`) |
| `28741` | `MGMT_PORT` | Management API |

## Environment

| Variable | Default | Description |
|----------|---------|-------------|
| `BASE_DIR` | `/repos` | Directory for bare repos (mount a volume here) |
| `GIT_HTTP_PORT` | `28740` | Git HTTP listen port |
| `MGMT_PORT` | `28741` | Management API listen port |
| `GH_TOKEN` / `GITHUB_TOKEN` | — | Passed through to `gh` for cloning private repos |

`gh` must be authenticated inside the container (env token or mounted `~/.config/gh`).

## Run

```bash
cd git-daemon
docker compose up --build -d
```

With a GitHub token:

```bash
GH_TOKEN=ghp_... docker compose up --build -d
```

### Docker outside of Docker (devcontainer)

In a devcontainer that uses [docker-outside-of-docker](https://github.com/devcontainers/features/tree/main/src/docker-outside-of-docker), `ports:` in Compose binds on the **Docker host**, not inside the devcontainer. `curl http://localhost:28741` from the devcontainer will not reach the service.

Reach the container by its bridge IP instead:

```bash
ADDR=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' git-daemon-git-daemon-1)
curl "http://${ADDR}:28741/health"
```

Or run the bundled smoke test (no host port publishing required):

```bash
./scripts/e2e-test.sh
```

## Management API

Base URL: `http://<host>:28741` (or `MGMT_PORT`).

### `GET /health`

Liveness check for the management process and the Git HTTP stack (nginx → fcgiwrap → `git-http-backend`).

**Response `200`**

```json
{ "status": "ok", "git_http": "ok" }
```

**Response `503`** (Git HTTP unreachable or misconfigured)

```json
{
  "status": "unavailable",
  "git_http": "unavailable",
  "detail": "..."
}
```

### `POST /repos`

Clone a GitHub repository into the daemon as a new bare repo with a random UUID name.

**Request**

- `Content-Type: application/json`
- Body:

```json
{
  "github_url": "https://github.com/octocat/Hello-World"
}
```

`github_url` accepts:

- HTTPS: `https://github.com/owner/repo` (optional `.git` suffix)
- SSH: `git@github.com:owner/repo` (optional `.git` suffix)
- Shorthand: `owner/repo`

**Response `201`**

```json
{
  "repo_id": "550e8400-e29b-41d4-a716-446655440000",
  "path": "/550e8400-e29b-41d4-a716-446655440000.git",
  "head_sha": "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d"
}
```

`head_sha` is the HEAD commit SHA of the freshly-cloned bare repo (the default branch's tip at clone time). Callers that need a stable diff anchor across later pushes should record it here.

Prepend your Git HTTP base URL to `path` for clone/push (e.g. `http://localhost:28740` + `path`):

```bash
git clone "http://localhost:28740${path}"
git -C <repo_id> remote -v
git -C <repo_id> push origin main
```

**Errors**

| Status | `error` | When |
|--------|---------|------|
| `400` | `invalid_request` | Missing body, invalid JSON, or invalid `github_url` |
| `404` | `not_found` | Unknown path |
| `502` | `clone_failed` | `git clone` / `gh repo clone` failed (`detail` has stderr) |
| `500` | `internal_error` | Unexpected failure (e.g. cannot resolve HEAD of cloned repo) |

Example error body:

```json
{
  "error": "clone_failed",
  "detail": "..."
}
```

## Smoke test

```bash
./scripts/e2e-test.sh
```

Set `GH_TOKEN` (or `GITHUB_TOKEN`) to exercise `POST /repos` via `gh`. Without a token, the script seeds a public repo with `git clone --bare` and still verifies Git HTTP clone/push.

### Unit tests

```bash
cargo test
```

## Example workflow

```bash
# Create a repo from GitHub
curl -sS -X POST http://localhost:28741/repos \
  -H 'Content-Type: application/json' \
  -d '{"github_url":"octocat/Hello-World"}'

# Clone and push
PATH=$(curl -sS -X POST http://localhost:28741/repos \
  -H 'Content-Type: application/json' \
  -d '{"github_url":"octocat/Hello-World"}' | jq -r .path)

git clone "http://localhost:28740${PATH}" /tmp/hello
cd /tmp/hello
git commit --allow-empty -m "test push"
git push origin HEAD
```

## Out of scope

- Deleting repos via the API
- Authentication on Git HTTP or management endpoints
