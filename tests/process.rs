use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use weave::process::{Outcome, Stream, run};

const TIMEOUT: Duration = Duration::from_secs(5);

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script, "weave-test"]);
    command
}

fn capture(script: &str, input: &[u8]) -> Outcome {
    run(
        &mut shell(script),
        input,
        TIMEOUT,
        &AtomicBool::new(false),
        |_, _| {},
    )
}

#[test]
fn drains_both_pipes_before_the_command_reads_large_stdin() {
    let mut input = b"-x; $(false) '\n\0\x1b[31m".to_vec();
    input.resize(1024 * 1024 - 131072, b'a');
    let mut seen = Vec::new();
    let mut diagnostics = 0;
    let result = run(
        &mut shell(
            "head -c 131072 /dev/zero & head -c 1048576 /dev/zero >&2; printf tail >&2; wait; cat",
        ),
        &input,
        TIMEOUT,
        &AtomicBool::new(false),
        |stream, bytes| match stream {
            Stream::Stdout => seen.extend_from_slice(bytes),
            Stream::Stderr => diagnostics += bytes.len(),
        },
    );
    assert_eq!(result.stdout.unwrap().as_bytes(), seen);
    assert_eq!(&seen[..131072], vec![0; 131072]);
    assert_eq!(&seen[131072..], input);
    assert_eq!(diagnostics, 1024 * 1024 + 4);
    assert_eq!(result.stderr.len(), 16 * 1024);
    assert!(result.stderr.ends_with("tail"));
}

#[test]
fn diagnostic_tail_stays_bounded_after_invalid_utf8_is_replaced() {
    let result = capture("cat >&2; printf tail >&2", &vec![0xff; 32768]);
    assert_eq!(result.stdout.unwrap(), "");
    assert!(result.stderr.len() <= 16 * 1024);
    assert!(result.stderr.ends_with("tail"));
}

#[test]
fn streams_before_exit_and_decodes_only_complete_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let gate = dir.path().join("resume");
    let result = run(
        shell(r#"printf '\342'; while [ ! -f "$1" ]; do sleep 0.01; done; printf '\202\254'"#)
            .arg(&gate),
        b"",
        TIMEOUT,
        &AtomicBool::new(false),
        |stream, bytes| {
            assert_eq!(stream, Stream::Stdout);
            if bytes == [0xe2] {
                std::fs::write(&gate, []).unwrap();
            }
        },
    );
    assert_eq!(result.stdout.unwrap(), "€");
}

#[test]
fn only_publishes_a_complete_successful_value() {
    let failed = capture("printf plausible; printf 'reason' >&2; exit 17", &[]);
    let error = failed.stdout.unwrap_err();
    assert!(error.contains("17"));
    assert!(!error.contains("plausible"));
    assert_eq!(failed.stderr, "reason");
    assert!(
        capture("printf '\\377'", &[])
            .stdout
            .unwrap_err()
            .contains("UTF-8")
    );
    assert!(capture("yes x", &[]).stdout.unwrap_err().contains("1 MiB"));
    assert!(
        capture("exec 0<&-; printf ignored", &vec![0; 1024 * 1024])
            .stdout
            .unwrap_err()
            .contains("stdin")
    );
}

#[test]
fn reports_stdout_only_failures_as_bounded_diagnostics() {
    let failed = capture("printf '  HTTP 403 rejected  \\n'; exit 1", &[]);
    assert!(failed.stderr.is_empty());
    let error = failed.stdout.unwrap_err();
    assert!(error.contains("exit status: 1"));
    assert!(error.ends_with("stdout: HTTP 403 rejected"));

    let failed = capture(
        "printf hidden; cat; printf reason; exit 2",
        &vec![0xff; 4096],
    );
    let error = failed.stdout.unwrap_err();
    let (_, detail) = error.split_once("stdout: ").unwrap();
    assert!(detail.len() <= 1024);
    assert!(!detail.contains("hidden"));
    assert!(detail.ends_with("reason"));
}

#[test]
fn short_deadlines_preserve_exit_status_after_early_eof() {
    // Force a gap between the last pipe closing and the child exiting. Use the
    // median so an isolated scheduling delay need not meet a 20 ms deadline.
    for code in [0, 7] {
        let script = format!("printf done; exec 1>&- 2>&-; sleep 0.003; exit {code}");
        let mut completed = 0;
        for _ in 0..7 {
            let result = run(
                &mut shell(&script),
                &[],
                Duration::from_millis(20),
                &AtomicBool::new(false),
                |_, _| {},
            );
            match result.stdout {
                Err(e) if e.contains("timed out") => continue,
                Err(e) if code == 7 => assert!(e.contains("exit status: 7")),
                other => assert_eq!((code, other), (0, Ok("done".into()))),
            }
            completed += 1;
        }
        assert!(
            completed >= 4,
            "only {completed}/7 completed with exit {code}"
        );
    }
}

#[test]
fn deadlines_still_apply_after_early_eof_with_or_without_pending_input() {
    for len in [0, 1024 * 1024] {
        let start = Instant::now();
        let result = run(
            &mut shell("exec 1>&- 2>&-; exec sleep 5"),
            &vec![0; len],
            Duration::from_millis(100),
            &AtomicBool::new(false),
            |_, _| {},
        );
        assert!(result.stdout.unwrap_err().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn cancels_and_reaps_the_leader_and_stops_descendants_holding_pipes() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("escaped");
    let cancel = AtomicBool::new(false);
    let skipped = run(
        shell("touch \"$1\"").arg(&marker),
        &[],
        TIMEOUT,
        &AtomicBool::new(true),
        |_, _| {},
    );
    assert!(skipped.stdout.unwrap_err().contains("cancelled"));
    assert!(!marker.exists());

    for (end, expected) in [("wait", "cancelled"), ("exit 0", "descendant")] {
        let script = format!(r#"(sleep 1; touch "$1") & printf '%s' "$$"; {end}"#);
        let mut pid = Vec::new();
        let result = run(
            shell(&script).arg(&marker),
            &[],
            TIMEOUT,
            &cancel,
            |_, bytes| {
                pid.extend_from_slice(bytes);
                cancel.store(end == "wait", Ordering::Relaxed);
            },
        );
        assert!(result.stdout.unwrap_err().contains(expected));
        cancel.store(false, Ordering::Relaxed);
        let pid = std::str::from_utf8(&pid).unwrap().parse().unwrap();
        // SAFETY: this only probes our specific child, without requesting its status.
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(!marker.exists());
}

#[test]
fn successful_command_does_not_leave_background_work_in_its_group() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("late");
    let result = run(
        shell(r#"(sleep 0.15; touch "$1") </dev/null >/dev/null 2>&1 & printf done"#).arg(&marker),
        b"",
        TIMEOUT,
        &AtomicBool::new(false),
        |_, _| {},
    );
    assert_eq!(result.stdout.unwrap(), "done");
    std::thread::sleep(Duration::from_millis(250));
    assert!(!marker.exists());
}
