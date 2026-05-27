use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

pub const CLONE_TIMEOUT_SEC: u64 = 600;
pub const HEALTH_PROBE_TIMEOUT_SEC: u64 = 2;

static SSH_REF_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^git@github\.com:(?P<owner>[^/]+)/(?P<repo>[^/]+?)(?:\.git)?/?$")
        .expect("valid ssh ref regex")
});
static GITHUB_REF_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:https?://)?(?:www\.)?github\.com/(?P<owner>[^/]+)/(?P<repo>[^/]+?)(?:\.git)?/?$",
    )
    .expect("valid github ref regex")
});
static SHORTHAND_REF_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(?P<owner>[^/@:]+)/(?P<repo>[^/]+?)(?:\.git)?/?$").expect("valid shorthand regex")
});
static SHA_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9a-f]{40}$").expect("valid sha regex"));

static CREATE_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

#[derive(Clone, Debug)]
pub struct Config {
    pub base_dir: PathBuf,
    pub git_http_port: u16,
    pub mgmt_port: u16,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            base_dir: PathBuf::from(
                std::env::var("BASE_DIR").unwrap_or_else(|_| "/repos".to_string()),
            ),
            git_http_port: std::env::var("GIT_HTTP_PORT")
                .unwrap_or_else(|_| "28740".to_string())
                .parse()
                .expect("GIT_HTTP_PORT must be a valid port"),
            mgmt_port: std::env::var("MGMT_PORT")
                .unwrap_or_else(|_| "28741".to_string())
                .parse()
                .expect("MGMT_PORT must be a valid port"),
        }
    }
}

#[derive(Serialize)]
pub struct HealthOkResponse {
    pub status: &'static str,
    pub git_http: &'static str,
}

#[derive(Serialize)]
pub struct HealthUnavailableResponse {
    pub status: &'static str,
    pub git_http: &'static str,
    pub detail: String,
}

#[derive(Serialize)]
pub struct ErrorResponse {
    pub error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Serialize)]
pub struct CreateRepoResponse {
    pub repo_id: String,
    pub path: String,
    pub head_sha: String,
}

fn owner_repo(owner: &str, repo: &str) -> Option<String> {
    let owner = owner.trim();
    let mut repo = repo.trim();
    if repo.ends_with(".git") {
        repo = repo.strip_suffix(".git").unwrap_or(repo);
    }
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

pub fn normalize_github_ref(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }

    if let Some(caps) = SSH_REF_RE.captures(value) {
        return owner_repo(&caps["owner"], &caps["repo"]);
    }

    if let Some(caps) = GITHUB_REF_RE.captures(value) {
        return owner_repo(&caps["owner"], &caps["repo"]);
    }

    if let Ok(parsed) = url::Url::parse(value) {
        if matches!(parsed.scheme(), "http" | "https") {
            if let Some(host) = parsed.host_str() {
                let host = host.to_ascii_lowercase();
                let host = host.strip_prefix("www.").unwrap_or(&host);
                if host == "github.com" {
                    let parts: Vec<&str> = parsed
                        .path()
                        .trim_matches('/')
                        .split('/')
                        .filter(|part| !part.is_empty())
                        .collect();
                    if parts.len() >= 2 {
                        return owner_repo(parts[0], parts[1]);
                    }
                }
            }
        }
    }

    if let Some(caps) = SHORTHAND_REF_RE.captures(value) {
        return owner_repo(&caps["owner"], &caps["repo"]);
    }

    None
}

pub fn github_token() -> Option<String> {
    std::env::var("GH_TOKEN")
        .or_else(|_| std::env::var("GITHUB_TOKEN"))
        .ok()
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

pub async fn check_git_http(git_http_port: u16) -> Option<String> {
    let url = format!(
        "http://127.0.0.1:{git_http_port}/_healthcheck.git/info/refs"
    );
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(HEALTH_PROBE_TIMEOUT_SEC))
        .build()
    {
        Ok(client) => client,
        Err(err) => return Some(err.to_string()),
    };

    match client.get(&url).send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            if status == 200 || status == 404 {
                None
            } else {
                Some(format!("unexpected status {status}"))
            }
        }
        Err(err) => {
            if let Some(status) = err.status() {
                let code = status.as_u16();
                if code == 200 || code == 404 {
                    return None;
                }
                return Some(format!("git http returned {code}"));
            }
            Some(err.to_string())
        }
    }
}

