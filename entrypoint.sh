#!/bin/sh
set -eu

BASE_DIR="${BASE_DIR:-/repos}"
GIT_HTTP_PORT="${GIT_HTTP_PORT:-28740}"
MGMT_PORT="${MGMT_PORT:-28741}"

if [ -n "${GITHUB_TOKEN:-}" ] && [ -z "${GH_TOKEN:-}" ]; then
    export GH_TOKEN="${GITHUB_TOKEN}"
fi

if [ -n "${GH_TOKEN:-}" ]; then
    printf '%s\n' "${GH_TOKEN}" | gh auth login --with-token >/dev/null 2>&1 || true
    gh auth setup-git >/dev/null 2>&1 || true
fi

mkdir -p "$BASE_DIR"
chown -R www-data:www-data "$BASE_DIR"

sed \
    -e "s|__GIT_HTTP_PORT__|${GIT_HTTP_PORT}|g" \
    -e "s|__BASE_DIR__|${BASE_DIR}|g" \
    /etc/nginx/sites-available/default.conf.template \
    > /etc/nginx/sites-enabled/default.conf

spawn-fcgi -s /var/run/fcgiwrap.socket -M 666 -u www-data -g www-data -- /usr/sbin/fcgiwrap

nginx
nginx_pid=$(cat /var/run/nginx.pid)

export BASE_DIR GIT_HTTP_PORT MGMT_PORT
trap 'kill "$nginx_pid" 2>/dev/null || true' EXIT
exec git-daemon-mgmt
