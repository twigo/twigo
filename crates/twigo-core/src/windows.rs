//! The pages of Twigo's webview windows (ARCHITECTURE 2.1, "Multiple
//! windows"). A [`Window`] is one page of one: a reload ends it and the next
//! page is a new one, as closing the window ends it. It owns what the page
//! asked for, its items, its plans and its followers, so a page reaches only
//! its own, and its end ends all of it. What outlives a call names its page by
//! its [`WindowId`], which no other page has.
//! Only the shell opens and ends pages, through the [`Windows`] that
//! [`Core::new`] hands it, which also tells it whether a page sent a command
//! before.

mod sent;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use twigo_cache::batcher::Batcher;
use twigo_cache::view::Shape;
use twigo_ipc::{
    Ack, DownloadLogs, ErrorCode, GetValues, IpcError, OpenShell, PageId, SetLogSource, SetLogView,
    SetLogWindow, SetParts, SetReleaseView, SetView, SetWindow, ShellAck, ShellInput, ShellMessage,
    ShellResize, SubscriptionId, UserFile,
};
use twigo_sessions::logs::Session;

use crate::bus::Plans;
use crate::objects::Opened;
use crate::terminal::Shell;
use crate::{Core, attention, helm, report};
use sent::Sent;

/// What opens, finds and ends the pages of the core it came with, and
/// tells it whether any of its windows has the focus.
pub struct Windows {
    core: Arc<Core>,
    /// The labels of the windows that have the focus, which moves from one
    /// to the next in either order of their events.
    focused: Mutex<HashSet<String>>,
    /// The numbers of the commands each page sent, which outlive the page,
    /// since its document may send one again after the next page started.
    sent: Mutex<Sent>,
}

/// The core's pages, by the label of their webview window.
#[derive(Default)]
pub(crate) struct Pages {
    labels: Mutex<HashMap<String, Arc<Window>>>,
    /// The label of the window that gained the focus last, whose page an
    /// agent opens what it read in.
    focused: Mutex<Option<String>>,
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
    number: PageId,
    /// Set at its end, under its page's lock.
    ended: Arc<AtomicBool>,
    /// Numbers the follows of the page.
    turns: Arc<AtomicU64>,
}

/// The place of a follow among those of its page, taken before the follow
/// awaits or, for a registry's follower, as the registry keeps it: the page
/// keeps the follower of the later turn of a kind, whatever order the steps
/// of two follows come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Turn(u64);

#[derive(Default)]
pub(crate) struct Page {
    items: HashMap<SubscriptionId, Item>,
    pub(crate) plans: Plans,
    followers: HashMap<Follows, Unfollow>,
}

/// The kinds of followers a page has, one of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Follows {
    Approvals,
    Offers,
    Forwards,
    Contexts,
    Problems,
    Auth,
    Resources,
    Trouble,
    Environment,
    Keyboard,
    Agents,
    UserFile(UserFile),
    Settings,
    Keybindings,
    Extensions,
}

/// Ends a follower as it drops: what a page holds of each, of the turn of
/// the follow that made it.
pub(crate) struct Unfollow {
    turn: Turn,
    unfollow: Option<Box<dyn FnOnce() + Send>>,
}

/// The followers of one kind, one per page, a new one in place of the one
/// before, each until its page drops its [`Unfollow`]; nothing is told to a
/// page that ended.
pub(crate) struct Followers<E> {
    by_page: HashMap<WindowId, (Turn, Follower<E>)>,
}

/// A follower, which says whether its page is still there.
type Follower<E> = Box<dyn FnMut(E) -> bool + Send>;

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
    Attention(attention::Opened) = "attention",
    Release(helm::Opened) = "release",
    Logs(Session) = "logs",
    Shell(Shell) = "shell",
}