pub fn resolve_head_sha(dest: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["--git-dir", dest.to_str()?, "rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if SHA_RE.is_match(&sha) {
        Some(sha)
    } else {
        None
    }
}

fn run_command(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(args[0]);
    command
        .args(&args[1..])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("failed to spawn subprocess")
}

pub fn clone_repo(github_ref: &str, dest: &Path) -> Output {
    let dest = dest.to_str().expect("valid path");
    let has_token = github_token().is_some();

    if has_token {
        let auth_url = format!(
            "https://x-access-token:{}@github.com/{github_ref}.git",
            github_token().expect("token present")
        );
        let result = run_command(&["git", "clone", "--bare", &auth_url, dest], &[]);
        if result.status.success() {
            return result;
        }
    }

    let public_url = format!("https://github.com/{github_ref}.git");
    let public_result = run_command(&["git", "clone", "--bare", &public_url, dest], &[]);
    if public_result.status.success() {
        return public_result;
    }

    if has_token {
        return public_result;
    }

    let gh_result = run_command(
        &["gh", "repo", "clone", github_ref, dest, "--", "--bare"],
        &[],
    );
    if gh_result.status.success() {
        return gh_result;
    }

    if !public_result.stderr.is_empty() || !public_result.stdout.is_empty() {
        return public_result;
    }
    gh_result
}

fn command_output_detail(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !stdout.is_empty() {
        return stdout;
    }
    "gh repo clone failed".to_string()
}

fn remove_dir_all(path: &Path) {
    let _ = Command::new("rm").args(["-rf", path.to_str().unwrap_or("")]).status();
}

/// Refresh the default branch of an existing bare repo from upstream so the
/// caller's returned `head_sha` reflects the current upstream tip. UUID
/// branches pushed by prior workflow runs are NOT touched (we fetch only the
/// default branch by name) so the agentRun cache's stored branch refs stay
/// reachable. Best-effort: a fetch failure is logged and ignored so the
/// caller still gets the cached head_sha rather than a hard failure on
/// network/auth hiccups.
fn refresh_repo(github_ref: &str, dest: &Path) {
    let dest_str = match dest.to_str() {
        Some(s) => s,
        None => return,
    };
    let symbolic = run_command(
        &["git", "--git-dir", dest_str, "symbolic-ref", "HEAD"],
        &[],
    );
    if !symbolic.status.success() {
        return;
    }
    let symbolic_out = String::from_utf8_lossy(&symbolic.stdout).trim().to_string();
    let default_branch = symbolic_out
        .strip_prefix("refs/heads/")
        .unwrap_or(&symbolic_out)
        .to_string();
    if default_branch.is_empty() {
        return;
    }
    let public_url = format!("https://github.com/{github_ref}.git");
    let _ = run_command(
        &[
            "git",
            "--git-dir",
            dest_str,
            "remote",
            "set-url",
            "origin",
            &public_url,
        ],
        &[],
    );
    let refspec = format!("+refs/heads/{default_branch}:refs/heads/{default_branch}");
    let token = github_token();
    let fetch_result = if let Some(token) = token {
        let header = format!("http.extraheader=AUTHORIZATION: bearer {token}");
        run_command(
            &[
                "git",
                "--git-dir",
                dest_str,
                "-c",
                &header,
                "fetch",
                "origin",
                &refspec,
            ],
            &[],
        )
    } else {
        run_command(
            &[
                "git",
                "--git-dir",
                dest_str,
                "fetch",
                "origin",
                &refspec,
            ],
            &[],
        )
    };
    if !fetch_result.status.success() {
        let detail = command_output_detail(&fetch_result);
        eprintln!(
            "git-daemon: refresh fetch failed for {github_ref} ({default_branch}): {}",
            detail.chars().take(500).collect::<String>()
        );
    }
}

