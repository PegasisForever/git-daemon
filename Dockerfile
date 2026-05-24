FROM rust:1-bookworm AS builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    fcgiwrap \
    git \
    nginx \
    spawn-fcgi \
    wget \
    && rm -rf /var/lib/apt/lists/*

# GitHub CLI
RUN mkdir -p -m 755 /etc/apt/keyrings \
    && wget -nv -O /tmp/githubcli.gpg https://cli.github.com/packages/githubcli-archive-keyring.gpg \
    && cp /tmp/githubcli.gpg /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
        > /etc/apt/sources.list.d/github-cli.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends gh \
    && rm -rf /var/lib/apt/lists/*

RUN rm -f /etc/nginx/sites-enabled/default \
    && mkdir -p /etc/nginx/sites-available /etc/nginx/sites-enabled

COPY nginx/default.conf.template /etc/nginx/sites-available/default.conf.template
COPY entrypoint.sh /entrypoint.sh
COPY --from=builder /build/target/release/git-daemon-mgmt /usr/local/bin/git-daemon-mgmt

RUN chmod +x /entrypoint.sh \
    && printf 'events { worker_connections 1024; }\nhttp { include /etc/nginx/sites-enabled/*; }\n' \
        > /etc/nginx/nginx.conf

ENV BASE_DIR=/repos
ENV GIT_HTTP_PORT=28740
ENV MGMT_PORT=28741

EXPOSE 28740 28741
VOLUME ["/repos"]

HEALTHCHECK --interval=5s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${MGMT_PORT}/health" || exit 1

ENTRYPOINT ["/entrypoint.sh"]
