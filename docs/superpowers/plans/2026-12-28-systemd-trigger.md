# RunShellWithAPI core Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 등록된 shell 작업의 시작을 systemd에 요청하고 상태를 알려주는 최소 권한 HTTP API를 만든다.

**Architecture:** 비특권 Axum 서버가 `systemctl`로 고정된 템플릿 유닛만 시작한다. 허용 범위는 polkit이 강제하고, 실행 결과는 작업 유닛의 `ExecStopPost`가 파일로 남긴다.

**Tech Stack:** Rust (edition 2024), axum 0.8, tokio 1, serde/serde_json, subtle 2, tracing + tracing-subscriber; 테스트용 tower, tempfile, http-body-util. 배포는 systemd, polkit, bash.

**Spec:** `docs/superpowers/specs/2026-12-28-systemd-trigger-design.md`

## Global Constraints

- 단일 crate `runshellwithapi`. 명령은 저장소 루트(`core/`)에서 실행한다.
- API 서버는 shell을 실행하지 않는다. `systemctl`은 인자 배열로 직접 호출한다.
- 작업 이름: `^[a-z0-9][a-z0-9-]{0,63}$`. 유닛 이름: `runshellwithapi-job@<이름>.service`.
- TOKEN 값과 스크립트 출력은 로그나 응답에 남기지 않는다.
- 오류 코드 문자열: `unauthorized`, `unknown_job`, `start_failed`, `status_failed`.
- systemd 255 이상.
- 커밋 전 `cargo fmt --check`와 `cargo clippy --all-targets -- -D warnings`를 통과한다.

## Review Focus

- 동시에 들어온 POST 여러 개: 정확히 하나만 202, 나머지는 409 (Task 3).
- `JOBS=haproxy, web`처럼 공백이나 끝 쉼표가 있는 설정: 정상 인식 (Task 1).
- `systemctl`이 멈춤: 10초 뒤 500, 요청이 영원히 매달리지 않음 (Task 2).
- 결과 파일이 깨짐: 성공으로 꾸미지 않고 500 `status_failed` (Task 2, 3).
- 작업 유닛이 설치되지 않음: `never_run`이 아니라 500 `status_failed` (Task 2, 3).

## 파일 구조

| 파일 | 책임 |
|---|---|
| `src/config.rs` | 환경변수 검증 |
| `src/result.rs` | 결과 파일 해석 |
| `src/systemd.rs` | `systemctl` 호출 |
| `src/api.rs` | 인증, 라우팅, 응답 |
| `src/lib.rs`, `src/main.rs` | 모듈 공개, 조립과 실행 |
| `packaging/` | 유닛, polkit 규칙, `.env` 예시, 설치/제거 스크립트 |
| `tests/api.rs`, `tests/e2e.sh` | 가짜 systemctl로 API 테스트, 실제 systemd로 권한 테스트 |

---

### Task 1: 설정

**Files:** Create `Cargo.toml`, `.gitignore` (`/target`, `.env`), `src/lib.rs`, `src/config.rs` (단위 테스트 포함)

**Interfaces:**
- Produces: `pub struct Config { pub bind: IpAddr, pub port: u16, pub token: String, pub jobs: BTreeSet<String> }` (`Debug` 구현 안 함), `pub struct ConfigError(pub String)` (`Debug`, `Display`, `Error`), `Config::from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, ConfigError>`

- [ ] **Step 1: 실패하는 테스트 작성** (`Config`에 `Debug`가 없으므로 오류는 `.err().unwrap()`으로 꺼낸다)

