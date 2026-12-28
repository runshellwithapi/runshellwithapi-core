# RunShellWithAPI

[English](README.md)

curl 한 번으로 서버에 미리 등록해 둔 shell 스크립트를 실행합니다.
API 서버는 systemd에 **시작을 요청만** 하고, 스크립트를 읽거나 직접 실행할 권한은 없습니다.

```
curl → API 서버 (runshellwithapi 유저) → systemd → 스크립트 (runshellwithapi-job 유저)
```

## 설치

Linux, systemd 255 이상, polkit이 필요합니다.

```bash
curl -fLO https://github.com/runshellwithapi/runshellwithapi-core/releases/latest/download/runshellwithapi-x86_64-linux.tar.gz
tar -xzf runshellwithapi-x86_64-linux.tar.gz
cd runshellwithapi-x86_64-linux
sudo bash packaging/install.sh
```

ARM 서버에서는 `x86_64` 대신 `aarch64`를 쓰세요. 받은 파일은 [릴리스 페이지](https://github.com/runshellwithapi/runshellwithapi-core/releases)의 `SHA256SUMS`와 비교해 확인할 수 있습니다.

직접 빌드하려면 Rust도 필요합니다. 저장소를 받은 폴더에서 실행하세요.

```bash
cargo build --release
sudo bash packaging/install.sh
```

제거는 `sudo bash packaging/uninstall.sh`입니다. 설정과 스크립트는 남습니다.

## 작업 추가

1. `/etc/runshellwithapi/jobs/haproxy.sh`를 만듭니다. 한 단계라도 실패하면 멈추도록 `set -e`를 꼭 넣으세요.

   ```bash
   set -euo pipefail
   cd /opt/haproxy-dev-state
   git pull --ff-only
   ./scripts/validate.sh
   bash ./scripts/install.sh
   ```

2. 관리자만 수정하고 작업 유저는 읽기만 하도록 권한을 맞춥니다.

   ```bash
   sudo chown root:runshellwithapi-job /etc/runshellwithapi/jobs/haproxy.sh
   sudo chmod 0640 /etc/runshellwithapi/jobs/haproxy.sh
   ```

3. `/etc/runshellwithapi/.env`의 `JOBS`에 이름을 넣고 재시작합니다.

   ```bash
   sudo systemctl enable runshellwithapi
   sudo systemctl restart runshellwithapi
   ```

작업은 `runshellwithapi-job` 유저로 실행되며 제한 시간은 5분입니다. `git pull`을 하려면 이 유저가 저장소 폴더의 소유자여야 합니다. 실행 유저나 제한 시간은 작업별로 바꿀 수 있습니다.

```bash
sudo systemctl edit runshellwithapi-job@haproxy.service
```

```ini
[Service]
User=root
TimeoutStartSec=600
```

> **root로 바꾸기 전에:** 위 예시처럼 Git 저장소의 스크립트를 root로 실행하면, 그 저장소에 push할 수 있는 사람은 누구나 이 서버의 root가 될 수 있습니다.

## 설정 (`/etc/runshellwithapi/.env`)

| 이름 | 설명 |
|---|---|
| `PORT` | API 포트 |
| `BIND` | 접속을 받을 IP 주소. 기본값 `127.0.0.1` |
| `TOKEN` | 32자 이상. 설치할 때 자동으로 생성됩니다 |
| `JOBS` | 호출을 허용할 작업 이름. 쉼표로 구분 |

### 토큰

확인하려면:

```bash
sudo grep ^TOKEN= /etc/runshellwithapi/.env
```

유출됐다면 바꾸세요. 새 토큰을 만들고 API 서버를 재시작하므로 이전 토큰은 바로 쓸 수 없게 됩니다. 실행 중인 작업은 계속됩니다. 이 토큰을 쓰는 곳도 모두 새 값으로 바꿔야 합니다.

```bash
sudo bash packaging/rotate-token.sh
```

## API

```bash
curl -X POST -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8080/jobs/haproxy
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8080/jobs/haproxy
```

| 요청 | 응답 |
|---|---|
| `POST /jobs/{name}` | 202 시작 요청됨, 409 이미 실행 중 (`is_running: true`) |
| `GET /jobs/{name}` | `is_running`, `status`, `exit_code`, `finished_at` |
| `GET /healthz` | 토큰 없이 서버 상태 확인 |

`status`는 `running`, `success`, `failed`, `timeout`, `never_run` 중 하나입니다.
스크립트 출력은 API로 보내지 않으니 서버에서 확인하세요: `journalctl -u runshellwithapi-job@haproxy`

## 보안

- API로 명령어, 인자, 환경변수를 보낼 수 없습니다.
- API 서버가 뚫려도 polkit이 등록된 작업의 시작만 허용합니다. 다만 공격자는 `jobs/` 폴더의 작업을 `JOBS`에 없는 것까지 반복 실행할 수 있으니, 이 폴더에는 호출을 허용할 스크립트만 두세요.
- 뚫린 API 서버가 임의의 명령을 실행할 수는 없지만, 시작 요청을 남발해 systemd 작업이나 서버 동작을 방해할 수는 있습니다.
- TLS는 제공하지 않습니다. 외부에서 접속하려면 VPN이나 HTTPS 리버스 프록시를 앞에 두세요.

## 테스트

```bash
cargo test
```

권한 경계는 실제 systemd와 polkit이 있어야 확인됩니다. 일회용 도커 컨테이너 안에 설치해서 테스트하고, 끝나면 컨테이너를 지웁니다.

```bash
cargo build --release && sudo bash tests/e2e-docker.sh
```

도커 대신 지워도 되는 VM에서 `sudo RSWA_E2E=1 bash tests/e2e.sh`를 직접 실행해도 됩니다.

## 라이선스

[Apache License 2.0](LICENSE)
