//! The flush kernel (ARCHITECTURE 3.5): the one loop that sends the batches of an item a person
//! opens, a list, a logs tab, an open object or release, with flow control.
//!
//! One task per item flushes on a 50 ms interval that each batch restarts, or sooner when the item
//! says it moved, and keeps at most one batch unacknowledged: while one waits no timer runs, so
//! a hidden window, which acknowledges nothing, wakes nothing; an ack that comes after
//! the tick flushes at once, and what the owner asked meanwhile goes out with it, but for an item
//! that [drains](Batches::DRAINS), whose late ack waits for the next tick. The batches are
//! numbered from 1, each one more than the last, the one that ends an item that panicked included.
//!
//! What an item owns is a [`Batches`]: how it takes what its owner asks, what it does on a tick,
//! the batch it builds for a number, its own events, and the batch that ends it. The owner keeps
//! the item's [`Running`] handle, which asks and acknowledges, and whose drop ends the task.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};
use tokio_util::task::AbortOnDropHandle;
use twigo_panic::contain;

pub const FLUSH: Duration = Duration::from_millis(50);

pub trait Batches: Send + 'static {
    type Asked: Default + Send + 'static;

    type Batch: Send + 'static;

    /// The item drains something that is bounded: the task goes on ticking while a batch waits,
    /// and a batch does not restart the interval, so [`Batches::tick`] runs every [`FLUSH`]
    /// however often the item moves.
    const DRAINS: bool = false;

    /// Applies what was asked since the last look; whether the item moved, so that a batch goes
    /// out at once, or with the ack of the one in flight, and not on the next tick.
    fn take(&mut self, asked: Self::Asked) -> bool;

    /// Whether a batch may go yet; the item holds its first until the owner has said what it
    /// shows, since a batch over what was listed meanwhile would show a list with none of it.
    fn ready(&self) -> bool {
        true
    }

    /// What the item does on a tick: only while no batch waits, unless it [`DRAINS`](Self::DRAINS).
    fn tick(&mut self) {}

    fn acked(&mut self) {}

    /// Completes once an event of the item's own has happened and been applied to it, which
    /// waits for the next tick as a change does; dropped half way, it applies nothing.
    fn wake(&mut self) -> impl Future<Output = ()> + Send {
        std::future::pending()
    }

    /// The batch numbered `seq` for what changed since the last, None when nothing did or when it
    /// holds one back.
    fn batch(&mut self, seq: u32) -> impl Future<Output = Option<Self::Batch>> + Send;

    /// The last batch of an item that panicked, numbered `seq`: it changes nothing but the state,
    /// which says why. `asked` is what the owner asked and the task did not take, which stays
    /// there for the owner's later asks to see how the item ended.
    fn ended(&mut self, seq: u32, asked: &mut Self::Asked) -> Self::Batch;
}

/// A running item: dropping it ends its task.
pub struct Running<A> {
    asks: Arc<Asks<A>>,
    _task: AbortOnDropHandle<()>,
}

impl<A: Default + Send + 'static> Running<A> {
    /// Sends each batch of `item` through `send` until it says its owner is gone. `name` names
    /// the item for a panic's end and for `TWIGO_PANIC`.
    pub fn spawn<B: Batches<Asked = A>>(
        name: &'static str,
        item: B,
        send: impl FnMut(B::Batch) -> bool + Send + 'static,
    ) -> Self {
        let asks = Arc::new(Asks::default());
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: `serve` runs under contain and sends the panic's last batch; dropping `Running` aborts the task"
        )]
        let task = AbortOnDropHandle::new(tokio::spawn(serve(name, item, Arc::clone(&asks), send)));
        Self { asks, _task: task }
    }
}

impl<A> Running<A> {
    pub fn ask(&self, ask: impl FnOnce(&mut A)) {
        self.asks.ask(ask);
    }

    pub fn ack(&self, seq: u32) {
        self.asks.ack(seq);
    }
}

struct Asks<A> {
    state: Mutex<State<A>>,
    wake: Notify,
}

struct State<A> {
    asked: A,
    acked: Option<u32>,
}

impl<A: Default> Default for Asks<A> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                asked: A::default(),
                acked: None,
            }),
            wake: Notify::new(),
        }
    }
}

impl<A> Asks<A> {
    fn ask(&self, ask: impl FnOnce(&mut A)) {
        ask(&mut self.state.lock().expect("flush lock").asked);
        self.wake.notify_one();
    }

    fn ack(&self, seq: u32) {
        self.state.lock().expect("flush lock").acked = Some(seq);
        self.wake.notify_one();
    }
}

