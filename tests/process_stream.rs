use std::io::{self, BufReader, Read};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use weave::process::{STDOUT_LIMIT, Stream, stream};

const TIMEOUT: Duration = Duration::from_secs(5);

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
fn large_binary_round_trip_only_previews_stderr() {
    let input = (0..=255)
        .cycle()
        .take(2 * STDOUT_LIMIT + 1)
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut preview = Vec::new();
    let result = stream(
        &mut shell("head -c 131072 /dev/zero >&2; cat; printf tail >&2"),
        &mut BufReader::with_capacity(4093, input.as_slice()),
        Some(&mut output),
        TIMEOUT,
        &AtomicBool::new(false),
        |stream, bytes| {
            assert_eq!(stream, Stream::Stderr);
            preview.extend_from_slice(bytes);
        },
    );
    assert_eq!(result.stdout.unwrap(), "");
    assert_eq!(output, input);
    assert_eq!(preview.len(), 131072 + 4);
    assert_eq!(result.stderr.as_bytes(), &preview[preview.len() - 16384..]);
    assert!(result.stderr.ends_with("tail"));
}

#[test]
fn binary_stdout_never_appears_in_failure_diagnostics() {
    let mut output = Vec::new();
    let result = stream(
        &mut shell("printf 'private\\377'; exit 17"),
        &mut io::empty(),
        Some(&mut output),
        TIMEOUT,
        &AtomicBool::new(false),
        |_, _| panic!("unexpected preview"),
    );
    assert_eq!(output, b"private\xff");
    assert_eq!(result.stdout.unwrap_err(), "exit status: 17");
    assert!(result.stderr.is_empty());
}

#[test]
fn text_mode_accepts_binary_stdin_and_previews_text() {
    let mut preview = Vec::new();
    let result = stream(
        &mut shell("wc -c | tr -d ' '"),
        &mut BufReader::with_capacity(3, &b"\xff\x00\xffabc\x00"[..]),
        None,
        TIMEOUT,
        &AtomicBool::new(false),
        |stream, bytes| {
            assert_eq!(stream, Stream::Stdout);
            preview.extend_from_slice(bytes);
        },
    );
    assert_eq!(result.stdout.unwrap(), "7\n");
    assert_eq!(preview, b"7\n");
}

struct FailedRead;

impl Read for FailedRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("source unavailable"))
    }
}

#[test]
fn source_errors_and_early_close_fail_the_run() {
    let result = stream(
        &mut Command::new("cat"),
        &mut BufReader::new(b"prefix".as_slice().chain(FailedRead)),
        Some(&mut io::sink()),
        TIMEOUT,
        &AtomicBool::new(false),
        |_, _| panic!("unexpected preview"),
    );
    assert!(result.stdout.unwrap_err().contains("source unavailable"));

    let result = stream(
        &mut shell("exec 0<&-; printf partial"),
        &mut BufReader::new(io::repeat(0)),
        Some(&mut io::sink()),
        TIMEOUT,
        &AtomicBool::new(false),
        |_, _| panic!("unexpected preview"),
    );
    assert!(result.stdout.unwrap_err().contains("stdin closed"));
}

#[test]
fn sink_errors_fail_the_run_even_when_buffered_until_eof() {
    for capacity in [0, 128] {
        let mut storage = [0; 2];
        let mut sink = io::BufWriter::with_capacity(capacity, &mut storage[..]);
        let result = stream(
            &mut shell("printf private"),
            &mut io::empty(),
            Some(&mut sink),
            TIMEOUT,
            &AtomicBool::new(false),
            |_, _| panic!("unexpected preview"),
        );
        let error = result.stdout.unwrap_err();
        assert!(
            error.contains(if capacity == 0 { "writing" } else { "flushing" }),
            "{error}"
        );
        assert!(!error.contains("private"));
    }
}

#[test]
fn cancellation_interrupts_unbounded_binary_io() {
    let cancel = AtomicBool::new(false);
    let result = stream(
        &mut shell("printf ready >&2; cat"),
        &mut BufReader::new(io::repeat(0)),
        Some(&mut io::sink()),
        TIMEOUT,
        &cancel,
        |stream, _| {
            assert_eq!(stream, Stream::Stderr);
            cancel.store(true, Ordering::Relaxed);
        },
    );
    assert_eq!(result.stdout.unwrap_err(), "cancelled");
}

#[test]
fn continuous_binary_output_cannot_starve_the_deadline() {
    let result = stream(
        &mut shell("exec cat /dev/zero"),
        &mut io::empty(),
        Some(&mut io::sink()),
        Duration::from_millis(100),
        &AtomicBool::new(false),
        |_, _| panic!("unexpected preview"),
    );
    assert!(result.stdout.unwrap_err().contains("timed out"));
}
