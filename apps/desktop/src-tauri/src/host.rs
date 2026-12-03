//! What the command table asks of the app natively: a save dialog on the
//! caller's window, and the opener for links and the file manager.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use twigo_commands::{Filter, Host, Later};
use twigo_ipc::{ErrorCode, IpcError};

/// The plugins' own commands stay out of the webview's reach, since no
/// capability grants them: a link opens and a file shows only through the
/// table's handlers, which check what they are given.
pub struct Native<R: Runtime>(pub AppHandle<R>);

impl<R: Runtime> Host for Native<R> {
    fn save_path(&self, label: &str, name: String, filter: Filter) -> Later<Option<PathBuf>> {
        let Some(webview) = self.0.get_webview_window(label) else {
            let error = IpcError::new(
                ErrorCode::WindowGone,
                format!("the window {label} has gone"),
            );
            return Box::pin(async { Err(error) });
        };
        let (answer, picked) = tokio::sync::oneshot::channel();
        webview
            .dialog()
            .file()
            .set_parent(&webview)
            .set_file_name(name)
            .add_filter(filter.name, filter.extensions)
            .save_file(move |picked| {
                // Once the command is dropped, nothing waits for the answer.
                let _ = answer.send(picked);
            });
        Box::pin(async move {
            let picked = picked.await.map_err(|error| {
                IpcError::new(
                    ErrorCode::FileDialogFailed,
                    format!("the save dialog failed: {error}"),
                )
            })?;
            picked
                .map(|picked| {
                    picked.into_path().map_err(|error| {
                        IpcError::new(
                            ErrorCode::FileNotLocal,
                            format!("Twigo saves only to a file on this computer: {error}"),
                        )
                    })
                })
                .transpose()
        })
    }

    fn open_url(&self, url: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(self.0.opener().open_url(url, None::<&str>)?)
    }

    fn reveal(&self, path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(self.0.opener().reveal_item_in_dir(path)?)
    }
}
