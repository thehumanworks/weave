//! The OpenAI key belongs to this OS user, outside workflow and run data.
//! Only the HTTP transport needs to see it. Never forward native error text
//! (including D-Bus replies) to logs, the terminal or a durable run record.
use std::{env, ffi::OsString};

use anyhow::{Context, Result, anyhow, ensure};
use zeroize::Zeroizing;

pub const MAX_KEY_BYTES: usize = 4096;
const VARIABLE: &str = "OPENAI_API_KEY";
const SERVICE: &str = "weave.openai";

/// Deliberately has no Debug, Display, Clone or serialization implementation.
pub struct ApiKey(Zeroizing<Vec<u8>>);

impl ApiKey {
    pub fn new(value: String) -> Result<Self> {
        Self::from_bytes(value.into_bytes())
    }

    fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        let bytes = Zeroizing::new(bytes);
        ensure!(
            (1..=MAX_KEY_BYTES).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_graphic),
            "expected an OpenAI key of 1–4096 printable ASCII characters without spaces"
        );
        Ok(Self(bytes))
    }

    #[cfg(any(test, not(feature = "test-transport")))]
    pub(crate) fn expose(&self) -> &str {
        str::from_utf8(&self.0).expect("validated ASCII key")
    }
}

pub fn openai_env_set() -> bool {
    env::var_os(VARIABLE)
        .map(|v| Zeroizing::new(v.into_encoded_bytes()))
        .is_some()
}

// Do not fall through to a different account on an invalid override.
fn resolve(
    environment: Option<OsString>,
    read: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<(&'static str, Option<ApiKey>)> {
    if let Some(value) = environment {
        let key =
            ApiKey::from_bytes(value.into_encoded_bytes()).context("invalid OPENAI_API_KEY")?;
        return Ok(("environment", Some(key)));
    }
    match read()? {
        Some(bytes) => Ok((
            "stored",
            Some(ApiKey::from_bytes(bytes).context("invalid stored OpenAI key")?),
        )),
        None => Ok(("missing", None)),
    }
}

pub fn status() -> Result<&'static str> {
    Ok(resolve(env::var_os(VARIABLE), || store(Operation::Read))?.0)
}

#[cfg(not(feature = "test-transport"))]
pub(crate) fn openai_key() -> Result<ApiKey> {
    resolve(env::var_os(VARIABLE), || store(Operation::Read))?
        .1
        .context("set OPENAI_API_KEY or save a key with weave key set")
}

pub fn save_openai_key(key: ApiKey) -> Result<()> {
    store(Operation::Save(&key))?;
    Ok(())
}

/// Idempotent. This affects only the stored key, even with an override.
pub fn remove_openai_key() -> Result<()> {
    store(Operation::Remove)?;
    Ok(())
}

enum Operation<'a> {
    Read,
    Save(&'a ApiKey),
    Remove,
}

#[cfg(target_os = "macos")]
fn store(operation: Operation<'_>) -> Result<Option<Vec<u8>>> {
    use security_framework::passwords::{self, PasswordOptions};
    // errSecItemNotFound. Treat denial, cancellation and all other statuses
    // as failures, including on SecItemDelete.
    const NOT_FOUND: i32 = -25300;
    let result = match operation {
        Operation::Read => {
            passwords::generic_password(PasswordOptions::new_generic_password(SERVICE, VARIABLE))
                .map(Some)
        }
        Operation::Save(key) => {
            passwords::set_generic_password(SERVICE, VARIABLE, &key.0).map(|_| None)
        }
        Operation::Remove => passwords::delete_generic_password(SERVICE, VARIABLE).map(|_| None),
    };
    match result {
        Ok(value) => Ok(value),
        Err(e) if e.code() == NOT_FOUND && !matches!(operation, Operation::Save(_)) => Ok(None),
        Err(e) => Err(anyhow!(
            "macOS Keychain access failed ({}). Unlock the keychain and allow access",
            e.code()
        )),
    }
}

