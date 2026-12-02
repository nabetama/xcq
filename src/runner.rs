use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::Instant;

use signal_hook::consts::signal::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::parser::{LogParser, ParsedLog};

pub struct RunResult {
    pub parsed: ParsedLog,
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub duration_secs: f64,
}

/// Spawn `xcodebuild` (or custom executable), stream merged stdout/stderr to both
/// `log_file` and `LogParser`, forward SIGINT/SIGTERM to the child, and wait for completion.
pub fn run_xcodebuild(
    executable: &OsStr,
    args: &[String],
    log_file: File,
    tail_limit: usize,
) -> io::Result<RunResult> {
    let (reader, writer_stdout) = io::pipe()?;
    let writer_stderr = writer_stdout.try_clone()?;

    let start = Instant::now();
    let mut child = Command::new(executable)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::from(writer_stdout))
        .stderr(Stdio::from(writer_stderr))
        .spawn()?;

    let child_pid = Arc::new(AtomicI32::new(child.id() as i32));
    let forwarded_signal = Arc::new(AtomicI32::new(0));

    let signal_guard =
        SignalForwarder::start(Arc::clone(&child_pid), Arc::clone(&forwarded_signal));

    let mut parser = LogParser::new(tail_limit);
    let mut buf_reader = BufReader::new(reader);
    let mut log_writer = BufWriter::new(log_file);
    let mut line_buf = Vec::with_capacity(4096);

    loop {
        line_buf.clear();
        let bytes_read = buf_reader.read_until(b'\n', &mut line_buf)?;
        if bytes_read == 0 {
            break;
        }
        log_writer.write_all(&line_buf)?;
        let line = String::from_utf8_lossy(&line_buf);
        parser.feed_line(&line);
    }

    log_writer.flush()?;

    let status = child.wait()?;
    // Clear PID before stopping signal forwarder so no signal is sent to a reused PID.
    child_pid.store(0, Ordering::SeqCst);
    drop(signal_guard);

    let duration_secs = start.elapsed().as_secs_f64();
    let term_signal = status.signal();
    let exit_code = match (status.code(), term_signal) {
        (Some(code), _) => code,
        (None, Some(sig)) => 128 + sig,
        (None, None) => 1,
    };
    let signal = term_signal.or_else(|| {
        let sig = forwarded_signal.load(Ordering::SeqCst);
        if sig != 0 { Some(sig) } else { None }
    });

    Ok(RunResult {
        parsed: parser.finish(),
        exit_code,
        signal,
        duration_secs,
    })
}

struct SignalForwarder {
    handle: Option<signal_hook::iterator::Handle>,
    thread: Option<thread::JoinHandle<()>>,
}

impl SignalForwarder {
    fn start(child_pid: Arc<AtomicI32>, forwarded_signal: Arc<AtomicI32>) -> Option<Self> {
        let mut signals = Signals::new([SIGINT, SIGTERM]).ok()?;
        let handle = signals.handle();

        let thread = thread::spawn(move || {
            for sig in signals.forever() {
                let pid = child_pid.load(Ordering::SeqCst);
                if pid > 0 {
                    forwarded_signal.store(sig, Ordering::SeqCst);
                    // SAFETY: `pid` is the live child process ID spawned by this process
                    // and `sig` is SIGINT or SIGTERM from signal-hook.
                    unsafe {
                        libc::kill(pid, sig);
                    }
                }
            }
        });

        Some(Self {
            handle: Some(handle),
            thread: Some(thread),
        })
    }
}

impl Drop for SignalForwarder {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.close();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
