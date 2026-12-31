//! Local confirmation has its own foreground terminal. Standard input may
//! carry a webhook bearer, and stdout may be an event consumer.
use super::*;
use anyhow::{bail, ensure};
use std::fmt::Write as _;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const WINDOW: Duration = Duration::from_secs(120);
const MAX_REVIEW: usize = 64 * 1024;

pub(super) struct Terminal {
    tty: File,
    opened: Instant,
}

impl Terminal {
    pub(super) fn confirm(review: &Value, stop: &AtomicBool) -> Result<Self> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open("/dev/tty")
            .context("--confirm needs a foreground terminal")?;
        let mut local = Self {
            tty,
            opened: Instant::now(),
        };
        local.check(stop)?;
        ensure!(
            !local.ready(false, 0)?,
            "input already waiting · start again"
        );

        // This public challenge distinguishes an intentional line here from
        // an old response. Authority stays with this in-memory selection.
        let mut random = [0; 4];
        getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("cannot prepare confirmation"))?;
        let code = format!("{:06}", u32::from_le_bytes(random) % 1_000_000);
        let mut question = question(review, &code)?;
        // A canonical terminal may still send a bare LF to the screen.
        // Return to the left edge without changing the caller's settings.
        if !local.translates_newlines()? {
            question = question.replace('\n', "\r\n");
        }
        ensure!(
            question.len() <= MAX_REVIEW,
            "review too large for --confirm"
        );
        local.show(question.as_bytes(), stop)?;
        let mut line = [0u8; 8];
        loop {
            local.check(stop)?;
            if !local.ready(false, 50)? {
                continue;
            }
            local.check(stop)?;
            // In canonical mode one read returns one bounded line. Refuse
            // short input (including EOF), a suffix or multiple queued lines.
            match local.tty.read(&mut line) {
                Ok(7) if line[6] == b'\n' && &line[..6] == code.as_bytes() => break,
                Ok(_) => bail!("not confirmed · no session started"),
                Err(e) if transient(&e) => continue,
                Err(_) => bail!("could not read the confirmation terminal"),
            }
        }
        ensure!(!local.ready(false, 0)?, "extra input · no session started");
        local.check(stop)?;
        Ok(local)
    }

    pub(super) fn remaining(&self, limit: Duration) -> Result<Duration> {
        let left = WINDOW.saturating_sub(self.opened.elapsed());
        ensure!(!left.is_zero(), "confirmation expired · start again");
        Ok(limit.min(left))
    }

    pub(super) fn check(&self, stop: &AtomicBool) -> Result<()> {
        ensure!(!stop.load(Ordering::Acquire), "confirmation interrupted");
        self.remaining(WINDOW)?;
        self.translates_newlines()?;
        Ok(())
    }

    fn translates_newlines(&self) -> Result<bool> {
        let fd = self.tty.as_raw_fd();
        // SAFETY: fd is live. tcgetattr initializes the structure on success.
        let settings = unsafe {
            let mut settings = std::mem::MaybeUninit::<libc::termios>::uninit();
            ensure!(
                libc::tcgetpgrp(fd) == libc::getpgrp()
                    && libc::tcgetattr(fd, settings.as_mut_ptr()) == 0,
                "--confirm needs a foreground line terminal"
            );
            settings.assume_init()
        };
        ensure!(
            settings.c_lflag & libc::ICANON != 0,
            "--confirm needs a foreground line terminal"
        );
        let flags = settings.c_oflag;
        let post = flags & libc::OPOST != 0;
        let translated = post && flags & libc::ONLCR != 0;
        ensure!(
            translated || !post || flags & libc::OCRNL == 0,
            "--confirm needs terminal carriage returns"
        );
        Ok(translated)
    }

    fn show(&mut self, mut bytes: &[u8], stop: &AtomicBool) -> Result<()> {
        while !bytes.is_empty() {
            self.check(stop)?;
            if !self.ready(true, 50)? {
                continue;
            }
            self.check(stop)?;
            match self.tty.write(bytes) {
                Ok(0) => bail!("confirmation terminal closed"),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if transient(&e) => continue,
                Err(_) => bail!("could not display the confirmation"),
            }
        }
        Ok(())
    }

    // Darwin's /dev/tty alias can return POLLNVAL from poll even when
    // tcgetpgrp, select and the actual read all work on that descriptor.
    fn ready(&self, write: bool, millis: i32) -> Result<bool> {
        let fd = self.tty.as_raw_fd();
        ensure!(
            (fd as usize) < libc::FD_SETSIZE,
            "confirmation descriptor out of range"
        );
        let mut timeout = libc::timeval {
            tv_sec: 0,
            tv_usec: (millis * 1000) as libc::suseconds_t,
        };
        // SAFETY: fd is live and fits in fd_set. FD_ZERO initializes the
        // set before FD_SET. Exactly one non-null set lives through select.
        let count = unsafe {
            let mut set = std::mem::zeroed::<libc::fd_set>();
            libc::FD_ZERO(&mut set);
            libc::FD_SET(fd, &mut set);
            let null = std::ptr::null_mut();
            let (input, output) = if write {
                (null, &mut set as *mut _)
            } else {
                (&mut set as *mut _, null)
            };
            libc::select(fd + 1, input, output, null, &mut timeout)
        };
        match count {
            -1 if millis != 0
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted =>
            {
                Ok(false)
            }
            -1 => bail!("checking the confirmation terminal failed"),
            n => Ok(n != 0),
        }
    }
}

fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

// Leave a spare column to avoid wrapping on a 22×9 terminal. The full
// source, digest, limits and effect counts are printed above this reminder.
fn compact(text: &str) -> String {
    let mut clipped = String::new();
    let mut cells = 0;
    if text.width() <= 21 && text.len() <= 128 {
        return text.to_owned();
    }
    for grapheme in text.graphemes(true) {
        cells += grapheme.width();
        if cells > 20 || clipped.len() + grapheme.len() > 128 {
            break;
        }
        clipped.push_str(grapheme);
    }
    clipped.push('…');
    clipped
}

