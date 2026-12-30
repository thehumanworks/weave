//! The production destination is fixed. Test binaries only talk to loopback
//! and send a literal fixture key, never a user credential.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use reqwest::{Client, header::CONTENT_TYPE, redirect, retry};

pub(super) fn send(
    body: Vec<u8>,
    timeout: Option<Duration>,
    cancel: &AtomicBool,
) -> Result<String> {
    #[cfg(not(feature = "test-transport"))]
    {
        let key = crate::credentials::openai_key()?;
        post(
            "https://api.openai.com/v1/decisions",
            key.expose(),
            body,
            timeout,
            cancel,
        )
    }
    #[cfg(feature = "test-transport")]
    {
        const KEY: &str = "weave-test-key";
        let port = std::env::var("WEAVE_TEST_DECISIONS_PORT")
            .ok()
            .and_then(|port| port.parse::<std::num::NonZeroU16>().ok())
            .context("test build needs WEAVE_TEST_DECISIONS_PORT")?;
        ensure!(
            std::env::var("OPENAI_API_KEY").as_deref() == Ok(KEY),
            "test build requires the fixture key"
        );
        post(
            &format!("http://127.0.0.1:{port}/v1/decisions"),
            KEY,
            body,
            timeout,
            cancel,
        )
    }
}

pub(super) fn post(
    url: &str,
    key: &str,
    body: Vec<u8>,
    timeout: Option<Duration>,
    cancel: &AtomicBool,
) -> Result<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting Decisions client")?;
    let result = runtime.block_on(async {
        let request = async {
            let client = Client::builder()
                .redirect(redirect::Policy::none())
                .retry(retry::never())
                .no_proxy()
                .build()
                .map_err(|_| anyhow!("cannot start Decisions client"))?;
            let mut response = client
                .post(url)
                .bearer_auth(key)
                .header(CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await
                .map_err(|_| anyhow!("Decisions connection failed"))?;
            let status = response.status();
            ensure!(status.is_success(), "Decisions HTTP {}", status.as_u16());
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("cannot read Decisions response"))?
            {
                ensure!(
                    bytes.len() + chunk.len() <= crate::process::STDOUT_LIMIT,
                    "Decisions response exceeds 1 MiB"
                );
                bytes.extend_from_slice(&chunk);
            }
            String::from_utf8(bytes).map_err(|_| anyhow!("invalid Decisions response encoding"))
        };
        // Poll the same future through connect, headers and body. Dropping the
        // future on cancellation also drops the client and the in-flight request.
        let mut request = std::pin::pin!(async {
            match timeout {
                Some(limit) => tokio::time::timeout(limit, request)
                    .await
                    .context("Decisions request timed out")?,
                None => request.await,
            }
        });
        loop {
            ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
            if let Ok(outcome) = tokio::time::timeout(Duration::from_millis(20), &mut request).await
            {
                return outcome;
            }
        }
    });
    // A blocked OS resolver may outlive the deadline. Never join it, or leave
    // the HTTP future running in a detached worker after cancellation.
    runtime.shutdown_background();
    result
}