impl<A: Default> Asks<A> {
    fn take(&self) -> (A, Option<u32>) {
        let mut state = self.state.lock().expect("flush lock");
        (std::mem::take(&mut state.asked), state.acked.take())
    }
}

/// Runs the item; if it panics, its last batch follows those it sent, and nothing starts it
/// again.
async fn serve<B: Batches>(
    name: &'static str,
    mut item: B,
    asks: Arc<Asks<B::Asked>>,
    mut send: impl FnMut(B::Batch) -> bool,
) {
    let mut seq = 0;
    if contain(name, run(&mut item, &asks, &mut seq, &mut send))
        .await
        .is_ok()
    {
        return;
    }
    let mut state = asks.state.lock().expect("flush lock");
    let last = item.ended(seq + 1, &mut state.asked);
    drop(state);
    send(last);
}

async fn run<B: Batches>(
    item: &mut B,
    asks: &Asks<B::Asked>,
    seq: &mut u32,
    send: &mut impl FnMut(B::Batch) -> bool,
) {
    let mut due = Instant::now();
    let mut unacked = None;
    let mut moved = false;
    loop {
        let ticked = tokio::select! {
            () = sleep_until(due), if unacked.is_none() || B::DRAINS => true,
            () = asks.wake.notified() => false,
            () = item.wake() => false,
        };
        let (asked, acked) = asks.take();
        moved |= item.take(asked);
        if acked.is_some() && acked == unacked {
            unacked = None;
            item.acked();
        }
        if ticked {
            due = Instant::now() + FLUSH;
            item.tick();
        }
        if !item.ready() || unacked.is_some() || !(ticked || moved) {
            continue;
        }
        moved = false;
        let Some(batch) = item.batch(*seq + 1).await else {
            continue;
        };
        *seq += 1;
        unacked = Some(*seq);
        if !send(batch) {
            return;
        }
        if !B::DRAINS {
            due = Instant::now() + FLUSH;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::mpsc;
    use tokio::time::sleep;

    use super::*;

    #[derive(Default)]
    struct Asked {
        open: bool,
        moved: bool,
        changes: u32,
        panic: bool,
        ended: bool,
    }

    #[derive(Default)]
    struct Seen {
        ticks: AtomicUsize,
        acks: AtomicUsize,
        sent: AtomicUsize,
    }

    struct Scripted<const DRAINS: bool> {
        seen: Arc<Seen>,
        events: Arc<Notify>,
        _alive: Arc<()>,
        open: bool,
        changes: u32,
    }

    impl<const DRAINS: bool> Batches for Scripted<DRAINS> {
        type Asked = Asked;
        type Batch = u32;
        const DRAINS: bool = DRAINS;

        fn take(&mut self, asked: Asked) -> bool {
            assert!(!asked.panic, "a bug of the item");
            self.open |= asked.open;
            self.changes += asked.changes;
            asked.moved
        }

        fn ready(&self) -> bool {
            self.open
        }

        fn tick(&mut self) {
            self.seen.ticks.fetch_add(1, Ordering::Relaxed);
        }

        fn acked(&mut self) {
            self.seen.acks.fetch_add(1, Ordering::Relaxed);
        }

        async fn wake(&mut self) {
            self.events.notified().await;
            self.changes += 1;
        }

        async fn batch(&mut self, seq: u32) -> Option<u32> {
            (std::mem::take(&mut self.changes) > 0).then_some(seq)
        }

        fn ended(&mut self, seq: u32, asked: &mut Asked) -> u32 {
            asked.ended = true;
            seq
        }
    }

    struct Rig<const DRAINS: bool> {
        running: Running<Asked>,
        seen: Arc<Seen>,
        events: Arc<Notify>,
        alive: Arc<()>,
        batches: mpsc::UnboundedReceiver<(Instant, u32)>,
    }

    fn item<const DRAINS: bool>(open: bool) -> (Scripted<DRAINS>, Arc<Seen>, Arc<Notify>, Arc<()>) {
        let (seen, events, alive) = (Arc::default(), Arc::default(), Arc::new(()));
        let item = Scripted {
            seen: Arc::clone(&seen),
            events: Arc::clone(&events),
            _alive: Arc::clone(&alive),
            open,
            changes: 0,
        };
        (item, seen, events, alive)
    }

    fn rig<const DRAINS: bool>(open: bool) -> Rig<DRAINS> {
        let (item, seen, events, alive) = item::<DRAINS>(open);
        let (sender, batches) = mpsc::unbounded_channel();
        let running = Running::spawn("scripted", item, move |batch| {
            sender.send((Instant::now(), batch)).is_ok()
        });
        Rig {
            running,
            seen,
            events,
            alive,
            batches,
        }
    }

    impl<const DRAINS: bool> Rig<DRAINS> {
        fn change(&self) {
            self.running.ask(|asked| asked.changes += 1);
        }

        fn moved(&self) {
            self.running.ask(|asked| {
                asked.changes += 1;
                asked.moved = true;
            });
        }

        fn open(&self) {
            self.running.ask(|asked| asked.open = true);
        }

        async fn next(&mut self) -> (Instant, u32) {
            tokio::time::timeout(Duration::from_secs(600), self.batches.recv())
                .await
                .expect("a batch within ten minutes")
                .expect("the item runs")
        }

        async fn quiet(&mut self) {
            sleep(FLUSH * 10).await;
            assert!(self.batches.try_recv().is_err());
        }

        async fn ends(&self) {
            for _ in 0..10 {
                if Arc::strong_count(&self.alive) == 1 {
                    return;
                }
                sleep(FLUSH).await;
            }
            panic!("the item still runs");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_goes_before_the_item_is_ready_and_a_move_made_before_answers_its_first_batch()
    {
        let mut rig = rig::<false>(false);
        rig.moved();
        rig.quiet().await;
        sleep(Duration::from_millis(10)).await;
        let asked = Instant::now();
        rig.open();
        let (at, first) = rig.next().await;
        assert_eq!((at, first), (asked, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_waits_for_the_interval_that_each_batch_restarts_and_a_move_does_not() {
        let mut rig = rig::<false>(true);
        rig.change();
        let (first, _) = rig.next().await;
        rig.running.ack(1);
        sleep(Duration::from_millis(10)).await;
        rig.change();
        let (at, second) = rig.next().await;
        assert_eq!((at - first, second), (FLUSH, 2));
        rig.running.ack(2);
        sleep(Duration::from_millis(10)).await;
        let asked = Instant::now();
        rig.moved();
        let (at, third) = rig.next().await;
        assert_eq!((at, third), (asked, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn an_ack_that_comes_after_the_tick_flushes_at_once_and_the_interval_restarts_with_it() {
        let mut rig = rig::<false>(true);
        rig.change();
        rig.next().await;
        rig.change();
        sleep(FLUSH * 3 + Duration::from_millis(20)).await;
        assert!(rig.batches.try_recv().is_err(), "it waits for the ack");
        let acked = Instant::now();
        rig.running.ack(1);
        let (at, late) = rig.next().await;
        assert_eq!((at, late), (acked, 2));
        rig.change();
        rig.running.ack(2);
        let (next, third) = rig.next().await;
        assert_eq!((next - at, third), (FLUSH, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_made_while_a_batch_waits_goes_out_with_its_ack_and_leaves_no_tick_owed() {
        let mut rig = rig::<false>(true);
        rig.change();
        rig.next().await;
        sleep(Duration::from_millis(5)).await;
        rig.moved();
        sleep(Duration::from_millis(5)).await;
        assert!(rig.batches.try_recv().is_err(), "it waits for the ack");
        let acked = Instant::now();
        rig.running.ack(1);
        let (at, moved) = rig.next().await;
        assert_eq!((at, moved), (acked, 2));
        rig.change();
        rig.running.ack(2);
        let (next, _) = rig.next().await;
        assert_eq!(next - at, FLUSH);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_ack_of_the_batch_in_flight_frees_it() {
        let mut rig = rig::<false>(true);
        rig.change();
        rig.next().await;
        rig.change();
        rig.running.ack(7);
        rig.quiet().await;
        assert_eq!(rig.seen.acks.load(Ordering::Relaxed), 0);
        rig.running.ack(1);
        rig.next().await;
        assert_eq!(rig.seen.acks.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_event_of_the_items_own_waits_for_the_tick() {
        let mut rig = rig::<false>(true);
        rig.change();
        let (first, _) = rig.next().await;
        rig.running.ack(1);
        sleep(Duration::from_millis(10)).await;
        rig.events.notify_one();
        let (at, second) = rig.next().await;
        assert_eq!((at - first, second), (FLUSH, 2));
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_that_waits_for_an_ack_is_not_woken_by_the_interval() {
        let asks = Arc::new(Asks::<Asked>::default());
        let (mut item, seen, _events, _alive) = item::<false>(true);
        let (sender, mut batches) = mpsc::unbounded_channel();
        let polls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&polls);
        let running = Arc::clone(&asks);
        let _task = tokio::spawn(async move {
            let mut seq = 0;
            let mut send = move |batch: u32| sender.send(batch).is_ok();
            let mut task = Box::pin(run(&mut item, &running, &mut seq, &mut send));
            std::future::poll_fn(|cx| {
                counted.fetch_add(1, Ordering::Relaxed);
                task.as_mut().poll(cx)
            })
            .await;
        });
        asks.ask(|asked| asked.changes += 1);
        batches.recv().await.expect("the first batch");
        waits_unwoken(&polls, &seen).await;

        asks.ack(1);
        sleep(Duration::from_millis(1)).await;
        asks.ask(|asked| {
            asked.changes += 1;
            asked.moved = true;
        });
        batches.recv().await.expect("the batch of the move");
        waits_unwoken(&polls, &seen).await;
    }

    async fn waits_unwoken(polls: &AtomicUsize, seen: &Seen) {
        sleep(Duration::from_millis(1)).await;
        let counts = || {
            (
                polls.load(Ordering::Relaxed),
                seen.ticks.load(Ordering::Relaxed),
            )
        };
        let before = counts();
        sleep(FLUSH * 10).await;
        assert_eq!(counts(), before);
    }

    #[tokio::test(start_paused = true)]
    async fn the_ticks_missed_while_a_batch_waited_are_skipped() {
        let mut rig = rig::<false>(true);
        rig.change();
        rig.next().await;
        sleep(Duration::from_secs(10)).await;
        let ticked = rig.seen.ticks.load(Ordering::Relaxed);
        rig.running.ack(1);
        sleep(Duration::from_millis(1)).await;
        assert_eq!(rig.seen.ticks.load(Ordering::Relaxed), ticked + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_that_drains_is_ticked_while_a_batch_waits_and_sends_nothing_more() {
        let mut rig = rig::<true>(true);
        rig.change();
        rig.next().await;
        rig.change();
        let ticked = rig.seen.ticks.load(Ordering::Relaxed);
        rig.quiet().await;
        assert!(rig.seen.ticks.load(Ordering::Relaxed) >= ticked + 9);
        rig.running.ack(1);
        let (_, second) = rig.next().await;
        assert_eq!(second, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_that_drains_is_ticked_every_interval_however_often_it_moves() {
        let mut rig = rig::<true>(true);
        rig.moved();
        let (_, first) = rig.next().await;
        rig.running.ack(first);
        let ticked = rig.seen.ticks.load(Ordering::Relaxed);
        for _ in 0..50 {
            rig.moved();
            sleep(FLUSH * 2 / 5).await;
            while let Ok((_, seq)) = rig.batches.try_recv() {
                rig.running.ack(seq);
            }
        }
        assert!(rig.seen.ticks.load(Ordering::Relaxed) >= ticked + 19);
    }

    #[tokio::test(start_paused = true)]
    async fn the_batches_count_from_one_and_the_end_of_an_item_that_panics_follows_the_last() {
        let mut rig = rig::<false>(true);
        for expected in 1..=2 {
            rig.change();
            let (_, seq) = rig.next().await;
            assert_eq!(seq, expected);
            rig.running.ack(seq);
            sleep(FLUSH * 3).await;
        }
        rig.running.ask(|asked| asked.panic = true);
        let (_, last) = rig.next().await;
        assert_eq!(last, 3);
        rig.change();
        rig.quiet().await;
        rig.running
            .ask(|asked| assert!(asked.ended, "the end saw what was asked"));
        rig.ends().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_armed_to_panic_ends_with_its_first_number() {
        twigo_panic::inject::arm("scripted", 1);
        let mut rig = rig::<false>(true);
        let (_, last) = rig.next().await;
        assert_eq!(last, 1);
        rig.change();
        rig.quiet().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_task_ends_when_a_send_says_the_owner_is_gone_and_when_the_owner_drops_it() {
        let (item, seen, _events, alive) = item::<false>(true);
        let sent = Arc::clone(&seen);
        let running = Running::spawn("scripted", item, move |_| {
            sent.sent.fetch_add(1, Ordering::Relaxed);
            false
        });
        running.ask(|asked| asked.changes += 1);
        sleep(FLUSH * 3).await;
        assert_eq!(Arc::strong_count(&alive), 1, "it ended with its first send");
        running.ask(|asked| asked.changes += 1);
        sleep(FLUSH * 3).await;
        assert_eq!(seen.sent.load(Ordering::Relaxed), 1);

        let rig = rig::<false>(true);
        assert_eq!(Arc::strong_count(&rig.alive), 2);
        let Rig { running, alive, .. } = rig;
        drop(running);
        sleep(FLUSH).await;
        assert_eq!(Arc::strong_count(&alive), 1);
    }
}
