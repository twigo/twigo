#![allow(clippy::disallowed_methods)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

mod agent;
mod credentials;
mod drafts;
mod panics;
mod proxy;
mod rollback;
mod totals;
mod trouble;
mod version;

/// A credential plugin that notes its runs, for [`twigo_core::testing::kubeconfig`].
struct Plugin(tempfile::TempDir);

impl Plugin {
    /// One whose credential has `status`, the `ExecCredential`'s, in JSON.
    fn new(status: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().display();
        let script = format!(
            r#"#!/bin/sh
echo run >> '{at}/runs'
while test -e '{at}/holds'; do /bin/sleep 0.02; done
test ! -e '{at}/fails' || exit 1
printf '%s' '{{"apiVersion":"client.authentication.k8s.io/v1","kind":"ExecCredential","status":{status}}}'
"#
        );
        let plugin = Self(dir);
        std::fs::write(plugin.path(), script).unwrap();
        std::fs::set_permissions(plugin.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        plugin
    }

    fn path(&self) -> PathBuf {
        self.0.path().join("plugin")
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.0.path().join("runs"))
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    }

    /// Has each run fail from now on, or none.
    fn fail(&self, fails: bool) {
        self.mark("fails", fails);
    }

    /// Has each run wait from now on, or go on.
    fn hold(&self, holds: bool) {
        self.mark("holds", holds);
    }

    fn mark(&self, name: &str, stands: bool) {
        let file = self.0.path().join(name);
        if stands {
            std::fs::write(file, "").unwrap();
        } else {
            std::fs::remove_file(file).unwrap();
        }
    }
}