impl Windows {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            focused: Mutex::default(),
            sent: Mutex::default(),
        }
    }

    /// Opens a page of the window `label`, as a page starts to load, and
    /// ends the page it replaces.
    pub fn open(&self, label: &str) -> Arc<Window> {
        let pages = &self.core.pages;
        let window = pages.page();
        // Before `page_id` can name it.
        self.sent().open(window.id.number);
        let replaced = pages.labels().insert(label.to_owned(), Arc::clone(&window));
        if let Some(replaced) = replaced {
            self.end_page(&replaced);
        }
        window
    }

    /// Ends the page of the window `label`, which closed, and its focus.
    pub fn end(&self, label: &str) {
        let ended = self.core.pages.labels().remove(label);
        if let Some(ended) = ended {
            self.end_page(&ended);
        }
        self.focus(label, false);
    }

    /// The window `label` gained or lost the focus, which a reload of its
    /// page keeps.
    pub fn focus(&self, label: &str, focused: bool) {
        let mut labels = self.focused.lock().expect("focus lock");
        if focused {
            *self.core.pages.focused.lock().expect("pages lock") = Some(label.to_owned());
            labels.insert(label.to_owned());
        } else {
            labels.remove(label);
        }
        self.core.set_focused(!labels.is_empty());
    }

    /// The id of the page the window `label` shows now, which the page names
    /// in every command it sends.
    pub fn page_id(&self, label: &str) -> Result<PageId, IpcError> {
        let pages = self.core.pages.labels();
        let page = pages.get(label).ok_or_else(|| {
            IpcError::new(
                ErrorCode::WindowGone,
                format!("the window {label} shows no page"),
            )
        })?;
        Ok(page.id.number)
    }

    /// The page the window `label` shows now, where a command lands only if
    /// it names that page: one sent before a reload or as the window closed
    /// finds it gone.
    pub fn page(&self, label: &str, id: PageId) -> Result<Arc<Window>, IpcError> {
        let pages = self.core.pages.labels();
        let page = pages.get(label).filter(|page| page.id.number == id);
        page.cloned().ok_or_else(|| {
            IpcError::new(
                ErrorCode::WindowGone,
                format!("the window {label} no longer shows the page {}", id.0),
            )
        })
    }

    /// Receives the command `number` of the page `page` before its handler
    /// runs, once: a transport may send a command again, as Tauri does when
    /// a reload fails its `fetch` (ARCHITECTURE 2.1). `command.repeated` for
    /// a number the page sent before, `window.gone` for a page with no
    /// record, one that never was or ended long ago.
    pub fn receive(&self, page: PageId, number: u64) -> Result<(), IpcError> {
        match self.sent().take(page, number) {
            Some(true) => Ok(()),
            Some(false) => Err(IpcError::new(
                ErrorCode::CommandRepeated,
                format!(
                    "Twigo already received the command {number} of the page {}",
                    page.0
                ),
            )),
            None => Err(IpcError::new(
                ErrorCode::WindowGone,
                format!("no window shows the page {} or did lately", page.0),
            )),
        }
    }

    fn sent(&self) -> MutexGuard<'_, Sent> {
        self.sent.lock().expect("sent lock")
    }

    /// Ends `window`: its items end, its runs stop and its followers go,
    /// and then its asks are denied and its offers withdrawn, with nothing
    /// sent to it. The forwards stay, and so does its record of what it
    /// sent, until later pages have ended.
    fn end_page(&self, window: &Window) {
        window.end();
        self.sent().end(window.id.number);
        self.core.approvals.end(&window.id);
        self.core.terminals.offers.end(&window.id);
    }
}