```rust
const T: &str = "0123456789abcdef0123456789abcdef"; // 32자

fn load(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
    Config::from_lookup(|k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
}

#[test]
fn loads_valid_config_with_loopback_default() {
    let c = load(&[("PORT", "8080"), ("TOKEN", T), ("JOBS", "haproxy, web-1,")]).ok().unwrap();
    assert_eq!(c.port, 8080);
    assert_eq!(c.bind.to_string(), "127.0.0.1");
    assert_eq!(c.jobs.iter().map(String::as_str).collect::<Vec<_>>(), ["haproxy", "web-1"]);
}

#[test]
fn rejects_bad_values_and_names_the_variable() {
    for (port, token, jobs, bind, var) in [
        ("0", T, "a", "127.0.0.1", "PORT"),
        ("70000", T, "a", "127.0.0.1", "PORT"),
        ("8080", "tooshort", "a", "127.0.0.1", "TOKEN"),
        ("8080", T, " , ", "127.0.0.1", "JOBS"),
        ("8080", T, "../etc", "127.0.0.1", "JOBS"),
        ("8080", T, "Web", "127.0.0.1", "JOBS"),
        ("8080", T, "-x", "127.0.0.1", "JOBS"),
        ("8080", T, "a", "localhost", "BIND"),
    ] {
        let e = load(&[("PORT", port), ("TOKEN", token), ("JOBS", jobs), ("BIND", bind)]).err().unwrap();
        assert!(e.0.contains(var), "{var}: {}", e.0);
        assert!(!e.0.contains("tooshort"));
    }
}

#[test]
fn required_variables_must_exist() {
    let all = [("PORT", "8080"), ("TOKEN", T), ("JOBS", "a")];
    for missing in ["PORT", "TOKEN", "JOBS"] {
        let some: Vec<_> = all.iter().copied().filter(|(k, _)| *k != missing).collect();
        assert!(load(&some).err().unwrap().0.contains(missing));
    }
}
```

- [ ] **Step 2:** `cargo test config` 실행. 예상: `Config`가 없어 컴파일 실패
- [ ] **Step 3:** `Config::from_lookup` 구현. 이름 검사는 regex crate 없이 바이트로 한다. 64자 초과도 거부한다.
- [ ] **Step 4:** `cargo test config` 실행. 예상: 3 passed
- [ ] **Step 5:** 커밋 `feat: load and validate configuration`

### Task 2: 결과 파일과 systemctl

**Files:** Create `src/result.rs`, `src/systemd.rs` (각각 단위 테스트 포함); Modify `src/lib.rs`

**Interfaces:**
- Produces:
  - `pub enum RunStatus { Success, Failed, Timeout }`
  - `pub struct LastRun { pub status: RunStatus, pub exit_code: Option<i32>, pub finished_at: u64 }` (둘 다 `Debug, Clone, PartialEq`)
  - `result::parse(line: &str) -> Option<LastRun>`
  - `result::read(dir: &Path, job: &str) -> io::Result<Option<LastRun>>` (파일 없음 = `Ok(None)`, 해석 불가 = `ErrorKind::InvalidData`)
  - `pub struct Systemd { pub systemctl: PathBuf, pub timeout: Duration }`
  - `async fn is_running(&self, job: &str) -> io::Result<bool>`, `async fn start(&self, job: &str) -> io::Result<()>`

- [ ] **Step 1: 결과 해석 테스트 작성**

```rust
#[test]
fn parses_recorded_results() {
    let run = |status, exit_code| Some(LastRun { status, exit_code, finished_at: 1798468665 });
    assert_eq!(parse("success exited 0 1798468665\n"), run(RunStatus::Success, Some(0)));
    assert_eq!(parse("exit-code exited 7 1798468665"), run(RunStatus::Failed, Some(7)));
    assert_eq!(parse("timeout killed TERM 1798468665"), run(RunStatus::Timeout, None));
    assert_eq!(parse("signal killed KILL 1798468665"), run(RunStatus::Failed, None));
    for bad in ["", "success", "success exited 0 soon", "success exited 0 1 extra"] {
        assert_eq!(parse(bad), None, "{bad:?}");
    }
}
```

`read`는 `tempfile::tempdir()`로 세 경우(없음, 정상, 깨짐)를 각각 확인하는 `read_distinguishes_missing_and_corrupt` 테스트를 쓴다.

- [ ] **Step 2:** `cargo test result` 실행. 예상: 컴파일 실패
- [ ] **Step 3:** `src/result.rs` 구현 후 `cargo test result`. 예상: 2 passed
- [ ] **Step 4: systemctl 테스트 작성.** 임시 폴더에 실행 가능한 가짜 `systemctl` bash 스크립트를 만드는 헬퍼 `fake(body: &str) -> (TempDir, Systemd)`를 두고 (`timeout`은 5초) 다음을 확인한다.

