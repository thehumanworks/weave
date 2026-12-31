//! Only interactive key entry and a pipe can supply a credential. Keeping this
//! away from document fields also keeps it out of the editor's undo snapshots.
use std::{
    io::{self, IsTerminal, Read, Write},
    time::Duration,
};

use anyhow::{Result, bail, ensure};
use weave::{
    credentials::{self, ApiKey},
    terminal::{Event, Key, Terminal},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(clap::Subcommand)]
pub enum Operation {
    /// Report the credential source without printing the key.
    Status,
    /// Add or replace a key in the OS store. Use a hidden prompt or pipe one line.
    Set,
    /// Remove only the stored credential. Leaves OPENAI_API_KEY unchanged.
    Remove,
}

pub fn run(op: Operation) -> Result<()> {
    let message = match op {
        Operation::Status => credentials::status()?,
        Operation::Remove => remove()?,
        Operation::Set => save(if io::stdin().is_terminal() {
            prompt()?
        } else {
            let mut bytes = Zeroizing::new(Vec::new());
            io::stdin()
                .take((credentials::MAX_KEY_BYTES + 3) as u64)
                .read_to_end(&mut bytes)?;
            let text =
                str::from_utf8(&bytes).map_err(|_| anyhow::anyhow!("expected one ASCII key"))?;
            ApiKey::new(line(text).into())?
        })?,
    };
    println!("{message}");
    Ok(())
}

pub fn save(key: ApiKey) -> Result<&'static str> {
    credentials::save_openai_key(key)?;
    Ok(if credentials::openai_env_set() {
        "Saved · env key wins"
    } else {
        "Saved in OS store"
    })
}

pub fn remove() -> Result<&'static str> {
    credentials::remove_openai_key()?;
    Ok(if credentials::openai_env_set() {
        "Removed · env key wins"
    } else {
        "Removed stored key"
    })
}

// Remove only a single final line ending, never embedded whitespace.
fn line(s: &str) -> &str {
    s.strip_suffix("\r\n")
        .or_else(|| s.strip_suffix(['\n', '\r']))
        .unwrap_or(s)
}

#[derive(Default)]
pub struct Entry(Zeroizing<String>);

impl Entry {
    pub fn paste(&mut self, text: String) -> Result<()> {
        let text = Zeroizing::new(text);
        self.append(line(&text))
    }

    fn append(&mut self, text: &str) -> Result<()> {
        ensure!(
            self.0.len() + text.len() <= credentials::MAX_KEY_BYTES
                && text.as_bytes().iter().all(u8::is_ascii_graphic),
            "Enter one key without spaces or newlines"
        );
        if self.0.is_empty() {
            self.0.reserve_exact(credentials::MAX_KEY_BYTES);
        }
        self.0.push_str(text);
        Ok(())
    }

    pub fn edit(&mut self, key: Key) -> Result<()> {
        match key {
            Key::Char(c) => self.append(c.encode_utf8(&mut [0; 4]))?,
            Key::Backspace | Key::Delete => {
                self.0.pop();
            }
            Key::Ctrl('u') => self.0.zeroize(),
            _ => (),
        }
        Ok(())
    }

    pub fn mask(&self) -> &'static str {
        if self.0.is_empty() {
            "Type or paste key"
        } else {
            "••••••••"
        }
    }

    pub fn take(&mut self) -> Result<ApiKey> {
        ApiKey::new(std::mem::take(&mut *self.0))
    }
}

fn prompt() -> Result<ApiKey> {
    let interrupted = crate::interrupt_flag()?;
    let mut terminal = Terminal::open(false)?;
    let mut entry = Entry::default();
    print!("\x1b[H\x1b[2JOpenAI API key (hidden)\r\nEnter to save, Esc to cancel\r\n");
    io::stdout().flush()?;
    loop {
        ensure!(
            !interrupted.load(std::sync::atomic::Ordering::Relaxed),
            "cancelled"
        );
        match terminal.read(Duration::from_millis(100))? {
            Some(Event::Paste(text)) => entry.paste(text)?,
            Some(Event::PasteTooLarge) => bail!("Paste over 4 MiB · cancelled"),
            Some(Event::Key(Key::Enter)) => return entry.take(),
            Some(Event::Key(Key::Esc | Key::Ctrl('c' | 'd'))) => bail!("cancelled"),
            Some(Event::Key(k)) => entry.edit(k)?,
            _ => (),
        }
    }
}