impl Pages {
    /// A new page, which no other page shares an item id with.
    pub(crate) fn page(&self) -> Arc<Window> {
        let id = WindowId {
            number: PageId(self.numbers.fetch_add(1, Ordering::Relaxed)),
            ended: Arc::default(),
            turns: Arc::default(),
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

    /// The page of the window that gained the focus last, while it shows one.
    pub(crate) fn focused(&self) -> Option<WindowId> {
        let label = self.focused.lock().expect("pages lock").clone()?;
        Some(self.labels().get(&label)?.id.clone())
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

    /// Holds `unfollow` for the page's follower of `kind`, in place of the
    /// one before, which goes; at once where the page has ended or holds the
    /// follower of a later turn.
    pub(crate) fn follow(&self, kind: Follows, unfollow: Unfollow) {
        let gone = {
            let mut page = self.page();
            let later = page
                .followers
                .get(&kind)
                .is_some_and(|held| held.turn > unfollow.turn);
            if self.ended() || later {
                Some(unfollow)
            } else {
                page.followers.insert(kind, unfollow)
            }
        };
        drop(gone);
    }

    /// Ends what the page holds, outside its lock: its items end, its runs
    /// stop and its followers go, and what it is asked to keep or follow from
    /// now on is refused. The core's end of a page ([`Windows`]) ends its
    /// asks and offers after it.
    pub(crate) fn end(&self) {
        let (items, plans, followers) = {
            let mut page = self.page();
            self.id.ended.store(true, Ordering::Release);
            (
                std::mem::take(&mut page.items),
                std::mem::take(&mut page.plans),
                std::mem::take(&mut page.followers),
            )
        };
        drop(items);
        plans.stop();
        drop(followers);
    }

    pub fn list_set_window(&self, request: SetWindow) -> Result<(), IpcError> {
        let list = self.held::<Batcher>(request.id)?;
        list.set_seen(request.seen);
        list.set_window(request.start, request.end, request.metrics);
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

    pub fn attention_ack(&self, request: Ack) -> Result<(), IpcError> {
        self.held::<attention::Opened>(request.id)?.ack(request.seq);
        Ok(())
    }

    pub fn attention_close(&self, id: SubscriptionId) -> Result<(), IpcError> {
        self.remove::<attention::Opened>(id)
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
        send: impl FnMut(ShellMessage) -> bool + Send + 'static,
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

    pub(crate) fn turn(&self) -> Turn {
        Turn(self.turns.fetch_add(1, Ordering::Relaxed))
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

impl Unfollow {
    pub(crate) fn new(turn: Turn, unfollow: impl FnOnce() + Send + 'static) -> Self {
        Self {
            turn,
            unfollow: Some(Box::new(unfollow)),
        }
    }

    /// Spawns `follower` and aborts it as this drops.
    pub(crate) fn spawn(turn: Turn, follower: impl Future<Output = ()> + Send + 'static) -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "left to tokio (ARCHITECTURE 2.1): a panic ends this follower, and its page keeps the last value it was sent; only the log shows it"
        )]
        let task = tokio::spawn(follower);
        Self::new(turn, move || task.abort())
    }
}

impl Drop for Unfollow {
    fn drop(&mut self) {
        if let Some(unfollow) = self.unfollow.take() {
            unfollow();
        }
    }
}

impl<E> Default for Followers<E> {
    fn default() -> Self {
        Self {
            by_page: HashMap::new(),
        }
    }
}

impl<E> Followers<E> {
    /// Keeps `send` as `window`'s follower, in place of the one before;
    /// returns its turn, which [`Followers::remove`] takes. The caller holds
    /// the registry's lock, so the follower kept is the one of the latest
    /// turn.
    pub(crate) fn insert(&mut self, window: &WindowId, send: Follower<E>) -> Turn {
        let turn = window.turn();
        self.by_page.insert(window.clone(), (turn, send));
        turn
    }

    /// Removes `window`'s follower of `turn`, unless a later one replaced it.
    pub(crate) fn remove(&mut self, window: &WindowId, turn: Turn) {
        if self
            .by_page
            .get(window)
            .is_some_and(|(kept, _)| *kept == turn)
        {
            self.by_page.remove(window);
        }
    }

    /// Whether `window` has a follower and lasts.
    pub(crate) fn has(&self, window: &WindowId) -> bool {
        !window.ended() && self.by_page.contains_key(window)
    }

    /// Tells `window`'s follower `event` while the page lasts, and drops a
    /// follower that says its page is gone; whether it was told.
    pub(crate) fn tell(&mut self, window: &WindowId, event: E) -> bool {
        let told = self.has(window)
            && self
                .by_page
                .get_mut(window)
                .is_some_and(|(_, send)| send(event));
        if !told {
            self.by_page.remove(window);
        }
        told
    }

    /// The pages that last and have a follower.
    pub(crate) fn pages(&self) -> Vec<WindowId> {
        self.by_page
            .keys()
            .filter(|window| !window.ended())
            .cloned()
            .collect()
    }

    /// Tells the follower of every page that lasts.
    pub(crate) fn tell_all(&mut self, event: &E)
    where
        E: Clone,
    {
        self.by_page
            .retain(|window, (_, send)| !window.ended() && send(event.clone()));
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
