//! What the command table asks of the host natively, with no window to ask
//! in: a save goes to the run's downloads folder, and a link or a file goes
//! to the OS.

use std::error::Error;
use std::path::{Path, PathBuf};

use twigo_commands::{Filter, Host, Later};

/// Saves into `dir`, and opens through the OS's own opener.
pub struct Downloads {
    dir: PathBuf,
}

impl Downloads {
    /// Makes `dir`, where every save goes.
    pub fn new(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }
}

impl Host for Downloads {
    /// No dialog: the file keeps the name the core gave it.
    fn save_path(&self, _label: &str, name: String, _filter: Filter) -> Later<Option<PathBuf>> {
        let path = self.dir.join(name);
        Box::pin(async move { Ok(Some(path)) })
    }

    fn open_url(&self, url: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(open::that_detached(url)?)
    }

    /// Opens the folder that holds `path`.
    fn reveal(&self, path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(open::that_detached(path.parent().unwrap_or(path))?)
    }
}