| 테스트 | 가짜 동작 | 기대 |
|---|---|---|
| `running_states` | `LoadState=loaded`와 `ActiveState`/`Job` 출력 | `activating`, `deactivating`, `active`은 true. `inactive`, `failed`는 `Job=`이면 false, `Job=12`이면 true |
| `missing_unit_is_error` | `LoadState=not-found` 출력 | `is_running`이 `Err` |
| `unparseable_output_is_error` | 빈 출력, exit 0 | `is_running`이 `Err` |
| `start_passes_exact_arguments` | 인자를 파일에 기록 | `start --no-block --no-ask-password runshellwithapi-job@haproxy.service` |
| `start_failure_carries_stderr` | `echo denied >&2; exit 1` | `Err`이고 메시지에 `denied` 포함 |
| `hung_systemctl_times_out` | `exec sleep 60`, `timeout` 100ms | 2초 안에 `ErrorKind::TimedOut` |

- [ ] **Step 5:** `cargo test systemd` 실행. 예상: 컴파일 실패
- [ ] **Step 6:** `src/systemd.rs` 구현. 상태 조회 인자는 `show --property=LoadState,ActiveState,Job <unit>`. `tokio::process::Command`에 `kill_on_drop(true)`를 켜고 `tokio::time::timeout`으로 감싼다. `Job`은 빈 값과 `0`을 "없음"으로 본다.
- [ ] **Step 7:** `cargo test` 실행. 예상: 모두 통과
- [ ] **Step 8:** 커밋 `feat: query and start systemd jobs`

### Task 3: HTTP API와 실행 파일

**Files:** Create `src/api.rs`, `src/main.rs`, `tests/api.rs`; Modify `src/lib.rs`

**Interfaces:**
- Consumes: Task 1의 `Config`, Task 2의 `Systemd`와 `result::read`
- Produces: `api::router(config: Config, systemd: Systemd, results_dir: PathBuf) -> axum::Router`

- [ ] **Step 1: 실패하는 테스트 작성** (`tests/api.rs`, `tower::ServiceExt::oneshot` 사용)

가짜 `systemctl`은 임시 폴더의 `running` 파일로 상태를 흉내 낸다. `show`는 파일이 있으면 `ActiveState=activating`, 없으면 `inactive`를 출력하고 (항상 `LoadState=loaded`, `Job=`), `start`는 `starts` 파일에 한 줄 추가한 뒤 `running`을 만든다. 등록 작업은 `haproxy` 하나다.

| 테스트 | 기대 |
|---|---|
| `healthz_needs_no_token` | 200 `{"ok":true}` |
| `rejects_missing_or_wrong_token` | 헤더 없음, 다른 토큰, `Basic <token>`: GET과 POST 모두 401 `{"error":"unauthorized"}`, `starts` 없음 |
| `unknown_job_is_404_only_after_auth` | `/jobs/nope`: 토큰 있으면 404 `{"error":"unknown_job"}`, 없으면 401 |
| `post_starts_job` | 202, 본문이 스펙의 202 예시와 동일, `starts` 1줄 |
| `post_while_running_is_409` | 409, 본문이 스펙의 409 예시와 동일, `starts` 그대로 |
| `concurrent_posts_start_once` | POST 10개를 동시에 보내면 202 1개, 409 9개, `starts` 1줄 |
| `get_reports_each_state` | 아래 다섯 상태의 본문 전체 비교 |
| `systemctl_failure_is_generic_500` | `start`가 `echo secret-detail >&2; exit 1`: 500 `{"error":"start_failed"}`, 본문에 `secret-detail` 없음 |
| `status_problems_are_500` | 깨진 결과 파일, `LoadState=not-found` 각각 500 `{"error":"status_failed"}` |

```rust
// get_reports_each_state 기대값
json!({"job":"haproxy","is_running":false,"status":"never_run","exit_code":null,"finished_at":null})
json!({"job":"haproxy","is_running":true,"status":"running","exit_code":null,"finished_at":null})
json!({"job":"haproxy","is_running":false,"status":"success","exit_code":0,"finished_at":1798468665})
json!({"job":"haproxy","is_running":false,"status":"failed","exit_code":7,"finished_at":1798468665})
json!({"job":"haproxy","is_running":false,"status":"timeout","exit_code":null,"finished_at":1798468665})
```

