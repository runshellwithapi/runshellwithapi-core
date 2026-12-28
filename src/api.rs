use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use crate::config::Config;
use crate::result::{self, RunStatus};
use crate::systemd::{JobState, Systemd};

struct AppState {
    token: String,
    /// One lock per job, held across "is it running?" and "start it".
    jobs: BTreeMap<String, Mutex<()>>,
    systemd: Systemd,
    results_dir: PathBuf,
}

pub fn router(config: Config, systemd: Systemd, results_dir: PathBuf) -> Router {
    let state = Arc::new(AppState {
        token: config.token,
        jobs: config
            .jobs
            .into_iter()
            .map(|name| (name, Mutex::new(())))
            .collect(),
        systemd,
        results_dir,
    });
    Router::new()
        .route("/jobs/{name}", get(job_status).post(start_job))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .route("/healthz", get(|| async { Json(json!({"ok": true})) }))
        .with_state(state)
}

enum ApiError {
    Unauthorized,
    UnknownJob,
    StartFailed,
    StatusFailed,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            Self::UnknownJob => (StatusCode::NOT_FOUND, "unknown_job"),
            Self::StartFailed => (StatusCode::INTERNAL_SERVER_ERROR, "start_failed"),
            Self::StatusFailed => (StatusCode::INTERNAL_SERVER_ERROR, "status_failed"),
        };
        (status, Json(json!({"error": code}))).into_response()
    }
}

async fn authenticate(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
    let authorized = token.is_some_and(|t| t.ct_eq(state.token.as_bytes()).into());
    if !authorized {
        warn!(method = %request.method(), "rejected request without a valid token");
        return Err(ApiError::Unauthorized);
    }
    Ok(next.run(request).await)
}

async fn start_job(
    State(state): State<Arc<AppState>>,
    Path(job): Path<String>,
) -> Result<Response, ApiError> {
    let lock = state.jobs.get(&job).ok_or(ApiError::UnknownJob)?;
    // One deadline for waiting and starting together, so that callers do not
    // queue up behind each other's timeouts when systemctl hangs.
    tokio::time::timeout(state.systemd.timeout, start_if_idle(&state, &job, lock))
        .await
        .unwrap_or_else(|_| {
            error!(job, "timed out starting job");
            Err(ApiError::StartFailed)
        })
}

async fn start_if_idle(
    state: &AppState,
    job: &str,
    lock: &Mutex<()>,
) -> Result<Response, ApiError> {
    let _guard = lock.lock().await;

    let current = state
        .systemd
        .state(job)
        .await
        .map_err(|e| status_failed(job, e))?;
    let busy = current == JobState::Running;
    if busy {
        info!(job, "busy");
    } else {
        state.systemd.start(job).await.map_err(|e| {
            error!(job, error = %e, "could not start job");
            ApiError::StartFailed
        })?;
        info!(job, "accepted");
    }

    let status = if busy {
        StatusCode::CONFLICT
    } else {
        StatusCode::ACCEPTED
    };
    let body = json!({
        "accepted": !busy,
        "job": job,
        "is_running": true,
        "status": "running",
    });
    Ok((status, Json(body)).into_response())
}

async fn job_status(
    State(state): State<Arc<AppState>>,
    Path(job): Path<String>,
) -> Result<Response, ApiError> {
    if !state.jobs.contains_key(&job) {
        return Err(ApiError::UnknownJob);
    }
    let current = state
        .systemd
        .state(&job)
        .await
        .map_err(|e| status_failed(&job, e))?;
    let is_running = current == JobState::Running;

    // Read the result only after seeing the job stopped: it is written just
    // before that, so reading first could return the run before this one.
    let last_run = if is_running {
        None
    } else {
        result::read(&state.results_dir, &job).map_err(|e| status_failed(&job, e))?
    };
    let recorded_failure = last_run
        .as_ref()
        .is_some_and(|run| run.status != RunStatus::Success);
    if current == JobState::Failed && !recorded_failure {
        // ExecStopPost could not record the latest run, e.g. on a full disk.
        let e = io::Error::other("the latest run failed but its result was not recorded");
        return Err(status_failed(&job, e));
    }
    let status = match &last_run {
        _ if is_running => "running",
        None => "never_run",
        Some(run) => match run.status {
            RunStatus::Success => "success",
            RunStatus::Failed => "failed",
            RunStatus::Timeout => "timeout",
        },
    };
    Ok(Json(json!({
        "job": job,
        "is_running": is_running,
        "status": status,
        "exit_code": last_run.as_ref().and_then(|run| run.exit_code),
        "finished_at": last_run.as_ref().map(|run| run.finished_at),
    }))
    .into_response())
}

fn status_failed(job: &str, error: io::Error) -> ApiError {
    error!(job, %error, "could not read job status");
    ApiError::StatusFailed
}
