use std::fs;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use runshellwithapi::{api, config::Config, systemd::Systemd};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Mimics systemctl: the job is running while the `running` file exists.
const FAKE_SYSTEMCTL: &str = r#"
if [ "$1" = show ]; then
  echo LoadState=loaded
  if [ -e running ]; then echo ActiveState=activating; else echo ActiveState=inactive; fi
  echo Job=
else
  echo "$*" >> starts
  touch running
fi
"#;

struct Server {
    dir: TempDir,
    app: Router,
}

impl Server {
    fn new() -> Self {
        Self::with_systemctl(FAKE_SYSTEMCTL)
    }

    fn with_systemctl(body: &str) -> Self {
        Self::with_timeout(body, Duration::from_secs(5))
    }

    fn with_timeout(body: &str, timeout: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let systemctl = dir.path().join("systemctl");
        fs::write(dir.path().join("body"), body).unwrap();
        std::os::unix::fs::symlink(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/systemctl"),
            &systemctl,
        )
        .unwrap();
        fs::create_dir(dir.path().join("results")).unwrap();

        let config = Config::from_lookup(|name| match name {
            "PORT" => Some("8080".into()),
            "TOKEN" => Some(TOKEN.into()),
            "JOBS" => Some("haproxy".into()),
            _ => None,
        })
        .unwrap_or_else(|e| panic!("{e}"));
        let systemd = Systemd { systemctl, timeout };
        let app = api::router(config, systemd, dir.path().join("results"));
        Self { dir, app }
    }

    async fn call(&self, method: &str, path: &str, auth: Option<&str>) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(auth) = auth {
            request = request.header("authorization", auth);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn authed(&self, method: &str, path: &str) -> (StatusCode, Value) {
        self.call(method, path, Some(&format!("Bearer {TOKEN}")))
            .await
    }

    fn record(&self, line: &str) {
        fs::write(self.dir.path().join("results/haproxy"), line).unwrap();
    }

    fn set_running(&self) {
        fs::write(self.dir.path().join("running"), "").unwrap();
    }

    fn starts(&self) -> usize {
        fs::read_to_string(self.dir.path().join("starts"))
            .unwrap_or_default()
            .lines()
            .count()
    }
}

#[tokio::test]
async fn healthz_needs_no_token() {
    let response = Server::new().call("GET", "/healthz", None).await;
    assert_eq!(response, (StatusCode::OK, json!({"ok": true})));
}

#[tokio::test]
async fn rejects_missing_or_wrong_token() {
    let server = Server::new();
    let basic = format!("Basic {TOKEN}");
    let longer = format!("Bearer {TOKEN}x");
    for auth in [
        None,
        Some("Bearer fedcba9876543210fedcba9876543210"),
        Some(&basic),
        Some(&longer),
        Some("Bearer "),
    ] {
        for method in ["GET", "POST"] {
            assert_eq!(
                server.call(method, "/jobs/haproxy", auth).await,
                (StatusCode::UNAUTHORIZED, json!({"error": "unauthorized"})),
                "{method} {auth:?}"
            );
        }
    }
    assert_eq!(server.starts(), 0);
}

#[tokio::test]
async fn unknown_job_is_404_only_after_auth() {
    let server = Server::new();
    for method in ["GET", "POST"] {
        assert_eq!(
            server.authed(method, "/jobs/nope").await,
            (StatusCode::NOT_FOUND, json!({"error": "unknown_job"}))
        );
        let (status, _) = server.call(method, "/jobs/nope", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(server.starts(), 0);
}

#[tokio::test]
async fn post_starts_job() {
    let server = Server::new();
    assert_eq!(
        server.authed("POST", "/jobs/haproxy").await,
        (
            StatusCode::ACCEPTED,
            json!({"accepted": true, "job": "haproxy", "is_running": true, "status": "running"})
        )
    );
    assert_eq!(server.starts(), 1);
}

#[tokio::test]
async fn post_while_running_is_409() {
    let server = Server::new();
    server.set_running();
    assert_eq!(
        server.authed("POST", "/jobs/haproxy").await,
        (
            StatusCode::CONFLICT,
            json!({"accepted": false, "job": "haproxy", "is_running": true, "status": "running"})
        )
    );
    assert_eq!(server.starts(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_posts_start_once() {
    let server = std::sync::Arc::new(Server::new());
    let calls: Vec<_> = (0..10)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { server.authed("POST", "/jobs/haproxy").await.0 })
        })
        .collect();
    let mut accepted = 0;
    for call in calls {
        match call.await.unwrap() {
            StatusCode::ACCEPTED => accepted += 1,
            status => assert_eq!(status, StatusCode::CONFLICT),
        }
    }
    assert_eq!(accepted, 1);
    assert_eq!(server.starts(), 1);
}

#[tokio::test]
async fn get_reports_each_state() {
    let server = Server::new();
    let get = || server.authed("GET", "/jobs/haproxy");

    assert_eq!(
        get().await,
        (
            StatusCode::OK,
            json!({"job":"haproxy","is_running":false,"status":"never_run","exit_code":null,"finished_at":null})
        )
    );
    for (line, status, exit_code) in [
        ("success exited 0 1798468665\n", "success", json!(0)),
        ("exit-code exited 7 1798468665\n", "failed", json!(7)),
        ("timeout killed TERM 1798468665\n", "timeout", Value::Null),
    ] {
        server.record(line);
        assert_eq!(
            get().await.1,
            json!({"job":"haproxy","is_running":false,"status":status,"exit_code":exit_code,"finished_at":1798468665})
        );
    }
    // The previous result must not show through while a new run is in progress.
    server.set_running();
    assert_eq!(
        get().await.1,
        json!({"job":"haproxy","is_running":true,"status":"running","exit_code":null,"finished_at":null})
    );
}

#[tokio::test]
async fn systemctl_failure_is_generic_500() {
    let server = Server::with_systemctl(
        r#"[ "$1" = show ] && { echo LoadState=loaded; echo ActiveState=inactive; echo Job=; exit; }
echo secret-detail >&2; exit 1"#,
    );
    assert_eq!(
        server.authed("POST", "/jobs/haproxy").await,
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "start_failed"})
        )
    );
}

