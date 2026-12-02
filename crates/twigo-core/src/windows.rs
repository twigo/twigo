//! The pages of Twigo's webview windows (ARCHITECTURE 2.1, "Multiple
//! windows"). A [`Window`] is one page of one: a reload ends it and the next
//! page is a new one, as closing the window ends it. It owns what the page
//! asked for, its items and its plans, so a page reaches only its own, and its
//! end ends all of it. What outlives a call names its page by its
//! [`WindowId`], which no other page has.
//! Only the shell opens and ends pages, through the [`Windows`] that
//! [`Core::new`] hands it.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use twigo_cache::batcher::Batcher;
use twigo_cache::view::Shape;
use twigo_ipc::{
    Ack, DownloadLogs, ErrorCode, GetValues, IpcError, OpenShell, SetLogSource, SetLogView,
    SetLogWindow, SetParts, SetReleaseView, SetView, SetWindow, ShellAck, ShellInput, ShellResize,
    SubscriptionId,
};
use twigo_sessions::logs::Session;

use crate::bus::Plans;
use crate::objects::Opened;
use crate::terminal::Shell;
use crate::{Core, ShellFrame, helm, report};

/// What opens, finds and ends the pages of the core it came with.
pub struct Windows {
    core: Arc<Core>,
}

/// The core's pages, by the label of their webview window.
#[derive(Default)]
pub(crate) struct Pages {
    labels: Mutex<HashMap<String, Arc<Window>>>,
    /// Numbers every item of every page, so that no id names two.
    items: Arc<AtomicU32>,
    numbers: AtomicU64,
}

/// One page of a webview window, which owns the items it opened.
pub struct Window {
    id: WindowId,
    this: Weak<Window>,
    items: Arc<AtomicU32>,
    page: Mutex<Page>,
}

/// A page as what outlives a call names it, without holding it: by a number
/// no other page has, and whether it has ended.
#[derive(Clone)]
pub(crate) struct WindowId {
    number: u64,
    /// Set at its end, under its page's lock.
    ended: Arc<AtomicBool>,
}

#[derive(Default)]
pub(crate) struct Page {
    items: HashMap<SubscriptionId, Item>,
    pub(crate) plans: Plans,
}

/// A kind of item a page holds, as the errors name it.
pub(crate) trait Kind: Sized {
    const WHAT: &'static str;
    fn item(held: Arc<Self>) -> Item;
    fn of(item: &Item) -> Option<&Arc<Self>>;
}

macro_rules! items {
    ($($variant:ident($kind:ty) = $what:literal,)*) => {
        /// What a page holds, by `Arc`, so that no call runs under the
        /// page's lock: each ends when the last of them drops.
        pub(crate) enum Item {
            $($variant(Arc<$kind>),)*
        }

        $(impl Kind for $kind {
            const WHAT: &'static str = $what;

            fn item(held: Arc<Self>) -> Item {
                Item::$variant(held)
            }

            fn of(item: &Item) -> Option<&Arc<Self>> {
                match item {
                    Item::$variant(held) => Some(held),
                    _ => None,
                }
            }
        })*
    };
}

items! {
    List(Batcher) = "list",
    Object(Opened) = "object",
    Release(helm::Opened) = "release",
    Logs(Session) = "logs",
    Shell(Shell) = "shell",
}

impl Windows {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self { core }
    }

    /// Opens a page of the window `label`, as a page starts to load, and
    /// ends the page it replaces.
    pub fn open(&self, label: &str) -> Arc<Window> {
        let pages = &self.core.pages;
        let window = pages.page();
        let replaced = pages.labels().insert(label.to_owned(), Arc::clone(&window));
        if let Some(replaced) = replaced {
            self.end_page(&replaced);
        }
        window
    }

    /// Ends the page of the window `label`, which closed.
    pub fn end(&self, label: &str) {
        let ended = self.core.pages.labels().remove(label);
        if let Some(ended) = ended {
            self.end_page(&ended);
        }
    }

    /// The page the window `label` shows now.
    pub fn current(&self, label: &str) -> Result<Arc<Window>, IpcError> {
        self.core.pages.labels().get(label).cloned().ok_or_else(|| {
            IpcError::new(
                ErrorCode::WindowGone,
                format!("the window {label} shows no page"),
            )
        })
    }

    /// Ends what `window` opened and planned, and the asks, offers and
    /// followers the core keeps for its window. The forwards stay.
    fn end_page(&self, window: &Window) {
        window.end();
        let core = &self.core;
        core.approvals.drop_window(&window.id);
        core.terminals.drop_window(&window.id);
        core.forwards.unfollow(&window.id);
    }
}

