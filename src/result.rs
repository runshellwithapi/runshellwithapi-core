use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum RunStatus {
    Success,
    Failed,
    Timeout,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LastRun {
    pub status: RunStatus,
    /// Only set when the script exited by itself rather than being killed.
    pub exit_code: Option<i32>,
    pub finished_at: u64,
}

/// Parses the line the job unit's `ExecStopPost` records:
/// `<SERVICE_RESULT> <EXIT_CODE> <EXIT_STATUS> <unix seconds>`.
pub fn parse(line: &str) -> Option<LastRun> {
    // Split on single spaces: systemd leaves the middle fields empty when the
    // script never started.
    let fields: Vec<&str> = line.trim_end().split(' ').collect();
    let [result, exit_kind, exit_status, finished_at] = fields[..] else {
        return None;
    };
    let status = match result {
        "" => return None,
        "success" => RunStatus::Success,
        "timeout" => RunStatus::Timeout,
        _ => RunStatus::Failed,
    };
    let exit_code = match exit_kind {
        "exited" => Some(exit_status.parse().ok()?),
        _ => None,
    };
    Some(LastRun {
        status,
        exit_code,
        finished_at: finished_at.parse().ok()?,
    })
}

/// Returns `Ok(None)` when the job has never finished a run.
pub fn read(dir: &Path, job: &str) -> io::Result<Option<LastRun>> {
    let text = match std::fs::read_to_string(dir.join(job)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    parse(&text).map(Some).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("result file for {job} is not in the expected format"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recorded_results() {
        let run = |status, exit_code| {
            Some(LastRun {
                status,
                exit_code,
                finished_at: 1798468665,
            })
        };
        assert_eq!(
            parse("success exited 0 1798468665\n"),
            run(RunStatus::Success, Some(0))
        );
        assert_eq!(
            parse("exit-code exited 7 1798468665"),
            run(RunStatus::Failed, Some(7))
        );
        assert_eq!(
            parse("timeout killed TERM 1798468665"),
            run(RunStatus::Timeout, None)
        );
        assert_eq!(
            parse("signal killed KILL 1798468665"),
            run(RunStatus::Failed, None)
        );
        assert_eq!(
            parse("resources   1798468665"),
            run(RunStatus::Failed, None)
        );
        for bad in [
            "",
            "success",
            "success exited 0 soon",
            "success exited 0 1 extra",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn read_distinguishes_missing_and_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("good"), "success exited 0 5\n").unwrap();
        std::fs::write(dir.path().join("corrupt"), "garbage").unwrap();

        assert_eq!(read(dir.path(), "missing").unwrap(), None);
        assert_eq!(read(dir.path(), "good").unwrap().unwrap().finished_at, 5);
        assert_eq!(
            read(dir.path(), "corrupt").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
