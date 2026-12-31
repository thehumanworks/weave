//! Private, one-use operator approvals. The caller supplies the exact preview
//! bytes, checks current workspace and revision, then consumes before dispatch.
//! A crash after consumption can leave zero or uncertain effects. Never reissue
//! a spent ID, even when the operator approves an identical preview again.
use std::{
    fs::{self, File, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::storage;

/// Lowercase hexadecimal characters in an opaque proposal ID.
pub const ID_LEN: usize = 32;
const DIRECTORY: &str = "mcp-approvals";
const MAX_BYTES: usize = 1024 * 1024;
const LIMIT: usize = 32;
const LIFETIME: u64 = 3600;
const GONE: &str = "proposal missing, expired, revoked or already used";

/// Store an unapproved proposal with a new identity and a one-hour lifetime.
pub fn submit(payload: &[u8], active: impl FnOnce() -> bool) -> Result<String> {
    let store = local(None)?;
    ensure!(active(), "request cancelled");
    store.submit(payload)
}

/// Load for review. Reading an ID never establishes consent.
pub fn load(id: &str) -> Result<Vec<u8>> {
    Ok(local(Some(id))?.read(id)?.payload)
}

/// Call only from the operator interface, using the exact bytes just reviewed.
pub fn approve(id: &str, expected: &[u8], recheck: impl FnOnce() -> Result<()>) -> Result<()> {
    checked(id, recheck)?.approve(id, expected)
}

/// Only success permits dispatch. No error permits a caller to proceed.
pub fn consume(id: &str, expected: &[u8], active: impl FnOnce() -> bool) -> Result<()> {
    let store = local(Some(id))?;
    ensure!(active(), "request cancelled");
    store.retire(id, Some(expected), File::sync_all)
}

/// Withdraw a pending or approved proposal without admitting any work.
pub fn revoke(id: &str) -> Result<()> {
    local(Some(id))?.retire(id, None, File::sync_all)
}

/// A private selection in the operator's list. The checksum covers the
/// workspace payload, issuance, status, state directories and published file.
/// Never use a row number or an abbreviated display ID for a later decision.
#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    id: String,
    checksum: [u8; 32],
    approved: bool,
    issued: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Allow,
    Revoke,
}

impl Selection {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn approved(&self) -> bool {
        self.approved
    }

    /// Open only the selected version. A grant from another terminal also
    /// changes the version and requires a fresh review before revocation.
    pub fn load(&self) -> Result<Vec<u8>> {
        Ok(local(Some(&self.id))?.selected(self)?.payload)
    }

    pub fn resolve(
        &self,
        expected: &[u8],
        resolution: Resolution,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        checked(&self.id, recheck)?.resolve(self, expected, resolution)
    }
}

/// A file or journal can change while waiting for the private store.
/// The callback only reads the selection. Never wait for operator input
/// or send output under this lock. Recheck expiry after the callback.
fn checked(id: &str, recheck: impl FnOnce() -> Result<()>) -> Result<Store> {
    let mut store = local(Some(id))?;
    recheck()?;
    store.now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    Ok(store)
}

/// Local operator use only. Drop the lock before parsing any proposals.
/// Merely viewing an empty list leaves an unused workspace untouched.
pub fn entries() -> Result<Vec<(Selection, Vec<u8>)>> {
    let state = storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
    if !state.join(DIRECTORY).try_exists()? {
        return Ok(Vec::new());
    }
    Store::open(&state)?.entries()
}

fn valid_id(id: &str) -> bool {
    id.len() == ID_LEN && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn local(existing: Option<&str>) -> Result<Store> {
    let path = storage::state_dir().context("set WEAVE_STATE_DIR or HOME")?;
    if let Some(id) = existing {
        ensure!(valid_id(id), "invalid proposal ID");
        ensure!(path.join(DIRECTORY).try_exists()?, GONE);
    }
    Store::open(&path)
}

// One short JSON header line followed by opaque payload bytes. The digest
// detects corruption and accidental substitutions. Like the journal, this
// assumes a trusted owner of the private directory.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u8,
    issued: u64,
    approved: bool,
    checksum: [u8; 32],
}

impl Header {
    fn active(&self, now: u64) -> bool {
        now.checked_sub(self.issued)
            .is_some_and(|age| age < LIFETIME)
    }
}

struct Proposal {
    header: Header,
    payload: Vec<u8>,
}

// The exclusive lock is scoped to one request and never held during work.
struct Store {
    dir: PathBuf,
    guard: File,
    root: fs::Metadata,
    now: u64,
}

impl Store {
    fn open(state: &Path) -> Result<Self> {
        let (root, parent) = storage::private_state(state)?;
        let (dir, guard) = storage::private_state(&root.join(DIRECTORY))?;
        // A competing creator may have died before syncing this entry.
        parent.sync_all()?;
        let start = Instant::now();
        loop {
            match guard.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(1) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.into()),
            }
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        Ok(Self {
            dir,
            guard,
            root: parent.metadata()?,
            now,
        })
    }

    // A copied backup must not turn a spent grant into a second usable one.
    // Bind both directory handles and the actual published file. This does
    // not protect against same-owner tampering or filesystem time travel.
    fn checksum(
        &self,
        file: &File,
        id: &str,
        issued: u64,
        approved: bool,
        payload: &[u8],
    ) -> Result<[u8; 32]> {
        let mut hash = Sha256::new();
        hash.update(b"weave-approval-v1");
        for meta in [&self.root, &self.guard.metadata()?, &file.metadata()?] {
            hash.update(meta.dev().to_be_bytes());
            hash.update(meta.ino().to_be_bytes());
        }
        hash.update(id.as_bytes());
        hash.update(issued.to_be_bytes());
        hash.update([u8::from(approved)]);
        hash.update(payload);
        Ok(hash.finalize().into())
    }

    fn open_header(&self, id: &str) -> Result<(Header, BufReader<File>)> {
        ensure!(valid_id(id), "invalid proposal ID");
        let path = self.dir.join(id);
        if let Err(e) = path.symlink_metadata()
            && e.kind() == io::ErrorKind::NotFound
        {
            bail!(GONE);
        }
        let file = storage::open_input(&path)?;
        let m = file.metadata()?;
        ensure!(
            m.uid() == unsafe { libc::geteuid() } && m.nlink() == 1 && m.mode() & 0o7777 == 0o600,
            "expected a private proposal file with mode 0600"
        );
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::new();
        (&mut reader).take(512).read_until(b'\n', &mut bytes)?;
        ensure!(bytes.last() == Some(&b'\n'), "invalid proposal header");
        let header: Header = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid proposal header"))?;
        ensure!(header.version == 1, "unsupported proposal version");
        Ok((header, reader))
    }

    fn read(&self, id: &str) -> Result<Proposal> {
        self.live(id)?.context(GONE)
    }

    fn live(&self, id: &str) -> Result<Option<Proposal>> {
        let (header, mut reader) = self.open_header(id)?;
        if !header.active(self.now) {
            return Ok(None);
        }
        let mut payload = Vec::new();
        (&mut reader)
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut payload)?;
        ensure!(payload.len() <= MAX_BYTES, "proposal exceeds 1 MiB");
        ensure!(
            self.checksum(
                reader.get_ref(),
                id,
                header.issued,
                header.approved,
                &payload
            )? == header.checksum,
            "proposal changed on disk"
        );
        Ok(Some(Proposal { header, payload }))
    }

    fn names(&self) -> Result<Vec<fs::DirEntry>> {
        let entries = fs::read_dir(&self.dir)?
            .take(LIMIT + 2)
            .collect::<io::Result<Vec<_>>>()?;
        ensure!(entries.len() <= LIMIT + 1, "too many proposal files");
        Ok(entries)
    }

    fn entries(&self) -> Result<Vec<(Selection, Vec<u8>)>> {
        let mut entries = Vec::new();
        for file in self.names()? {
            let name = file.file_name();
            let Some(id) = name.to_str().filter(|id| valid_id(id)) else {
                continue;
            };
            if let Some(Proposal { header, payload }) = self.live(id)? {
                let entry = Selection {
                    id: id.into(),
                    checksum: header.checksum,
                    approved: header.approved,
                    issued: header.issued,
                };
                entries.push((entry, payload));
            }
        }
        ensure!(entries.len() <= LIMIT, "too many proposals");
        entries.sort_unstable_by(|(a, _), (b, _)| {
            b.issued.cmp(&a.issued).then_with(|| a.id.cmp(&b.id))
        });
        Ok(entries)
    }

    fn selected(&self, entry: &Selection) -> Result<Proposal> {
        let proposal = self.read(&entry.id)?;
        ensure!(
            proposal.header.checksum == entry.checksum,
            "proposal changed since selection"
        );
        Ok(proposal)
    }

    fn resolve(&self, entry: &Selection, expected: &[u8], resolution: Resolution) -> Result<()> {
        let proposal = self.selected(entry)?;
        ensure!(
            proposal.payload == expected,
            "proposal changed since review"
        );
        match resolution {
            Resolution::Allow => self.grant(&entry.id, &proposal),
            Resolution::Revoke => self.remove(&entry.id, File::sync_all),
        }
    }

    // Sweep before every publication. Under the lock at most one staging
    // file from an interrupted storage::publish can remain.
    fn sweep(&self) -> Result<usize> {
        let mut names = self.names()?;
        // On a filesystem without an exclusive rename, an interrupted
        // persist_noclobber can leave the temporary link to the same inode.
        names.sort_by_key(|entry| entry.file_name());
        let mut active = 0;
        for entry in &names {
            let name = entry.file_name();
            let name = name.to_str().context("unexpected proposal file")?;
            let staged = name.strip_prefix(".tmp").is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            });
            if staged {
                let m = entry.metadata()?;
                ensure!(
                    m.is_file()
                        && m.uid() == unsafe { libc::geteuid() }
                        && m.mode() & 0o7777 == 0o600,
                    "unexpected staging file"
                );
            } else if self.open_header(name)?.0.active(self.now) {
                active += 1;
                continue;
            }
            fs::remove_file(entry.path())?;
        }
        if active != names.len() {
            self.guard.sync_all()?;
        }
        Ok(active)
    }

    fn write(&self, id: &str, issued: u64, approved: bool, payload: &[u8]) -> Result<()> {
        let count = self.sweep()?;
        ensure!(
            approved || count < LIMIT,
            "proposal limit reached (32). Revoke an item or wait for expiry"
        );
        storage::publish(
            &self.dir.join(id),
            approved,
            |file| {
                let header = serde_json::to_vec(&Header {
                    version: 1,
                    issued,
                    approved,
                    checksum: self.checksum(file, id, issued, approved, payload)?,
                })?;
                file.write_all(&header)?;
                file.write_all(b"\n")?;
                file.write_all(payload)?;
                Ok(())
            },
            |_| Ok(()),
        )
    }

    fn submit(&self, payload: &[u8]) -> Result<String> {
        ensure!(payload.len() <= MAX_BYTES, "proposal exceeds 1 MiB");
        // Exclusive publication rejects a live collision. After retirement
        // uniqueness relies on independent 128-bit operating-system randomness.
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("cannot generate proposal ID"))?;
        let id = format!("{:032x}", u128::from_be_bytes(nonce));
        self.write(&id, self.now, false, payload)?;
        Ok(id)
    }

    fn approve(&self, id: &str, expected: &[u8]) -> Result<()> {
        let proposal = self.read(id)?;
        ensure!(
            proposal.payload == expected,
            "proposal changed since review"
        );
        self.grant(id, &proposal)
    }

    fn grant(&self, id: &str, proposal: &Proposal) -> Result<()> {
        ensure!(!proposal.header.approved, "proposal already approved");
        self.write(id, proposal.header.issued, true, &proposal.payload)
    }

    fn retire(
        &self,
        id: &str,
        expected: Option<&[u8]>,
        sync: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<()> {
        let proposal = self.read(id)?;
        if let Some(bytes) = expected {
            ensure!(proposal.header.approved, "operator approval required");
            ensure!(proposal.payload == bytes, "proposal changed since approval");
        }
        self.remove(id, sync)
    }

    fn remove(&self, id: &str, sync: impl FnOnce(&File) -> io::Result<()>) -> Result<()> {
        fs::remove_file(self.dir.join(id))?;
        sync(&self.guard).context("could not confirm proposal removal. Do not proceed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        sync::Barrier,
        thread,
    };

    const BODY: &[u8] = b"\0workspace|action|snapshot|revision\xff";
    const OTHER: &[u8] = b"\0workspace|action|snapshot|revisioN\xff";

    #[test]
    fn a_review_tracks_exact_contents_and_state_across_a_list_refresh() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(&root.path().join("state"))?;
        let id = store.submit(BODY)?;
        let (pending, payload) = store.entries()?.pop().unwrap();
        assert!(!pending.approved());
        assert_eq!(pending.id(), id);
        assert_eq!(payload, BODY);
        let replacement = store.submit(OTHER)?;
        assert!(store.resolve(&pending, OTHER, Resolution::Allow).is_err());
        store.resolve(&pending, BODY, Resolution::Allow)?;
        assert!(store.resolve(&pending, BODY, Resolution::Revoke).is_err());
        assert!(store.selected(&pending).is_err());
        let allowed = store
            .entries()?
            .into_iter()
            .find(|e| e.0.id() == id)
            .unwrap()
            .0;
        assert!(allowed.approved());
        assert!(store.resolve(&allowed, BODY, Resolution::Allow).is_err());
        store.resolve(&allowed, BODY, Resolution::Revoke)?;
        assert!(store.selected(&allowed).is_err());
        assert_eq!(store.entries()?.len(), 1);
        assert_eq!(store.read(&replacement)?.payload, OTHER);
        // Even a new file at the same name is a different selection.
        store.write(&id, store.now + 1, false, BODY)?;
        assert!(store.resolve(&pending, BODY, Resolution::Allow).is_err());
        Ok(())
    }

    #[test]
    fn listing_does_not_publish_remove_or_revive_expired_items() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut store = Store::open(&root.path().join("state"))?;
        let id = store.submit(BODY)?;
        let (entry, bytes) = store.entries()?.pop().unwrap();
        store.now += LIFETIME;
        assert!(store.entries()?.is_empty());
        assert!(store.dir.join(&id).exists());
        assert!(store.resolve(&entry, &bytes, Resolution::Allow).is_err());
        Ok(())
    }

    #[test]
    fn only_an_exact_approved_proposal_can_be_consumed_once() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let open = || Store::open(&temp.path().join("state"));
        let id = open()?.submit(BODY)?;
        assert!(valid_id(&id));
        assert_eq!(open()?.read(&id)?.payload, BODY);
        let take = |expected: &[u8]| open()?.retire(&id, Some(expected), File::sync_all);
        assert!(
            take(BODY)
                .unwrap_err()
                .to_string()
                .contains("approval required")
        );
        assert!(open()?.approve(&id, OTHER).is_err());
        open()?.approve(&id, BODY)?;
        assert!(open()?.approve(&id, BODY).is_err());
        assert!(take(OTHER).is_err());
        take(BODY)?;
        assert!(take(BODY).unwrap_err().to_string().contains("already used"));
        assert!(open()?.approve(&id, BODY).is_err());

        let fresh = open()?.submit(BODY)?;
        assert_ne!(id, fresh);
        open()?.approve(&fresh, BODY)?;
        assert!(take(BODY).is_err());
        open()?.retire(&fresh, None, File::sync_all)?;
        assert!(open()?.read(&fresh).is_err());
        Ok(())
    }

    #[test]
    fn concurrent_deliveries_and_a_lost_reply_do_not_repeat_a_claim() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let open = || Store::open(&temp.path().join("state"));
        let id = open()?.submit(BODY)?;
        open()?.approve(&id, BODY)?;
        let gate = Barrier::new(8);
        let wins = thread::scope(|s| {
            let attempts = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        gate.wait();
                        open()
                            .unwrap()
                            .retire(&id, Some(BODY), File::sync_all)
                            .is_ok()
                    })
                })
                .collect::<Vec<_>>();
            attempts
                .into_iter()
                .map(|t| usize::from(t.join().unwrap()))
                .sum::<usize>()
        });
        assert_eq!(wins, 1);
        assert!(open()?.retire(&id, Some(BODY), File::sync_all).is_err());

        let id = open()?.submit(BODY)?;
        open()?.approve(&id, BODY)?;
        let failed = open()?.retire(&id, Some(BODY), |dir| {
            assert!(dir.metadata()?.is_dir());
            assert!(!temp.path().join("state").join(DIRECTORY).join(&id).exists());
            Err(std::io::Error::other("directory sync failed"))
        });
        assert!(failed.is_err());
        assert!(open()?.read(&id).is_err());
        Ok(())
    }

    #[test]
    fn owner_exit_after_claim_does_not_restore_consent() -> Result<()> {
        const PROBE: &str = "WEAVE_TEST_CLAIM_AND_EXIT";
        if let Ok(id) = std::env::var(PROBE) {
            consume(&id, BODY, || true)?;
            // Simulate an effect and exit without acknowledging it.
            File::create_new("effect")?.write_all(BODY)?;
            std::process::exit(73);
        }

        let temp = tempfile::tempdir()?;
        let state = temp.path().join("state");
        let id = Store::open(&state)?.submit(BODY)?;
        Store::open(&state)?.approve(&id, BODY)?;
        let child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "approval::tests::owner_exit_after_claim_does_not_restore_consent",
            ])
            .env_clear()
            .env(PROBE, &id)
            .env("WEAVE_STATE_DIR", &state)
            .current_dir(temp.path())
            .output()?;
        assert_eq!(child.status.code(), Some(73), "{child:?}");
        assert_eq!(fs::read(temp.path().join("effect"))?, BODY);
        assert!(
            Store::open(&state)?
                .retire(&id, Some(BODY), File::sync_all)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn abandoned_staging_files_cannot_be_claimed_or_accumulate() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open(&temp.path().join("state"))?;
        let id = store.submit(BODY)?;
        // Simulate death between a successful hard link and unlink.
        let staged = tempfile::NamedTempFile::new_in(&store.dir)?;
        let name = staged.path().to_owned();
        staged.close()?;
        fs::hard_link(store.dir.join(&id), &name)?;
        assert!(
            store
                .read(name.file_name().unwrap().to_str().unwrap())
                .is_err()
        );
        store.submit(OTHER)?;
        assert!(!name.exists());
        assert_eq!(store.read(&id)?.payload, BODY);
        Ok(())
    }

    #[test]
    fn bounds_and_expiration_apply_to_pending_and_approved_work() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut store = Store::open(&temp.path().join("state"))?;
        assert!(store.submit(&vec![0; MAX_BYTES + 1]).is_err());
        let big = vec![42; MAX_BYTES];
        let id = store.submit(&big)?;
        assert_eq!(store.read(&id)?.payload, big);
        for _ in 1..LIMIT {
            store.submit(BODY)?;
        }
        assert!(store.submit(BODY).is_err());
        store.now += LIFETIME - 1;
        store.approve(&id, &big)?;
        store.now += 1;
        assert!(store.read(&id).is_err());
        assert!(store.retire(&id, Some(&big), File::sync_all).is_err());
        let next = store.submit(BODY)?;
        assert_ne!(id, next);
        assert_eq!(store.dir.read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn refuse_links_substitution_corruption_and_loose_permissions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open(&temp.path().join("state"))?;
        let first = store.submit(BODY)?;
        let second = store.submit(OTHER)?;
        let path = store.dir.join(&first);
        let other = store.dir.join(&second);
        assert_eq!(store.dir.metadata()?.mode() & 0o777, 0o700);
        assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
        for bad in ["", "..", "../x", &"A".repeat(ID_LEN), &format!("/{first}")] {
            assert!(store.read(bad).is_err());
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(store.read(&first).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let alias = temp.path().join("alias");
        fs::hard_link(&path, &alias)?;
        assert!(store.read(&first).is_err());
        fs::remove_file(alias)?;
        let mut contents = fs::read(&path)?;
        *contents.last_mut().unwrap() ^= 1;
        fs::write(&path, contents)?;
        assert!(store.read(&first).is_err());
        fs::copy(&other, &path)?;
        assert!(store.read(&first).is_err());
        fs::remove_file(&path)?;
        symlink(&other, &path)?;
        assert!(store.retire(&first, None, File::sync_all).is_err());
        assert_eq!(store.read(&second)?.payload, OTHER);
        let alias = tempfile::tempdir()?;
        fs::set_permissions(alias.path(), fs::Permissions::from_mode(0o700))?;
        symlink(&store.dir, alias.path().join(DIRECTORY))?;
        assert!(Store::open(alias.path()).is_err());
        Ok(())
    }
}