impl Pages {
    /// A new page, which no other page shares an item id with.
    pub(crate) fn page(&self) -> Arc<Window> {
        let id = WindowId {
            number: self.numbers.fetch_add(1, Ordering::Relaxed),
            ended: Arc::default(),
        };
        Arc::new_cyclic(|this| Window {
            id,
            this: this.clone(),
            items: Arc::clone(&self.items),
            page: Mutex::default(),
        })
    }

    fn labels(&self) -> MutexGuard<'_, HashMap<String, Arc<Window>>> {
        self.labels.lock().expect("pages lock")
    }

    /// The shells and terminals of every page.
    pub(crate) fn shells(&self) -> Vec<Arc<Shell>> {
        let windows: Vec<Arc<Window>> = self.labels().values().cloned().collect();
        windows.iter().flat_map(|window| window.all()).collect()
    }
}

impl Window {
    pub(crate) fn id(&self) -> &WindowId {
        &self.id
    }

    /// Whether the page has ended; under its lock, final.
    pub(crate) fn ended(&self) -> bool {
        self.id.ended()
    }

    /// Itself, for what outlives a call.
    pub(crate) fn weak(&self) -> Weak<Window> {
        self.this.clone()
    }

    pub(crate) fn page(&self) -> MutexGuard<'_, Page> {
        self.page.lock().expect("page lock")
    }

    /// Keeps `held`, refused once the page has ended.
    pub(crate) fn keep<T: Kind>(&self, held: T) -> Result<SubscriptionId, IpcError> {
        let item = T::item(Arc::new(held));
        let mut page = self.page();
        if self.ended() {
            return Err(gone(T::WHAT));
        }
        let id = SubscriptionId(self.items.fetch_add(1, Ordering::Relaxed) + 1);
        page.items.insert(id, item);
        Ok(id)
    }

    /// The item `id`, unless it is of another kind.
    pub(crate) fn held<T: Kind>(&self, id: SubscriptionId) -> Result<Arc<T>, IpcError> {
        self.page()
            .items
            .get(&id)
            .and_then(T::of)
            .cloned()
            .ok_or_else(|| missing::<T>(id))
    }

    fn all<T: Kind>(&self) -> Vec<Arc<T>> {
        self.page()
            .items
            .values()
            .filter_map(T::of)
            .cloned()
            .collect()
    }

    fn remove<T: Kind>(&self, id: SubscriptionId) -> Result<(), IpcError> {
        let removed = {
            let mut page = self.page();
            match page.items.get(&id).and_then(T::of) {
                Some(_) => page.items.remove(&id),
                None => None,
            }
        };
        removed.map(drop).ok_or_else(|| missing::<T>(id))
    }

    /// Ends the page's items and plans, outside its lock: its items end, its
    /// runs stop, and what it is asked to keep from now on is refused.
    pub(crate) fn end(&self) {
        let (items, plans) = {
            let mut page = self.page();
            self.id.ended.store(true, Ordering::Release);
            (
                std::mem::take(&mut page.items),
                std::mem::take(&mut page.plans),
            )
        };
        drop(items);
        plans.stop();
    }

    pub fn list_set_window(&self, request: SetWindow) -> Result<(), IpcError> {
        self.held::<Batcher>(request.id)?
            .set_window(request.start, request.end, request.metrics);
        Ok(())
    }

    /// Serves a list of Helm releases as well (ARCHITECTURE 3.4).
    pub fn list_set_view(&self, request: SetView) -> Result<(), IpcError> {
        let shape = Shape::new(&request)?;
        self.held::<Batcher>(request.id)?
            .set_view(request.view, shape);
        Ok(())
    }

    pub fn list_ack(&self, request: Ack) -> Result<(), IpcError> {
        self.held::<Batcher>(request.id)?.ack(request.seq);
        Ok(())
    }

    pub fn list_unsubscribe(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<Batcher>(id)
    }

    pub fn helm_release_set_view(&self, request: SetReleaseView) -> Result<(), IpcError> {
        self.held::<helm::Opened>(request.id)?
            .set_view(request.revision, request.parts);
        Ok(())
    }

    pub fn helm_release_ack(&self, request: Ack) -> Result<(), IpcError> {
        self.held::<helm::Opened>(request.id)?.ack(request.seq);
        Ok(())
    }

    pub fn helm_release_close(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<helm::Opened>(id)
    }

    pub fn object_set_parts(&self, request: SetParts) -> Result<(), IpcError> {
        self.held::<Opened>(request.id)?.set_parts(request.parts);
        Ok(())
    }

    pub fn object_ack(&self, request: Ack) -> Result<(), IpcError> {
        self.held::<Opened>(request.id)?.ack(request.seq);
        Ok(())
    }

    pub fn object_values(&self, request: GetValues) -> Result<Vec<Option<String>>, IpcError> {
        self.held::<Opened>(request.id)?.values(&request.keys)
    }

    pub fn object_close(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<Opened>(id)
    }

    pub fn logs_set_source(&self, request: SetLogSource) -> Result<(), IpcError> {
        self.held::<Session>(request.id)?.set_source(request.source);
        Ok(())
    }

    /// Refuses a view whose filter, search or range does not parse.
    pub fn logs_set_view(&self, request: SetLogView) -> Result<(), IpcError> {
        self.held::<Session>(request.id)?.set_view(&request.view)
    }

    pub fn logs_set_window(&self, request: SetLogWindow) -> Result<(), IpcError> {
        self.held::<Session>(request.id)?.set_window(request.window);
        Ok(())
    }

    pub fn logs_ack(&self, request: Ack) -> Result<(), IpcError> {
        self.held::<Session>(request.id)?.ack(request.seq);
        Ok(())
    }

    pub fn logs_close(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<Session>(id)
    }

    /// The file name a session's lines are offered under: its target's.
    pub fn logs_file_name(&self, id: SubscriptionId) -> Result<String, IpcError> {
        Ok(format!("{}.log", self.held::<Session>(id)?.name()))
    }

    /// Writes a session's lines to `path`, as `<pod> <container> <time>
    /// <text>` each: those its view keeps, or every one it holds.
    pub async fn logs_write(&self, request: DownloadLogs, path: &Path) -> Result<(), IpcError> {
        let lines = self.held::<Session>(request.id)?.lines(request.filtered);
        let lines = lines
            .await
            .map_err(|_| IpcError::new(ErrorCode::SubscriptionNotFound, "the logs tab closed"))??;
        report::write(&lines, path).await
    }

    /// Starts a session a plan's run answered with, whose output and events
    /// go through `send` until it ends. Async, as it spawns: Tauri runs a
    /// plain command on the main thread, outside the runtime.
    pub async fn shell_open(
        &self,
        request: OpenShell,
        send: impl FnMut(ShellFrame) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        self.held::<Shell>(request.id)?
            .open(request.cols, request.rows, send)
    }

    /// Queues what the person typed, waiting while the session's queue is
    /// full.
    pub async fn shell_input(&self, request: ShellInput) -> Result<(), IpcError> {
        let queued = self.held::<Shell>(request.id)?.input(request.data);
        queued.await;
        Ok(())
    }

    pub fn shell_resize(&self, request: ShellResize) -> Result<(), IpcError> {
        self.held::<Shell>(request.id)?
            .resize(request.cols, request.rows);
        Ok(())
    }

    pub fn shell_ack(&self, request: ShellAck) -> Result<(), IpcError> {
        self.held::<Shell>(request.id)?.ack(request.bytes);
        Ok(())
    }

    pub fn shell_close(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<Shell>(id)
    }
}

impl WindowId {
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

impl PartialEq for WindowId {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

impl Eq for WindowId {}

impl Hash for WindowId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.number.hash(state);
    }
}

/// The answer to a page that asked for an item of the kind `what` and
/// ended before it was kept.
pub(crate) fn gone(what: &str) -> IpcError {
    IpcError::new(
        ErrorCode::WindowGone,
        format!("the page that asked for the {what} is gone"),
    )
}

/// The item `id` of the page `window`, while the page lives.
pub(crate) fn held<T: Kind>(window: &Weak<Window>, id: SubscriptionId) -> Result<Arc<T>, IpcError> {
    window.upgrade().ok_or_else(|| missing::<T>(id))?.held(id)
}

fn missing<T: Kind>(id: SubscriptionId) -> IpcError {
    IpcError::new(
        ErrorCode::SubscriptionNotFound,
        format!("no {} subscription {}", T::WHAT, id.0),
    )
}