fn question(review: &Value, code: &str) -> Result<String> {
    let mut body = description(review)?;
    let trigger = &review["trigger"];
    let id = trigger["id"].as_str().unwrap();
    let file = Path::new(review["source"].as_str().unwrap())
        .file_name()
        .unwrap();
    let file = crate::output::label(file);
    let kind = trigger["kind"].as_str().unwrap();
    let when = if let Some(route) = review["route"].as_str() {
        format!("POST {route}")
    } else {
        review["next_utc"][0]
            .as_str()
            .context("no upcoming occurrence")?
            .to_owned()
    };
    let effects = review["effects"].as_object().unwrap();
    let warning = if effects.is_empty() {
        "Local data only".to_string()
    } else {
        let mut flags = Vec::new();
        if effects.contains_key("agent") || effects.contains_key("provider") {
            flags.push("AI");
        }
        if effects.contains_key("shell") || effects.contains_key("rollback_shell") {
            flags.push("shell");
        }
        if effects.contains_key("replace_file") {
            flags.push("overwrite");
        } else if effects.contains_key("write_file") {
            flags.push("write");
        } else if effects.contains_key("read_file") {
            flags.push("read");
        }
        format!("! {}", flags.join(" "))
    };
    let journal = if trigger["input"].is_string() {
        "Journal saves event"
    } else {
        "Uses saved samples"
    };
    let limits = format!(
        "{} {} {}s",
        limit(review, "max_runs", "run"),
        limit(review, "jobs", "job"),
        review["timeout"]
    );
    let limits = if limits.len() > 21 {
        format!(
            "{} runs {}j {}s",
            review["max_runs"], review["jobs"], review["timeout"]
        )
    } else {
        limits
    };
    writeln!(
        body,
        "Snapshot  {}\nSelection {}\nOne foreground session · 120s to confirm. An empty line cancels.\n",
        review["snapshot"].as_str().unwrap(),
        review["approval"].as_str().unwrap()
    )?;
    writeln!(
        body,
        "{}\n{}\n{}\n{limits}\n{warning}\n{journal}\nType {code} to arm",
        compact(&format!("{kind} {id}")),
        compact(&file),
        compact(&when)
    )?;
    body.push_str("> ");
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_and_journal_waits_do_not_reset_the_review_clock() {
        let mut t = Terminal {
            tty: File::open("/dev/null").unwrap(),
            opened: Instant::now(),
        };
        assert_eq!(
            t.remaining(Duration::from_secs(6)).unwrap(),
            Duration::from_secs(6)
        );
        t.opened -= WINDOW - Duration::from_secs(3);
        assert!(t.remaining(Duration::from_secs(10)).unwrap() <= Duration::from_secs(3));
        t.opened -= Duration::from_secs(3);
        assert!(t.remaining(Duration::from_secs(10)).is_err());
    }

    fn selection() -> Value {
        json!({
            "source":"/work/今週のレポート集📑.json",
            "workspace":"/work/name\nwith\u{1b}[2J",
            "state":"/work/日報\u{202e}.json",
            "snapshot":"a".repeat(64),
            "approval":"b".repeat(64),
            "trigger":{"kind":"schedule","id":"weekday","cron":"15 7 * * 1-5","input":"data"},
            "next_utc":["2027-01-01 07:15 UTC"],
            "effects":{"agent":2,"shell":1,"replace_file":1},
            "steps":12,"jobs":8,"timeout":3600,"max_runs":1000
        })
    }

    #[test]
    fn reminder_fits_a_phone_and_preserves_the_full_selection_above() {
        let mut review = selection();
        for kind in ["schedule", "webhook"] {
            if kind == "webhook" {
                let id = "a".repeat(64);
                review.as_object_mut().unwrap().remove("next_utc");
                review["trigger"] = json!({"kind":kind,"id":id});
                review["route"] = json!(format!("/hooks/{id}"));
                review["port"] = json!(4321);
            }
            let text = question(&review, "001234").unwrap();
            let rows: Vec<_> = text.lines().rev().take(8).collect();
            assert_eq!(rows.len(), 8);
            assert!(rows.iter().all(|row| row.width() <= 21), "{rows:?}");
            assert_eq!(rows[0], "> ");
            assert_eq!(rows[1], "Type 001234 to arm");
            assert_eq!(rows[3], "! AI shell overwrite");
            assert!(rows[4].contains("1000 runs"));
            assert!(rows[6].ends_with('…'));
            assert!(text.contains("今週のレポート集📑.json"));
            assert!(text.contains(&"a".repeat(64)));
            assert!(text.contains(&"b".repeat(64)));
            assert!(text.contains("name\\nwith\\u{1b}[2J"));
            assert!(text.contains("日報\\u{202e}.json"));
            assert!(!text.contains(['\u{1b}', '\u{202e}']));
            if kind == "schedule" {
                assert!(text.contains("15 7 * * 1-5"));
            } else {
                assert!(text.contains("127.0.0.1 · port 4321"));
            }
        }
    }

    #[test]
    fn partial_graphemes_cannot_fall_out_of_the_reminder() {
        assert_eq!(compact("今週の予定"), "今週の予定");
        assert_eq!(compact("今週のレポート📑.json"), "今週のレポート📑.json");
        assert_eq!(
            compact(&format!("{}👩‍💻📑", "a".repeat(19))),
            format!("{}…", "a".repeat(19))
        );
        assert_eq!(compact(&format!("a{}", "\u{301}".repeat(65))), "…");
    }
}
