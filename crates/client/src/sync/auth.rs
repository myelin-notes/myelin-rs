use gpui::BackgroundExecutor;
use myelin_core::repository::remote::{Error, Result, oauth::AuthBrowser};

use super::Main;

// Registered on the GitHub OAuth app alongside `http://127.0.0.1/oauth/callback`.
#[cfg(any(target_os = "ios", target_os = "android"))]
const MOBILE_SCHEME: &str = "com.github.wintersteve25.myelin";
#[cfg(any(target_os = "ios", target_os = "android"))]
const MOBILE_REDIRECT: &str = "com.github.wintersteve25.myelin://oauth/callback";

#[cfg(target_os = "android")]
pub use android::{Browser, deep_link};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use desktop::Browser;
#[cfg(target_os = "ios")]
pub use ios::{Browser, cancel};

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod desktop {
    use std::time::Duration;

    use futures::future::{Either, select};

    use super::*;
    use crate::sync::loopback::Loopback;

    const TIMEOUT: Duration = Duration::from_secs(300);

    /// The system browser, with a loopback server catching the redirect.
    pub struct Browser {
        main: Main,
        executor: BackgroundExecutor,
        loopback: Loopback,
    }

    impl Browser {
        pub fn start(
            main: Main,
            executor: BackgroundExecutor,
            title: &str,
            message: &str,
        ) -> Result<Self> {
            let loopback = Loopback::start(title, message).map_err(|e| {
                Error::Network(format!("Could not start the sign-in listener: {e}"))
            })?;
            Ok(Self {
                main,
                executor,
                loopback,
            })
        }
    }

    impl AuthBrowser for Browser {
        fn redirect_uri(&self) -> String {
            self.loopback.redirect_uri()
        }

        async fn open(&self, url: &str) -> Result<()> {
            let url = url.to_owned();
            self.main.run(move |cx| cx.open_url(&url)).await
        }

        async fn redirect(&self) -> Result<String> {
            let received = self
                .loopback
                .received()
                .ok_or_else(|| Error::Invalid("Sign-in has already started.".into()))?;
            match select(received, self.executor.timer(TIMEOUT)).await {
                Either::Left((Ok(url), _)) => Ok(url),
                Either::Left((Err(_), _)) => Err(Error::Network(
                    "Sign-in listener stopped before the browser returned.".into(),
                )),
                Either::Right(_) => Err(Error::Network(
                    "Timed out waiting for the browser to finish sign-in.".into(),
                )),
            }
        }
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use std::sync::Mutex;

    use super::*;

    /// ASWebAuthenticationSession captures the custom-scheme redirect inside its own browser sheet.
    pub struct Browser {
        url: Mutex<Option<String>>,
    }

    impl Browser {
        pub fn start(_: Main, _: BackgroundExecutor, _: &str, _: &str) -> Result<Self> {
            Ok(Self {
                url: Mutex::new(None),
            })
        }
    }

    pub async fn cancel() {
        let _ = platform_adapter::web_auth::cancel().await;
    }

    impl AuthBrowser for Browser {
        fn redirect_uri(&self) -> String {
            MOBILE_REDIRECT.into()
        }

        async fn open(&self, url: &str) -> Result<()> {
            *self.url.lock().unwrap() = Some(url.to_owned());
            Ok(())
        }

        async fn redirect(&self) -> Result<String> {
            let url = self
                .url
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| Error::Invalid("Sign-in has not started.".into()))?;
            platform_adapter::web_auth::authenticate(&url, MOBILE_SCHEME)
                .await
                .map_err(|e| Error::Network(e.to_string()))
        }
    }
}

#[cfg(target_os = "android")]
mod android {
    use std::sync::Mutex;

    use futures::{StreamExt, channel::mpsc};

    use super::*;

    static PENDING: Mutex<Option<mpsc::UnboundedSender<String>>> = Mutex::new(None);

    /// Feeds `Application::on_open_urls`; only the redirect for a sign-in in progress is kept.
    pub fn deep_link(urls: Vec<String>) {
        if let Some(url) = urls.into_iter().find(|u| u.starts_with(MOBILE_REDIRECT))
            && let Some(tx) = &*PENDING.lock().unwrap()
        {
            let _ = tx.unbounded_send(url);
        }
    }

    /// The system browser, returning through the app's registered deep link.
    pub struct Browser {
        main: Main,
        received: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    }

    impl Browser {
        pub fn start(main: Main, _: BackgroundExecutor, _: &str, _: &str) -> Result<Self> {
            let (tx, rx) = mpsc::unbounded();
            *PENDING.lock().unwrap() = Some(tx);
            Ok(Self {
                main,
                received: Mutex::new(Some(rx)),
            })
        }
    }

    impl Drop for Browser {
        fn drop(&mut self) {
            *PENDING.lock().unwrap() = None;
        }
    }

    impl AuthBrowser for Browser {
        fn redirect_uri(&self) -> String {
            MOBILE_REDIRECT.into()
        }

        async fn open(&self, url: &str) -> Result<()> {
            let url = url.to_owned();
            self.main.run(move |cx| cx.open_url(&url)).await
        }

        async fn redirect(&self) -> Result<String> {
            let mut rx = self
                .received
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| Error::Invalid("Sign-in has already started.".into()))?;
            rx.next()
                .await
                .ok_or_else(|| Error::Network("OAuth sign-in was cancelled.".into()))
        }
    }
}
