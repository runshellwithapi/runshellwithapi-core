use std::io;
use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JobState {
    Running,
    /// systemd remembers that the latest run failed.
    Failed,
    /// Never ran, or the latest run succeeded: systemd does not keep which.
    Stopped,
}

/// Talks to systemd through `systemctl`. What it may do is enforced by polkit,
/// not here.
pub struct Systemd {
    pub systemctl: PathBuf,
    pub timeout: Duration,
}

impl Systemd {
    pub async fn state(&self, job: &str) -> io::Result<JobState> {
        let unit = unit_name(job);
        let output = self
            .run(&["show", "--property=LoadState,ActiveState,Job", &unit])
            .await?;
        let property = |name: &str| {
            output
                .lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        };

        if property("LoadState") != Some("loaded") {
            return Err(io::Error::other(format!("{unit} is not loaded")));
        }
        let state = property("ActiveState")
            .ok_or_else(|| io::Error::other(format!("no ActiveState reported for {unit}")))?;
        // A queued job counts: the unit is still inactive just after a start request.
        let queued = !matches!(property("Job"), None | Some("" | "0"));
        Ok(match state {
            _ if queued => JobState::Running,
            "inactive" => JobState::Stopped,
            "failed" => JobState::Failed,
            _ => JobState::Running,
        })
    }

    /// Returns once systemd has accepted the request, not when the script ends.
    pub async fn start(&self, job: &str) -> io::Result<()> {
        self.run(&["start", "--no-block", "--no-ask-password", &unit_name(job)])
            .await
            .map(drop)
    }

    async fn run(&self, args: &[&str]) -> io::Result<String> {
        let output = Command::new(&self.systemctl)
            .args(args)
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(self.timeout, output)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "systemctl timed out"))??;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "systemctl {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

fn unit_name(job: &str) -> String {
    format!("runshellwithapi-job@{job}.service")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tempfile::TempDir;

    fn fake(body: &str) -> (TempDir, Systemd) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("systemctl");
        std::fs::write(dir.path().join("body"), body).unwrap();
        std::os::unix::fs::symlink(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/systemctl"),
            &path,
        )
        .unwrap();
        let systemd = Systemd {
            systemctl: path,
            timeout: Duration::from_secs(5),
        };
        (dir, systemd)
    }

    #[tokio::test]
    async fn job_states() {
        for (state, job, expected) in [
            ("activating", "12", JobState::Running),
            ("deactivating", "", JobState::Running),
            ("active", "", JobState::Running),
            ("inactive", "", JobState::Stopped),
            ("failed", "", JobState::Failed),
            ("inactive", "12", JobState::Running),
            ("failed", "12", JobState::Running),
        ] {
            let (_dir, systemd) = fake(&format!(
                "echo LoadState=loaded; echo ActiveState={state}; echo Job={job}"
            ));
            let actual = systemd.state("haproxy").await.unwrap();
            assert_eq!(actual, expected, "{state} job={job:?}");
        }
    }

    #[tokio::test]
    async fn missing_unit_is_error() {
        let (_dir, systemd) =
            fake("echo LoadState=not-found; echo ActiveState=inactive; echo Job=");
        assert!(systemd.state("haproxy").await.is_err());
    }

    #[tokio::test]
    async fn unparseable_output_is_error() {
        let (_dir, systemd) = fake("exit 0");
        assert!(systemd.state("haproxy").await.is_err());
    }

    #[tokio::test]
    async fn start_passes_exact_arguments() {
        let (dir, systemd) = fake(r#"echo "$*" > args"#);
        systemd.start("haproxy").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("args")).unwrap(),
            "start --no-block --no-ask-password runshellwithapi-job@haproxy.service\n"
        );
    }

    #[tokio::test]
    async fn start_failure_carries_stderr() {
        let (_dir, systemd) = fake("echo denied >&2; exit 1");
        let error = systemd.start("haproxy").await.unwrap_err();
        assert!(error.to_string().contains("denied"), "{error}");
    }

    #[tokio::test]
    async fn hung_systemctl_times_out() {
        let (_dir, mut systemd) = fake("exec sleep 60");
        systemd.timeout = Duration::from_millis(100);
        let begun = Instant::now();
        let error = systemd.start("haproxy").await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(begun.elapsed() < Duration::from_secs(2));
    }
}