pub fn create_repo(config: &Config, raw_url: &str) -> Result<CreateRepoResponse, (u16, ErrorResponse)> {
    let github_ref = normalize_github_ref(raw_url).ok_or((
        400,
        ErrorResponse {
            error: "invalid_request",
            detail: Some(
                "github_url must be a GitHub repo URL or owner/repo".to_string(),
            ),
        },
    ))?;

    // Deterministic repo_id derived from the normalized github_ref so repeated
    // POSTs against the same target reuse the same repo dir. Enables the
    // agentRun cache to find branch refs pushed by prior runs of the same
    // target — without that reuse, every workflow run starts in an empty
    // repo and prior-run branch UUIDs aren't reachable.
    let repo_id = Uuid::new_v5(&Uuid::NAMESPACE_URL, github_ref.as_bytes()).to_string();
    let dest = config.base_dir.join(format!("{repo_id}.git"));

    let _guard = CREATE_LOCK.lock().expect("create lock poisoned");

    if dest.exists() {
        // Existing repo — refresh the default branch from upstream so head_sha
        // reflects current upstream HEAD. Best-effort; on fetch failure we
        // still return the cached head_sha (failure is logged to stderr).
        refresh_repo(&github_ref, &dest);
        let head_sha = resolve_head_sha(&dest).ok_or((
            500,
            ErrorResponse {
                error: "internal_error",
                detail: Some("could not resolve HEAD of existing repo".to_string()),
            },
        ))?;
        return Ok(CreateRepoResponse {
            repo_id: repo_id.clone(),
            path: format!("/{repo_id}.git"),
            head_sha,
        });
    }

    let clone_result = clone_repo(&github_ref, &dest);

    if !clone_result.status.success() {
        if dest.is_dir() {
            remove_dir_all(&dest);
        }
        let detail = command_output_detail(&clone_result);
        return Err((
            502,
            ErrorResponse {
                error: "clone_failed",
                detail: Some(detail.chars().take(2000).collect()),
            },
        ));
    }

    let dest_str = dest.to_str().expect("valid path");
    let _ = Command::new("chown")
        .args(["-R", "www-data:www-data", dest_str])
        .status();
    let _ = Command::new("git")
        .args(["--git-dir", dest_str, "config", "http.receivepack", "true"])
        .status();

    let head_sha = resolve_head_sha(&dest).ok_or_else(|| {
        remove_dir_all(&dest);
        (
            500,
            ErrorResponse {
                error: "internal_error",
                detail: Some("could not resolve HEAD of cloned repo".to_string()),
            },
        )
    })?;

    Ok(CreateRepoResponse {
        repo_id: repo_id.clone(),
        path: format!("/{repo_id}.git"),
        head_sha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_https_with_git_suffix() {
        assert_eq!(
            normalize_github_ref("https://github.com/Medium-AI/Dev.git"),
            Some("Medium-AI/Dev".to_string())
        );
    }

    #[test]
    fn test_https_without_git_suffix() {
        assert_eq!(
            normalize_github_ref("https://github.com/Medium-AI/Dev"),
            Some("Medium-AI/Dev".to_string())
        );
    }

    #[test]
    fn test_ssh_url() {
        assert_eq!(
            normalize_github_ref("git@github.com:Medium-AI/Dev.git"),
            Some("Medium-AI/Dev".to_string())
        );
    }

    #[test]
    fn test_shorthand() {
        assert_eq!(
            normalize_github_ref("Medium-AI/Dev"),
            Some("Medium-AI/Dev".to_string())
        );
    }

    #[test]
    fn test_rejects_non_github() {
        assert_eq!(normalize_github_ref("gitlab.com/foo/bar"), None);
    }

    #[test]
    fn test_rejects_empty() {
        assert_eq!(normalize_github_ref("   "), None);
    }
}
