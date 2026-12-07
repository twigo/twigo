//! The files a person writes beside Twigo's own (ARCHITECTURE 4.8, 5.2):
//! `settings.json` and `keybindings.json`, which the core reads, watches
//! and saves for the pages, and the schema the app's editor checks
//! `settings.json` against.

use std::path::PathBuf;

use twigo_ipc::{
    ErrorCode, IpcError, KeybindingsFile, SaveUserFile, Settings, UserFile, UserFileSaved,
    UserFileText,
};

use crate::Core;
use crate::windows::Window;

impl Core {
    /// A user file's text as it is on disk; then `send` gets it again
    /// whenever its bytes change, until it says the page is gone.
    pub async fn follow_user_file(
        &self,
        _: &Window,
        _: UserFile,
        _: impl FnMut(UserFileText) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        not_yet()
    }

    /// Writes the app's editor's text of a user file, refused when the file
    /// on disk is no longer the one it was edited from.
    pub async fn user_file_save(&self, _: SaveUserFile) -> Result<UserFileSaved, IpcError> {
        not_yet()
    }

    /// What Reveal shows of a user file: the file, or its directory while
    /// the file does not exist.
    pub fn user_file_to_reveal(&self, _: UserFile) -> Result<PathBuf, IpcError> {
        not_yet()
    }

    /// The settings as `settings.json` sets them, without its `[context:…]`
    /// sections; then `send` gets them again at each change, until it says
    /// the page is gone.
    pub async fn follow_settings(
        &self,
        _: &Window,
        _: impl FnMut(Settings) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        not_yet()
    }

    /// The rules of `keybindings.json` Rust could read, with what it could
    /// not; then `send` gets them again at each change, until it says the
    /// page is gone.
    pub async fn follow_keybindings(
        &self,
        _: &Window,
        _: impl FnMut(KeybindingsFile) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        not_yet()
    }

    /// The JSON Schema of `settings.json`, as JSON text.
    pub fn settings_schema(&self) -> String {
        Settings::schema().to_string()
    }
}

// @todo: remove `not_yet` once the core reads, watches and saves the settings files.
fn not_yet<T>() -> Result<T, IpcError> {
    Err(IpcError::new(
        ErrorCode::InternalRequest,
        "Twigo cannot read its settings files yet",
    ))
}
