//! What each writing-system key of the active keyboard layout types, and
//! every change of that layout (ARCHITECTURE 5.2). WebKit has no Keyboard
//! Map API, so the keybinding service learns the layout from here.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

#[cfg(feature = "os")]
mod keys;
#[cfg(all(feature = "os", target_os = "linux"))]
pub mod linux;
#[cfg(all(feature = "os", target_os = "macos"))]
pub mod macos;
mod watch;
#[cfg(all(feature = "os", windows))]
mod win32;

#[cfg(feature = "os")]
use std::marker::PhantomData;

#[cfg(all(feature = "os", target_os = "linux"))]
use linux as platform;
#[cfg(all(feature = "os", target_os = "macos"))]
use macos as platform;
use twigo_ipc::{ErrorCode, IpcError};
pub use twigo_ipc::{KeyMapping, KeyboardLayout};
pub use watch::{LayoutWatch, Subscription};
#[cfg(all(feature = "os", windows))]
use win32 as platform;

/// Proof that the caller runs on the UI thread, the only one where the OS's
/// layout APIs answer for the app: TIS is not thread safe and must run on
/// the main thread of a UI app, GDK only on the thread that initialised GTK,
/// and Windows keeps an input language per GUI thread.
#[cfg(feature = "os")]
#[derive(Clone, Copy)]
pub struct MainThread(PhantomData<*const ()>);

#[cfg(feature = "os")]
impl MainThread {
    /// None off the main thread on macOS, off GTK's thread on Linux, and on
    /// a thread without windows on Windows.
    pub fn new() -> Option<Self> {
        platform::is_main_thread().then_some(Self(PhantomData))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the keyboard layout cannot be read: {0}")]
    Unavailable(String),
    #[error("no installed keyboard layout {0}")]
    NotFound(String),
}

impl From<&Error> for IpcError {
    fn from(error: &Error) -> Self {
        let code = match error {
            Error::Unavailable(_) => ErrorCode::KeyboardUnavailable,
            Error::NotFound(_) => ErrorCode::KeyboardNotFound,
        };
        IpcError::new(code, error.to_string())
    }
}