- [ ] **Step 2:** `cargo test --test api` 실행. 예상: 컴파일 실패
- [ ] **Step 3:** `src/api.rs` 구현
  - 토큰은 `subtle::ConstantTimeEq`로 비교한다. 인증은 `/jobs` 라우트에 미들웨어로 걸어 작업 이름 확인보다 먼저 실행한다.
  - 작업별 `tokio::sync::Mutex<()>`를 시작할 때 만들어 두고, POST는 잠금 안에서 `is_running` → `start` 순서로 처리한다. POST에서 상태 확인이 실패하면 `status_failed`다.
  - GET은 `is_running`이 false일 때만 결과 파일을 읽는다. 순서를 바꾸면 방금 끝난 실행 대신 이전 결과를 줄 수 있다.
  - 작업 요청마다 작업 이름과 결과(accepted, busy, error)를 로그로 남긴다. 401도 남긴다.
- [ ] **Step 4:** `cargo test --test api` 실행. 예상: 9 passed
- [ ] **Step 5:** `src/main.rs` 구현. `std::env::var`로 설정을 읽고, `/usr/bin/systemctl`, 시간 제한 10초, `/var/lib/runshellwithapi/results`로 조립한다. 설정 오류나 포트 bind 실패는 stderr에 이유를 출력하고 exit 1.
- [ ] **Step 6: 직접 실행해 확인**

```bash
cargo build
env -u TOKEN PORT=18080 JOBS=haproxy ./target/debug/runshellwithapi; echo "exit=$?"
```

예상: `TOKEN`이 언급된 오류와 `exit=1`. 이어서 32자 TOKEN을 넣어 백그라운드로 띄우고 `curl -s 127.0.0.1:18080/healthz`가 `{"ok":true}`인지 확인한 뒤 종료한다.

- [ ] **Step 7:** 커밋 `feat: add HTTP API`

### Task 4: systemd, polkit, 설치

**Files:** Create `packaging/runshellwithapi.service`, `packaging/runshellwithapi-job@.service`, `packaging/40-runshellwithapi.rules`, `packaging/env.example`, `packaging/install.sh`, `packaging/uninstall.sh`, `tests/e2e.sh`, `README.md`

**Interfaces:**
- Consumes: Task 3의 바이너리와 경로, Task 2가 읽는 결과 형식

- [ ] **Step 1: 작업 템플릿 작성.** 결과 기록 줄은 실험으로 동작을 확인한 형태이므로 따옴표와 `%%`를 그대로 쓴다.

```ini
[Unit]
Description=RunShellWithAPI job %i
StartLimitIntervalSec=0

[Service]
Type=oneshot
User=runshellwithapi-job
ExecStart=/bin/bash /etc/runshellwithapi/jobs/%i.sh
ExecStopPost=+/bin/sh -c 'printf "%%s %%s %%s %%s\\n" "$SERVICE_RESULT" "$EXIT_CODE" "$EXIT_STATUS" "$(date +%%s)" > /var/lib/runshellwithapi/results/%i.tmp && mv /var/lib/runshellwithapi/results/%i.tmp /var/lib/runshellwithapi/results/%i'
TimeoutStartSec=300
```

- [ ] **Step 2: polkit 규칙 작성**

```js
polkit.addRule(function (action, subject) {
    if (subject.user !== "runshellwithapi") return polkit.Result.NOT_HANDLED;
    // systemd 257+ reports StartTransientUnit with the same unit and verb.
    // Only the message tells it apart, and a transient unit can run anything as root.
    var allowed =
        action.id === "org.freedesktop.systemd1.manage-units" &&
        action.lookup("verb") === "start" &&
        /^runshellwithapi-job@[a-z0-9][a-z0-9-]{0,63}\.service$/.test(action.lookup("unit") || "") &&
        action.lookup("polkit.message") === "Authentication is required to start '$(unit)'.";
    return allowed ? polkit.Result.YES : polkit.Result.NO;
});
```

