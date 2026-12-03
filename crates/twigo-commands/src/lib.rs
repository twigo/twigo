//! The command table: a handler for each command of
//! [`twigo_ipc::commands!`], which a transport serves to its pages. The app's
//! shell serves it through Tauri's IPC, and the development host through a
//! WebSocket; neither keeps a handler of its own.
//!
//! A handler takes the page that sent the command where it is bound to one,
//! its request, and a [`Sink`] for its channel's messages, and answers either
//! now, on the transport's thread in the order the commands arrive, or later,
//! as a future the transport runs.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod handlers;
mod sink;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;
use twigo_core::{Core, Window};
use twigo_ipc::command::Command;
use twigo_ipc::{ErrorCode, IpcError, Message};
use twigo_log::Log;

pub use sink::{Outbox, Sink};

/// A future of a command that answers later.
pub type Later<T> = Pin<Box<dyn Future<Output = Result<T, IpcError>> + Send>>;

/// A command's answer: now, as the plain ones that a page sends as it
/// scrolls and types answer in the order they came, or later.
pub enum Answer<T> {
    Now(Result<T, IpcError>),
    Later(Later<T>),
}

impl<T> Answer<T> {
    fn later(answer: impl Future<Output = Result<T, IpcError>> + Send + 'static) -> Self {
        Self::Later(Box::pin(answer))
    }
}

/// What a command needs of its host that only the host can do natively.
pub trait Host: Send + Sync {
    /// Where the person chose to save a file named `name` for the window
    /// `label`; None when they cancelled.
    fn save_path(&self, label: &str, name: String, filter: Filter) -> Later<Option<PathBuf>>;

    /// Opens `url`, which the handler has checked, in the person's browser.
    fn open_url(&self, url: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Shows `path` in the file manager.
    fn reveal(&self, path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
}

/// The kind of file a save offers: its name and extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

/// What sent a command, as its transport knows it: the page, the request
/// and the channel, which the table asks for in that order and only where
/// the command takes them.
pub trait Caller {
    /// The page that sent the command, or why the command reaches none,
    /// as `window.gone`.
    fn page(&mut self) -> Result<Arc<Window>, IpcError>;

    fn request(&mut self) -> Result<&Value, IpcError>;

    /// Where the command's messages go to its page.
    fn channel(&mut self) -> Result<Outbox, IpcError>;
}

/// What a page-bound handler takes: the page, or nothing for a command bound
/// to none, which a page that has ended can still send.
pub trait Sender: Sized {
    fn take(caller: &mut dyn Caller) -> Result<Self, IpcError>;
}

impl Sender for Arc<Window> {
    fn take(caller: &mut dyn Caller) -> Result<Self, IpcError> {
        caller.page()
    }
}

impl Sender for () {
    fn take(_: &mut dyn Caller) -> Result<Self, IpcError> {
        Ok(())
    }
}

/// What every handler reaches.
pub struct Cx<'a> {
    pub core: &'a Arc<Core>,
    pub log: &'a Arc<Log>,
    pub host: &'a Arc<dyn Host>,
    /// The caller's window, which the webview's diagnostics name.
    pub label: &'a str,
}

/// A command's handler.
pub trait Handler: Command {
    /// `Arc<Window>` for a command bound to the page that sent it, `()` for
    /// one bound to none.
    type Page: Sender;

    fn run(
        cx: &Cx<'_>,
        page: Self::Page,
        request: Self::Request,
        sink: Sink<Self::Message>,
    ) -> Answer<Self::Response>;
}

/// The table over a core, which a transport calls for each command.
pub struct Table {
    core: Arc<Core>,
    log: Arc<Log>,
    host: Arc<dyn Host>,
}

impl Table {
    pub fn new(core: Arc<Core>, log: Arc<Log>, host: Arc<dyn Host>) -> Self {
        Self { core, log, host }
    }

    /// Runs the command `name` that the window `label` sent, its answer as
    /// JSON. A name the table does not have answers `internal.request`, as a
    /// request the command cannot read does.
    pub fn call(&self, name: &str, label: &str, caller: &mut dyn Caller) -> Answer<Box<RawValue>> {
        let Some(route) = route(name) else {
            return Answer::Now(Err(IpcError::new(
                ErrorCode::InternalRequest,
                format!("there is no command {name}"),
            )));
        };
        let cx = Cx {
            core: &self.core,
            log: &self.log,
            host: &self.host,
            label,
        };
        (route.call)(&cx, caller)
    }
}

struct Route {
    name: &'static str,
    call: fn(&Cx<'_>, &mut dyn Caller) -> Answer<Box<RawValue>>,
}

impl Route {
    const fn of<H: Handler>() -> Self {
        Self {
            name: H::NAME,
            call: call::<H>,
        }
    }
}

macro_rules! routes {
    ($($command:ty),* $(,)?) => {
        static ROUTES: &[Route] = &[$(Route::of::<$command>()),*];
    };
}

twigo_ipc::commands!(routes);

fn route(name: &str) -> Option<&'static Route> {
    ROUTES.iter().find(|route| route.name == name)
}

fn call<H: Handler>(cx: &Cx<'_>, caller: &mut dyn Caller) -> Answer<Box<RawValue>> {
    let page = match H::Page::take(caller) {
        Ok(page) => page,
        Err(error) => return Answer::Now(Err(error)),
    };
    let request = match caller.request().and_then(|request| {
        H::Request::deserialize(request).map_err(|error| {
            IpcError::new(
                ErrorCode::InternalRequest,
                format!("{} cannot read its request: {error}", H::NAME),
            )
        })
    }) {
        Ok(request) => request,
        Err(error) => return Answer::Now(Err(error)),
    };
    let sink = if <H::Message as Message>::CHANNEL {
        match caller.channel() {
            Ok(outbox) => Sink::new(H::NAME, outbox),
            Err(error) => return Answer::Now(Err(error)),
        }
    } else {
        Sink::none(H::NAME)
    };
    match H::run(cx, page, request, sink) {
        Answer::Now(answered) => Answer::Now(answered.and_then(json::<H>)),
        Answer::Later(answer) => Answer::later(async move {
            let answered = twigo_panic::contain("command", answer)
                .await
                .unwrap_or_else(|_| Err(IpcError::panicked("this command")))
                .and_then(json::<H>);
            if let Err(error) = &answered {
                tracing::info!(code = %error.code, "a command answered an error");
            }
            answered
        }),
    }
}

fn json<H: Handler>(response: H::Response) -> Result<Box<RawValue>, IpcError> {
    serde_json::value::to_raw_value(&response).map_err(|error| {
        IpcError::new(
            ErrorCode::InternalIpc,
            format!("the answer of {} does not serialize: {error}", H::NAME),
        )
    })
}
