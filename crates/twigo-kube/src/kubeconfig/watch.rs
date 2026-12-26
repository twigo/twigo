use super::{Catalog, Sources};
use crate::files::{self, Error, Read, Reading, Watch};

/// Follows the source files: calls `on_change` with the catalog before it
/// returns, then on the watch's thread with every catalog that differs from
/// the last, and `on_write` after every change to the files, whether or not
/// it changed the catalog, until the watch is dropped. A panic on that
/// thread ends it, and `on_panic` is called from it: the caller starts the
/// watch again.
pub fn watch(
    sources: Sources,
    mut on_change: impl FnMut(Catalog) + Send + 'static,
    mut on_write: impl FnMut() + Send + 'static,
    on_panic: impl FnOnce() + Send + 'static,
) -> Result<Watch, Error> {
    let mut last = None;
    let files = sources.files().to_vec();
    Watch::start(
        "kubeconfig watch",
        files::fixed(files),
        move |Reading { first, unseen }| {
            let next = sources.load().unwatched(&sources, unseen);
            if last.as_ref() != Some(&next) {
                last = Some(next.clone());
                on_change(next);
            }
            if !first {
                on_write();
            }
            Read::Taken
        },
        on_panic,
    )
    .map(|(watch, _)| watch)
}