#[cfg(target_os = "linux")]
fn store(operation: Operation<'_>) -> Result<Option<Vec<u8>>> {
    use secret_service::{EncryptionType, Error, SecretService};
    use std::{collections::HashMap, time::Duration};

    async fn access(operation: Operation<'_>) -> Result<Option<Vec<u8>>, Error> {
        let service = SecretService::connect(EncryptionType::Dh).await?;
        let collection = service.get_default_collection().await?;
        collection.ensure_unlocked().await?;
        let attrs = HashMap::from([("service", SERVICE), ("account", VARIABLE)]);
        let items = collection.search_items(attrs.clone()).await?;
        let item = match items.as_slice() {
            [] => None,
            [item] => {
                item.ensure_unlocked().await?;
                Some(item)
            }
            _ => return Err(Error::NoResult),
        };
        match (operation, item) {
            (Operation::Read, Some(item)) => return item.get_secret().await.map(Some),
            (Operation::Remove, Some(item)) => item.delete().await?,
            (Operation::Save(key), Some(item)) => item.set_secret(&key.0, "text/plain").await?,
            (Operation::Save(key), None) => {
                collection
                    .create_item("Weave OpenAI API key", attrs, &key.0, true, "text/plain")
                    .await?;
            }
            _ => (),
        }
        Ok(None)
    }

    // Bound the whole operation, including a silent bus or unanswered prompt.
    // Dropping the future stops polling it. A sent mutation may have committed.
    ensure!(
        tokio::runtime::Handle::try_current().is_err(),
        "call Secret Service outside the request runtime"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), access(operation)).await
            .context("Secret Service timed out. Check the saved key before retrying")?
            .map_err(|error| match error {
                Error::Locked => anyhow!("unlock your default Secret Service collection"),
                Error::NoResult => anyhow!("check the default Secret Service collection and duplicate Weave keys"),
                _ => anyhow!("Secret Service unavailable or access denied. Check the session bus and default collection"),
            })
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn store(_: Operation<'_>) -> Result<Option<Vec<u8>>> {
    Err(anyhow!("no supported credential store. Set OPENAI_API_KEY"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn override_never_reads_the_store_even_when_invalid() {
        let no_store = || panic!("unexpected store lookup");
        let (source, key) = resolve(Some("synthetic-live".into()), no_store).unwrap();
        assert_eq!(source, "environment");
        assert!(key.unwrap().expose() == "synthetic-live");
        for bad in [
            OsString::new(),
            "synthetic secret".into(),
            "synthetic\r\nHeader: value".into(),
            "synthetic\0".into(),
            OsString::from_vec(vec![0xff]),
        ] {
            let err = resolve(Some(bad), no_store).err().unwrap();
            assert!(err.to_string().contains(VARIABLE));
            assert!(!format!("{err:#}").contains("synthetic"));
        }
    }

    #[test]
    fn stored_missing_invalid_and_unavailable_are_distinct() {
        let (source, key) = resolve(None, || Ok(Some(b"synthetic-stored".to_vec()))).unwrap();
        assert_eq!(source, "stored");
        assert!(key.unwrap().expose() == "synthetic-stored");
        let (source, key) = resolve(None, || Ok(None)).unwrap();
        assert_eq!(source, "missing");
        assert!(key.is_none());
        let error = resolve(None, || Ok(Some(b"synthetic\n".to_vec())))
            .err()
            .unwrap();
        assert!(!format!("{error:#}").contains("synthetic"));
        assert!(resolve(None, || Err(anyhow!("unavailable"))).is_err());
    }

    #[test]
    fn accept_opaque_ascii_without_requiring_a_provider_prefix() {
        assert!(ApiKey::new("aB.12_~+/=-".into()).is_ok());
        assert!(ApiKey::new("x".repeat(4096)).is_ok());
        assert!(ApiKey::new("x".repeat(4097)).is_err());
        assert!(ApiKey::new("synthetic😀".into()).is_err());
    }
}
