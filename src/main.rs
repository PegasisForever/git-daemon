use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use git_daemon_mgmt::{
    Config, ErrorResponse, HealthOkResponse, HealthUnavailableResponse, CLONE_TIMEOUT_SEC,
    check_git_http, create_repo,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

#[derive(Clone)]
struct AppState {
    config: Config,
}

async fn health(State(state): State<Arc<AppState>>) -> Response {
    match check_git_http(state.config.git_http_port).await {
        None => (
            StatusCode::OK,
            Json(HealthOkResponse {
                status: "ok",
                git_http: "ok",
            }),
        )
            .into_response(),
        Some(detail) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthUnavailableResponse {
                status: "unavailable",
                git_http: "unavailable",
                detail,
            }),
        )
            .into_response(),
    }
}

async fn create_repo_handler(
    State(state): State<Arc<AppState>>,
    body: Bytes,
) -> Response {
    if body.is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            ErrorResponse {
                error: "invalid_request",
                detail: Some("missing body".to_string()),
            },
        );
    }

    let parsed: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                ErrorResponse {
                    error: "invalid_request",
                    detail: Some("invalid JSON".to_string()),
                },
            );
        }
    };

    let Some(raw_url) = parsed
        .get("github_url")
        .and_then(|value| value.as_str())
    else {
        return json_error(
            StatusCode::BAD_REQUEST,
            ErrorResponse {
                error: "invalid_request",
                detail: Some("github_url is required".to_string()),
            },
        );
    };

    let config = state.config.clone();
    let raw_url = raw_url.to_string();
    let create_result = tokio::time::timeout(
        Duration::from_secs(CLONE_TIMEOUT_SEC),
        tokio::task::spawn_blocking(move || create_repo(&config, &raw_url)),
    )
    .await;

    match create_result {
        Ok(Ok(Ok(response))) => (StatusCode::CREATED, Json(response)).into_response(),
        Ok(Ok(Err((status, error)))) => json_error(
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            error,
        ),
        Ok(Err(_)) | Err(_) => json_error(
            StatusCode::BAD_GATEWAY,
            ErrorResponse {
                error: "clone_failed",
                detail: Some("clone timed out".to_string()),
            },
        ),
    }
}

async fn not_found() -> Response {
    json_error(
        StatusCode::NOT_FOUND,
        ErrorResponse {
            error: "not_found",
            detail: None,
        },
    )
}

fn json_error(status: StatusCode, body: ErrorResponse) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        Json(body),
    )
        .into_response()
}

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    std::fs::create_dir_all(&config.base_dir).expect("failed to create base dir");

    let state = Arc::new(AppState {
        config: config.clone(),
    });

    let app = Router::new()
        .route("/health", get(health))
        .route("/repos", post(create_repo_handler))
        .fallback(not_found)
        .with_state(state);

    let addr = format!("0.0.0.0:{}", config.mgmt_port);
    let listener = TcpListener::bind(&addr)
        .await
        .expect("failed to bind management server");
    eprintln!(
        "[mgmt] listening on 0.0.0.0:{}, repos at {}",
        config.mgmt_port,
        config.base_dir.display()
    );

    axum::serve(listener, app)
        .await
        .expect("management server failed");
}
