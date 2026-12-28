# RunShellWithAPI core 설계

## 의도

curl 한 번으로 서버에 미리 등록된 shell 스크립트(예: HAProxy 배포)를 실행한다.
API 서버는 실행을 **요청만** 하고, 실제 실행은 관리자가 설정한 systemd가 한다.
API 서버가 완전히 뚫려도 공격자가 할 수 있는 일은 "등록된 작업 시작"뿐이어야 한다.

## 목표

- `.env`에 적은 포트로 HTTP API를 연다.
- 호출을 받으면 systemd에 작업 시작을 요청하고 바로 응답한다.
- 이미 실행 중이면 새로 실행하지 않고 `is_running: true`를 반환한다.
- 마지막 실행의 성공/실패와 exit code를 조회할 수 있다.

## 하지 않는 것

- API로 명령어, 인자, 환경변수, 경로를 받는 것. 스크립트 출력을 API로 반환하는 것 (로그는 journald).
- 첫 버전 제외: DB, 웹 UI, 대기열, 실행 이력, 전자서명, 요청 횟수 제한, TLS(리버스 프록시나 VPN이 담당).

## 검토한 방식

| 방식 | 장점 | 단점 |
|---|---|---|
| **systemd 호출 (선택)** | 권한 분리, 중복 방지, 시간 제한, 로그를 OS가 제공 | Linux + systemd 전용, polkit 규칙 필요 |
| API 서버가 직접 실행 또는 sudo | 설치가 단순 | API 서버가 뚫리면 그 권한도 넘어감 |
| 별도 root 데몬 개발 | 전자서명 검증 등 확장 가능 | systemd 기능을 root 코드로 다시 만드는 셈 |

## 구조

```
curl → runshellwithapi.service → systemd → runshellwithapi-job@haproxy.service
        (runshellwithapi 유저)                (runshellwithapi-job 유저, 작업별 변경 가능)
```

| 경로 | 소유자, 권한 | 용도 |
|---|---|---|
| `/usr/local/bin/runshellwithapi` | root 0755 | API 서버 |
| `/etc/runshellwithapi/.env` | root 0600 | 설정. systemd가 읽어 환경변수로 전달 |
| `/etc/runshellwithapi/jobs/` | root:runshellwithapi-job 0750 | 작업 스크립트 폴더. API 서버는 접근 불가 |
| `/etc/runshellwithapi/jobs/<이름>.sh` | root:runshellwithapi-job 0640 | 작업 스크립트 (`/bin/bash`로 실행) |
| `/var/lib/runshellwithapi/results/<이름>` | root 0644 | 마지막 실행 결과 |

## 설정 (.env)

| 이름 | 필수 | 규칙 |
|---|---|---|
| `PORT` | 예 | 1~65535 |
| `TOKEN` | 예 | 32자 이상 |
| `JOBS` | 예 | 쉼표로 구분, 1개 이상. 이름은 `^[a-z0-9][a-z0-9-]{0,63}$` |
| `BIND` | 아니오 | IP 주소. 기본값 `127.0.0.1` |

하나라도 잘못되면 어떤 변수가 문제인지 출력하고 시작하지 않는다. TOKEN 값은 출력하지 않는다.

## API

`/healthz` 외에는 `Authorization: Bearer <TOKEN>`이 필요하다. 요청 본문은 무시한다.

| 요청 | 응답 |
|---|---|
| `POST /jobs/{name}` | 202 `{"accepted":true,"job":"haproxy","is_running":true,"status":"running"}` |
| 〃 (이미 실행 중) | 409 `{"accepted":false,"job":"haproxy","is_running":true,"status":"running"}` |
| `GET /jobs/{name}` | 200 `{"job":"haproxy","is_running":false,"status":"success","exit_code":0,"finished_at":1798468665}` |
| `GET /healthz` | 200 `{"ok":true}` |

- `status`: `running`, `success`, `failed`, `timeout`, `never_run`.
- `exit_code`는 정상 종료했을 때만 숫자이고 그 외에는 `null`. `finished_at`은 유닉스 초이며 실행 중이거나 실행한 적이 없으면 `null`.
- 오류는 `{"error":"..."}`: 401 `unauthorized`, 404 `unknown_job`, 500 `start_failed`, 500 `status_failed`. 자세한 원인은 로그에만 남긴다.

## 실행과 상태

