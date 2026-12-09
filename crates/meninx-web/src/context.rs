//! Browser contexts: a CEF request context of its own (cookies, cache, proxy) for the views of
//! one remote server, so their `localhost` can be routed to that server (`docs/remote-browser.md`).
//! Views without a context use CEF's global one (this PC's network, as before).
//!
//! Checked in CEF 156 by `examples/proxy_spike.rs`:
//! - Chromium sends loopback hosts direct unless the bypass list lifts that with `<-loopback>`:
//!   a PAC script is never asked about them, and `<-loopback>;*` still sends `localhost` direct
//!   (`*` bypasses everything). Only `fixed_servers` + `<-loopback>` sends loopback to the
//!   proxy, so a context sends everything to its SOCKS5 proxy and the proxy decides (loopback to
//!   the server, the rest dialled from this PC, or everything to the server).
//! - `set_preference` fails without a message when its `error` argument is cef-rs's empty
//!   `CefString::default()` (a null `cef_string_t*`): pass an allocated string.

use cef::*;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use crate::devtools::on_ui;

/// Where a context's requests go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proxy {
    /// No proxy (this PC's network).
    Direct,
    /// Every request, loopback included, through this SOCKS5 proxy (which decides where each
    /// connection goes).
    Socks5(SocketAddr),
}

impl Proxy {
    /// Chromium's `proxy` preference: (mode, server, bypass_list).
    fn preference(&self) -> (&'static str, String, &'static str) {
        match self {
            Proxy::Direct => ("direct", String::new(), ""),
            // Chromium never proxies loopback unless `<-loopback>` lifts its implicit bypass.
            Proxy::Socks5(addr) => ("fixed_servers", format!("socks5://{addr}"), "<-loopback>"),
        }
    }
}

/// `cef::RequestContext` is ref-counted and thread-safe; the Rust wrapper is just not marked so.
pub(crate) struct SendContext(pub RequestContext);
// SAFETY: CefRequestContext is a ref-counted CEF object with atomic counts; it is passed to
// `browser_host_create_browser` from any thread and its UI-thread-only methods
// (`set_preference`) are only called inside `on_ui`.
unsafe impl Send for SendContext {}
// SAFETY: see above; the wrapper only holds the ref-counted pointer.
unsafe impl Sync for SendContext {}

struct Inner {
    context: SendContext,
    /// The proxy last set.
    proxy: Mutex<Proxy>,
}

/// A request context of its own: cookies, cache and proxy separate from the global one. Cheap to
/// clone. Pass it in [`crate::ViewOptions::context`].
#[derive(Clone)]
pub struct BrowserContext(Arc<Inner>);

impl std::fmt::Debug for BrowserContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserContext")
            .field("proxy", &*self.0.proxy.lock().unwrap())
            .finish()
    }
}

wrap_request_context_handler! {
    struct ContextHandler {
        proxy: Proxy,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            let Some(ctx) = request_context else { return };
            crate::scheme::install_factories_on(ctx);
            no_session_restore(ctx);
            apply(ctx, self.proxy);
        }
    }
}

wrap_completion_callback! {
    struct Done;

    impl CompletionCallback {
        fn on_complete(&self) {}
    }
}