#[tokio::test]
async fn status_problems_are_500() {
    let expected = (
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "status_failed"}),
    );

    let corrupt = Server::new();
    corrupt.record("garbage");
    assert_eq!(corrupt.authed("GET", "/jobs/haproxy").await, expected);

    let missing = Server::with_systemctl("echo LoadState=not-found; echo ActiveState=inactive");
    assert_eq!(missing.authed("GET", "/jobs/haproxy").await, expected);
    assert_eq!(missing.authed("POST", "/jobs/haproxy").await, expected);
}

/// If the result could not be written (disk full), the file still describes an
/// older run. systemd remembering a failure is what gives that away.
#[tokio::test]
async fn stale_result_after_failed_run_is_500() {
    let server = Server::with_systemctl(
        "echo LoadState=loaded; echo ActiveState=failed; echo Result=exit-code; echo Job=",
    );
    let expected = (
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "status_failed"}),
    );
    assert_eq!(server.authed("GET", "/jobs/haproxy").await, expected);
    server.record("success exited 0 1798468665\n");
    assert_eq!(server.authed("GET", "/jobs/haproxy").await, expected);

    server.record("exit-code exited 7 1798468665\n");
    let (status, body) = server.authed("GET", "/jobs/haproxy").await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("failed"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hung_systemctl_does_not_queue_up_callers() {
    let server = std::sync::Arc::new(Server::with_timeout(
        "exec sleep 60",
        Duration::from_millis(400),
    ));
    let begun = std::time::Instant::now();
    let calls: Vec<_> = (0..5)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { server.authed("POST", "/jobs/haproxy").await.0 })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await.unwrap(), StatusCode::INTERNAL_SERVER_ERROR);
    }
    // One after another they would need 2 s.
    assert!(
        begun.elapsed() < Duration::from_millis(1200),
        "{:?}",
        begun.elapsed()
    );
}
