# RunShellWithAPI

[한국어](README.ko.md)

Run predefined shell scripts on your server with a single curl.
The API server only **asks systemd to start** them. It has no permission to read the scripts or run them itself.

```
curl → API server (user runshellwithapi) → systemd → script (user runshellwithapi-job)
```

## Install

You need Linux, systemd 255 or newer and polkit.

```bash
curl -fLO https://github.com/runshellwithapi/runshellwithapi-core/releases/latest/download/runshellwithapi-x86_64-linux.tar.gz
tar -xzf runshellwithapi-x86_64-linux.tar.gz
cd runshellwithapi-x86_64-linux
sudo bash packaging/install.sh
```

On an ARM server, use `aarch64` instead of `x86_64`. To check the download, compare it with `SHA256SUMS` on the [releases page](https://github.com/runshellwithapi/runshellwithapi-core/releases).

To build it yourself, you also need Rust. Run this in a checkout of the repository:

```bash
cargo build --release
sudo bash packaging/install.sh
```

To remove it, run `sudo bash packaging/uninstall.sh`. Your settings and scripts are kept.

## Add a job

1. Create `/etc/runshellwithapi/jobs/haproxy.sh`. Always include `set -e`, so the script stops when a step fails.

   ```bash
   set -euo pipefail
   cd /opt/haproxy-dev-state
   git pull --ff-only
   ./scripts/validate.sh
   bash ./scripts/install.sh
   ```

2. Set the permissions so that only an administrator can change it and the job user can only read it.

   ```bash
   sudo chown root:runshellwithapi-job /etc/runshellwithapi/jobs/haproxy.sh
   sudo chmod 0640 /etc/runshellwithapi/jobs/haproxy.sh
   ```

3. Add the name to `JOBS` in `/etc/runshellwithapi/.env`, then restart.

   ```bash
   sudo systemctl enable runshellwithapi
   sudo systemctl restart runshellwithapi
   ```

Jobs run as the user `runshellwithapi-job` and are stopped after 5 minutes. For `git pull` to work, this user must own the repository folder. You can change the user or the time limit for each job.

```bash
sudo systemctl edit runshellwithapi-job@haproxy.service
```

```ini
[Service]
User=root
TimeoutStartSec=600
```

> **Before you switch a job to root:** if it runs a script from a Git repository, as in the example above, anyone who can push to that repository can become root on this server.

## Settings (`/etc/runshellwithapi/.env`)

| Name | Description |
|---|---|
| `PORT` | API port |
| `BIND` | IP address to listen on. Default: `127.0.0.1` |
| `TOKEN` | At least 32 characters. Generated during installation |
| `JOBS` | Names of the jobs the API may start, separated by commas |

### The token

Read it with:

```bash
sudo grep ^TOKEN= /etc/runshellwithapi/.env
```

If it leaks, replace it. This generates a new token and restarts the API server, so the old token stops working at once. Running jobs continue. Remember to update every client that uses it.

```bash
sudo bash packaging/rotate-token.sh
```

## API

```bash
curl -X POST -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8080/jobs/haproxy
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8080/jobs/haproxy
```

| Request | Response |
|---|---|
| `POST /jobs/{name}` | 202 start requested, or 409 already running (`is_running: true`) |
| `GET /jobs/{name}` | `is_running`, `status`, `exit_code`, `finished_at` |
| `GET /healthz` | Server health, no token needed |

`status` is one of `running`, `success`, `failed`, `timeout` or `never_run`.
The API never returns script output. Read it on the server: `journalctl -u runshellwithapi-job@haproxy`

## Security

- The API does not accept commands, arguments or environment variables.
- If the API server is compromised, polkit still allows it only to start registered jobs. The attacker can start any job in the `jobs/` folder repeatedly, including ones not listed in `JOBS`, so keep only scripts there that are safe to call.
- A compromised API server cannot run arbitrary commands, but it can flood systemd with start requests and disrupt other systemd jobs or the server.
- There is no TLS. To accept outside connections, put a VPN or an HTTPS reverse proxy in front.

## Tests

```bash
cargo test
```

The privilege boundary can only be checked against real systemd and polkit. This command installs everything in a throwaway Docker container, runs the checks there and removes the container afterwards.

```bash
cargo build --release && sudo bash tests/e2e-docker.sh
```

You can also run `sudo RSWA_E2E=1 bash tests/e2e.sh` directly in a VM you can throw away.

## License

[Apache License 2.0](LICENSE)