impl BrowserContext {
    /// A context with its cache in `<data>/cef/<name>` (`name`: one folder name such as
    /// `server-<id>`; the same name finds the same cookies again after a restart). CEF's Chrome
    /// runtime only creates profiles directly below its root cache folder ("Cannot create
    /// profile" otherwise), so `name` cannot have separators.
    pub fn new(runtime: &crate::WebRuntime, name: &str, proxy: Proxy) -> anyhow::Result<Self> {
        if let Some(reason) = runtime.unavailable_reason() {
            anyhow::bail!("web views are off: {reason}");
        }
        if name.is_empty()
            || name == "default"
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            anyhow::bail!("bad browser context name {name:?}");
        }
        Self::create(runtime, name, proxy)
    }

    /// This PC's context: the profile of CEF's `cache_path` (`<data>/cef/default`) with no
    /// proxy. Local tabs use it instead of CEF's global context, whose profile Chrome's runtime
    /// picks itself: the one `Local State` names last used, which becomes a remote server's
    /// `server-<id>` once one of its tabs was active. After a restart, tabs without a context
    /// then opened in the server's profile with its SOCKS proxy (this PC's `localhost` went to
    /// the server, `ERR_SOCKS_CONNECTION_FAILED`; `examples/profile_spike.rs`).
    pub fn local(runtime: &crate::WebRuntime) -> anyhow::Result<Self> {
        if let Some(reason) = runtime.unavailable_reason() {
            anyhow::bail!("web views are off: {reason}");
        }
        Self::create(runtime, crate::runtime::DEFAULT_PROFILE, Proxy::Direct)
    }

    fn create(_runtime: &crate::WebRuntime, name: &str, proxy: Proxy) -> anyhow::Result<Self> {
        let root = crate::runtime::cache_root()
            .ok_or_else(|| anyhow::anyhow!("CEF is not initialised"))?;
        // CEF checks "child of root_cache_path" on the strings: keep the root's spelling as is.
        let path = root.join(name).to_string_lossy().into_owned();
        // The Chrome runtime creates the profile synchronously: create the context on the UI
        // thread. The proxy is applied when CEF reports the context initialised.
        let (tx, rx) = std::sync::mpsc::channel();
        on_ui(move || {
            let settings = RequestContextSettings {
                cache_path: CefString::from(path.as_str()),
                persist_session_cookies: true as _,
                ..Default::default()
            };
            let mut handler = ContextHandler::new(proxy);
            let ctx = request_context_create_context(Some(&settings), Some(&mut handler));
            let _ = tx.send(ctx.map(SendContext));
        });
        let context = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .ok()
            .flatten()
            .ok_or_else(|| anyhow::anyhow!("request_context_create_context failed"))?;
        Ok(Self(Arc::new(Inner {
            context,
            proxy: Mutex::new(proxy),
        })))
    }

    /// Changes where the context's requests go (e.g. the proxy's port after a reconnect) and
    /// drops its open connections so pages reconnect through the new route.
    pub fn set_proxy(&self, proxy: Proxy) {
        *self.0.proxy.lock().unwrap() = proxy;
        let inner = self.0.clone();
        on_ui(move || {
            let mut ctx = inner.context.0.clone();
            apply(&mut ctx, proxy);
            // A null callback crashed CEF 156 (spike): pass one that does nothing.
            ctx.close_all_connections(Some(&mut Done::new()));
        });
    }

    /// The proxy last set.
    pub fn proxy(&self) -> Proxy {
        *self.0.proxy.lock().unwrap()
    }

    pub(crate) fn raw(&self) -> RequestContext {
        self.0.context.0.clone()
    }
}

/// Chrome's "on startup" choice of the profile, fixed to the new tab page (5; 1 would continue
/// where the user left off). With the Chrome runtime style (windowed browsers) the profile's
/// session service records every tab's window; when the first browser of a run was created for
/// the profile it restored the previous run's windows, each a native "Chromium" window of its
/// own that no view owns: a canvas page there answered "not a canvas tab of Meninx", and the
/// tab that was just opened stayed empty until it was clicked again
/// (`docs/windowed-browser.md`, "Chrome restores windows"). The app restores its tabs itself.
/// UI thread.
fn no_session_restore(ctx: &mut RequestContext) {
    let Some(mut value) = value_create() else { return };
    value.set_int(5);
    // Not `CefString::default()`: see `apply`.
    let mut error = CefString::from(" ");
    let ok = ctx.set_preference(Some(&"session.restore_on_startup".into()), Some(&mut value), Some(&mut error));
    if ok != 1 {
        tracing::warn!(error = %error, "browser context: session restore not turned off");
    }
}

/// Sets Chromium's `proxy` preference on `ctx` (UI thread).
fn apply(ctx: &mut RequestContext, proxy: Proxy) {
    let (mode, server, bypass) = proxy.preference();
    let (Some(mut dict), Some(mut value)) = (dictionary_value_create(), value_create()) else {
        return;
    };
    let set = |k: &str, v: &str| {
        dict.set_string(Some(&k.into()), Some(&v.into()));
    };
    set("mode", mode);
    if !server.is_empty() {
        set("server", &server);
    }
    if !bypass.is_empty() {
        set("bypass_list", bypass);
    }
    value.set_dictionary(Some(&mut dict));
    // Not `CefString::default()`: that is a null pointer and CEF then refuses the call.
    let mut error = CefString::from(" ");
    let ok = ctx.set_preference(Some(&"proxy".into()), Some(&mut value), Some(&mut error));
    if ok == 1 {
        tracing::debug!(?proxy, "browser context proxy set");
    } else {
        tracing::warn!(?proxy, error = %error, "browser context proxy refused");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences() {
        let a: SocketAddr = "127.0.0.1:4321".parse().unwrap();
        assert_eq!(
            Proxy::Socks5(a).preference(),
            (
                "fixed_servers",
                "socks5://127.0.0.1:4321".to_owned(),
                "<-loopback>"
            )
        );
        assert_eq!(Proxy::Direct.preference().0, "direct");
    }
}
