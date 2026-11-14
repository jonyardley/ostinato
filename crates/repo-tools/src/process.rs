//! Running gh and git with a time limit, so a stalled one fails here
//! rather than holding up the hook.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// How long after the limit the pipes may take to close once the command
/// has exited, so output still in flight is not lost.
const GRACE: Duration = Duration::from_secs(1);

/// What a finished command printed, and its exit code (`None` when a
/// signal ended it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `command` with no standard input, capturing what it prints, and
/// kills it once `limit` has passed. Its output must also be done by then,
/// with a moment's grace: a command that exits but leaves a background
/// process holding its output open fails too, rather than holding up the
/// caller.
///
/// # Errors
///
/// A message when the command cannot start, cannot be waited on, runs
/// past `limit`, or leaves its output open past it.
pub fn run(command: &mut Command, limit: Duration) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("could not run {program}: {err}"))?;
    let stdout = child.stdout.take().map(reader);
    let stderr = child.stderr.take().map(reader);
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                // Already gone or not, the command has had its time.
                child.kill().ok();
                child.wait().ok();
                return Err(format!(
                    "{program} timed out after {} seconds",
                    limit.as_secs()
                ));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(err) => return Err(format!("could not wait for {program}: {err}")),
        }
    };
    let ends = deadline + GRACE;
    Ok(Output {
        code: status.code(),
        stdout: collect(stdout, ends, &program)?,
        stderr: collect(stderr, ends, &program)?,
    })
}

/// Reads a pipe to the end on its own thread, so a command that fills one
/// pipe while the other is unread cannot stall, and hands the bytes over
/// a channel, so the caller can stop waiting.
fn reader(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        // A read error keeps what arrived; the exit code says the rest.
        pipe.read_to_end(&mut bytes).ok();
        // The caller may have stopped waiting; then nobody needs these.
        send.send(bytes).ok();
    });
    receive
}

/// What a pipe's reader read, waiting no later than `ends`.
fn collect(
    pipe: Option<Receiver<Vec<u8>>>,
    ends: Instant,
    program: &str,
) -> Result<String, String> {
    let Some(pipe) = pipe else {
        return Ok(String::new());
    };
    match pipe.recv_timeout(ends.saturating_duration_since(Instant::now())) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "{program} exited, but something it started kept its output open past the time limit"
        )),
        Err(RecvTimeoutError::Disconnected) => {
            Err(format!("could not read what {program} printed"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_code() {
        let out = run(
            Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.stderr, "err\n");
    }

    #[test]
    fn a_missing_program_or_a_stall_is_an_error() {
        assert!(
            run(
                &mut Command::new("/no/such/program"),
                Duration::from_secs(1)
            )
            .is_err()
        );
        let err = run(
            Command::new("sh").args(["-c", "sleep 5"]),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn a_background_process_holding_the_output_is_an_error() {
        // The command exits at once, but the sleep it leaves behind keeps
        // standard output open; the run must still end near its limit.
        let started = Instant::now();
        let err = run(
            Command::new("sh").args(["-c", "sleep 30 & echo started"]),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(err.contains("kept its output open"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        // A quick background process that closes its output in time is fine.
        let out = run(
            Command::new("sh").args(["-c", "(sleep 0.1; echo late) & echo now"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(out.stdout, "now\nlate\n");
    }
}