- 시작: `systemctl start --no-block --no-ask-password runshellwithapi-job@<이름>.service`
- 실행 중 판단: `systemctl show`의 `ActiveState`가 `inactive`/`failed`가 아니거나, 대기 중인 `Job`이 있으면 실행 중.
- 중복 방지: API 서버가 작업별 잠금 안에서 확인 후 시작한다. 그 틈에 다른 경로로 시작돼도 systemd가 한 번으로 합친다 (실험으로 확인).
- 결과: systemd는 **성공한** 작업의 결과를 종료 직후 잊는다 (실험으로 확인). 그래서 작업 유닛의 `ExecStopPost`가 결과 파일에 `<SERVICE_RESULT> <EXIT_CODE> <EXIT_STATUS> <유닉스 초>` 한 줄을 기록한다.
- 결과를 기록하지 못하면(디스크 가득 참 등) 이전 결과가 남는다. systemd가 마지막 실행을 실패로 기억하는데 결과 파일에 실패 기록이 없으면 500 `status_failed`를 반환한다.
- POST는 대기, 확인, 시작을 합쳐 10초 안에 응답한다.
- 시간 제한 300초. 초과하면 systemd가 하위 프로세스까지 종료하고 `timeout`이 된다.
- API 서버가 재시작돼도 작업은 계속 실행되고 상태도 유지된다.
- `StartLimitIntervalSec=0`: 기본값이면 짧은 시간에 여러 번 호출할 때 시작이 조용히 거부되고 이전 결과가 남는다.
- 실행 도중 서버 전원이 꺼지면 그 실행은 기록되지 않고 이전 결과가 남는다.

## 권한 경계

polkit은 `runshellwithapi` 유저에게 아래를 **모두** 만족하는 요청만 허용하고 나머지는 전부 거부한다.

1. 동작이 `org.freedesktop.systemd1.manage-units`
2. `verb`가 `start`
3. 유닛 이름이 `^runshellwithapi-job@[a-z0-9][a-z0-9-]{0,63}\.service$`
4. `polkit.message`가 정확히 `Authentication is required to start '$(unit)'.`

4번이 필요한 이유: systemd 257부터 임시 유닛 생성(`StartTransientUnit`)도 1~3번과 똑같이 보인다 (소스로 확인). 임시 유닛은 명령어와 유저를 마음대로 정할 수 있어서, 허용되면 곧 root 탈취다. 작업 템플릿이 설치된 동안은 systemd가 이름 충돌로 거부하지만 템플릿이 없으면 실행된다 (실험으로 확인). 메시지로 구분해서 막고, 제거할 때도 polkit 규칙을 템플릿보다 먼저 지운다. systemd가 문구를 바꾸면 작업 시작이 거부되는 쪽으로 실패한다.

API 서버 유닛에는 `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`, 빈 `CapabilityBoundingSet` 등 샌드박스를 적용한다.

### 남는 위험

- polkit은 스크립트가 실제로 있는지, 어떤 job mode로 시작하는지는 구분하지 못한다. 뚫린 API 서버는 없는 이름을 계속 시작해 결과 파일과 메모리를 쌓거나, job mode로 대기 중인 다른 systemd 작업(종료 포함)을 방해할 수 있다. 임의 명령 실행은 아니지만 서비스 방해는 가능하다.
- API 서버가 뚫리면 `jobs/` 폴더의 작업을 반복 실행할 수 있다. `JOBS`에 없는 스크립트도 포함되므로 폴더에는 호출을 허용할 스크립트만 둔다.
- 작업이 Git 저장소의 스크립트를 root로 실행하면, 그 저장소에 push할 수 있는 사람은 사실상 서버 root다. 기본 실행 유저를 일반 유저로 두고, root는 작업별 drop-in으로만 지정한다.

## 작업 추가 방법

1. `/etc/runshellwithapi/jobs/<이름>.sh` 추가
2. `.env`의 `JOBS`에 이름 추가 후 `systemctl restart runshellwithapi`
3. 다른 유저가 필요하면 `systemctl edit runshellwithapi-job@<이름>.service`에서 `[Service]`에 `User=` 지정

## 요구 환경

Linux, systemd 255 이상, JavaScript 규칙을 지원하는 polkit. 2026-12-29에 Ubuntu 26.04 컨테이너(systemd 259)에서 `tests/e2e-docker.sh`로 설치, 작업 실행, polkit 권한 경계를 검증했다. 255와 257은 소스만 확인했고, `uninstall.sh`는 아직 실행해 보지 않았다.

## 구현자에게 맡기는 것

내부 함수 구조, 로그 문구, README 문장.
