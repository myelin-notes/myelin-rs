use std::{sync::Once, time::Duration};

use gpui::BackgroundExecutor;
use myelin_core::repository::remote::{Error, HttpClient, Method, Request, Response, Result};

// A full-repository tarball can be large; core caps single files at 100 MB.
const MAX_BODY: u64 = 512 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
    executor: BackgroundExecutor,
}

pub(crate) fn install_provider() {
    static PROVIDER: Once = Once::new();
    // The deprecation is only about missing post-quantum suites, which GitHub does not need.
    #[allow(deprecated)]
    PROVIDER.call_once(|| drop(rustls::crypto::ring::default_provider().install_default()));
}

impl Http {
    pub fn new(executor: BackgroundExecutor) -> Self {
        install_provider();
        // Redirects come back to core, which must not forward the token to the archive host.
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        Self { agent, executor }
    }
}

fn network(e: impl ToString) -> Error {
    Error::Network(e.to_string())
}

fn blocking(agent: &ureq::Agent, r: Request) -> Result<Response> {
    let method = match r.method {
        Method::Get => ureq::http::Method::GET,
        Method::Post => ureq::http::Method::POST,
        Method::Put => ureq::http::Method::PUT,
        Method::Patch => ureq::http::Method::PATCH,
    };
    let mut builder = ureq::http::Request::builder().method(method).uri(r.url);
    for (k, v) in r.headers {
        builder = builder.header(k, v);
    }
    let response = agent
        .run(builder.body(r.body).map_err(network)?)
        .map_err(network)?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_owned())))
        .collect();
    let body = response
        .into_body()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(network)?;
    Ok(Response {
        status,
        headers,
        body,
    })
}

// Requests run on the executor's threads so core's concurrent downloads actually overlap.
impl HttpClient for Http {
    async fn send(&self, request: Request) -> Result<Response> {
        let agent = self.agent.clone();
        self.executor
            .spawn(async move { blocking(&agent, request) })
            .await
    }

    async fn sleep(&self, d: Duration) {
        self.executor.timer(d).await;
    }
}

const MAX_IMAGE: u64 = 8 * 1024 * 1024;

struct Images(ureq::Agent);

/// The client behind gpui's `img()`; gpui caches each decoded URL, so a reopened menu never refetches.
pub fn images() -> std::sync::Arc<dyn gpui::http_client::HttpClient> {
    install_provider();
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    std::sync::Arc::new(Images(agent))
}

impl gpui::http_client::HttpClient for Images {
    fn get(
        &self,
        url: &str,
        _follow_redirects: bool,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<gpui::http_client::HttpResponse>>
    {
        let (agent, url) = (self.0.clone(), url.to_owned());
        let (tx, rx) = futures::channel::oneshot::channel();
        // ureq blocks, and avatar fetches are rare enough that a short-lived thread beats a pool.
        std::thread::spawn(move || {
            let fetch = || -> anyhow::Result<_> {
                let mut response = agent.get(&url).call()?;
                let status = response.status();
                let body = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_IMAGE)
                    .read_to_vec()?;
                Ok(gpui::http_client::HttpResponse { status, body })
            };
            drop(tx.send(fetch()));
        });
        Box::pin(async move { rx.await? })
    }
}