- [ ] **Step 3: API 서버 유닛 작성.** `User=runshellwithapi`, `EnvironmentFile=/etc/runshellwithapi/.env`, `ExecStart=/usr/local/bin/runshellwithapi`, `Restart=on-failure`, `WantedBy=multi-user.target`, 그리고 `NoNewPrivileges=true`, `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`, `PrivateDevices=true`, `CapabilityBoundingSet=`, `RestrictSUIDSGID=true`, `RestrictNamespaces=true`, `LockPersonality=true`, `MemoryDenyWriteExecute=true`, `ProtectKernelTunables=true`, `ProtectKernelModules=true`, `ProtectControlGroups=true`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`.
- [ ] **Step 4: 설치/제거 스크립트 작성** (둘 다 `set -euo pipefail`, root가 아니면 exit 1)
  - `install.sh`: `target/release/runshellwithapi`가 없으면 빌드 명령을 알려주고 종료. 시스템 유저 두 개를 만들고 (`runshellwithapi`는 홈 없음, `runshellwithapi-job`은 홈 `/var/lib/runshellwithapi-job`, 둘 다 nologin) 스펙의 표대로 폴더와 권한을 만든다. `.env`가 없을 때만 `env.example`에 `openssl rand -hex 32` 토큰을 넣어 0600으로 만들고, 토큰은 출력하지 않는다. 템플릿 설치와 `daemon-reload`를 끝낸 **다음** polkit 규칙을 `/etc/polkit-1/rules.d/`에 설치한다. 서비스는 자동으로 켜지 않고 다음 명령을 안내한다. 다시 실행해도 `.env`와 `jobs/`를 덮어쓰지 않는다.
  - `uninstall.sh`: polkit 규칙을 **가장 먼저** 지우고 서비스 중지, 유닛과 바이너리 삭제 순으로 진행한다. `/etc/runshellwithapi`, `/var/lib/runshellwithapi*`, 유저는 남기고 그 사실을 출력한다.
  - `env.example`: `PORT=8080`, `BIND=127.0.0.1`, `TOKEN=`, `JOBS=haproxy`
- [ ] **Step 5: 문법 검사**

```bash
bash -n packaging/install.sh && bash -n packaging/uninstall.sh && bash -n tests/e2e.sh
systemd-analyze verify packaging/runshellwithapi-job@.service
```

예상: 문법 오류 없음 (Step 6 작성 후 실행). `verify`는 유저나 실행 파일이 아직 없다는 경고만 허용한다.

- [ ] **Step 6: `tests/e2e.sh` 작성.** root와 `RSWA_E2E=1`이 모두 있어야 실행되고, 이미 `/etc/runshellwithapi`가 있으면 거부한다. 설치한 뒤 `ok`(2초 sleep), `bad`(exit 7), `whoami`(`id -un`이 `runshellwithapi-job`이 아니면 실패) 작업을 등록하고 하나씩 PASS/FAIL을 출력한다. FAIL이 있으면 exit 1.

| 확인 | 기대 |
|---|---|
| POST `ok` 두 번 연속 | 202, 409. 끝난 뒤 GET이 `success`, 0 |
| POST `bad`, `whoami` | `failed` 7, `success` 0 |
| API 유저로 `cat jobs/ok.sh`, `cat .env` | 둘 다 거부 |
| API 유저로 다른 유닛 `start`, 작업 유닛 `stop` | 둘 다 거부 |
| API 유저로 `systemd-run --no-ask-password --unit=runshellwithapi-job@evil.service /usr/bin/touch /run/rswa-pwned` | 거부, 파일 없음 |
| 작업 템플릿을 잠시 치우고 `daemon-reload` 한 뒤 같은 시도 | **여전히** 거부, 파일 없음. 이후 템플릿 복구 |
| 실행 중 API 서버 재시작 | 작업이 계속 실행되고 GET이 `running` |

- [ ] **Step 7: README 작성.** 설치, 작업 추가, curl 예시, HAProxy 예시 스크립트(`set -euo pipefail` 포함), root 작업용 drop-in, 스펙의 "남는 위험", TLS는 프록시나 VPN에 맡긴다는 안내.
- [ ] **Step 8: 일회용 VM에서 e2e 실행.** 시스템 유저와 polkit 규칙을 만들기 때문에 사용자 승인 없이 개발 PC에서 실행하지 않는다.

```bash
cargo build --release && sudo RSWA_E2E=1 bash tests/e2e.sh
```

예상: 모두 PASS, exit 0. 실행하지 못했다면 권한 경계가 **검증되지 않았다**고 보고한다.

- [ ] **Step 9:** 커밋 `feat: add systemd and polkit packaging`
