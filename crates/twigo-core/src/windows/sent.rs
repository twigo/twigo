//! The numbers each page's commands named, so that the shell runs a command
//! once however often a transport sends it (ARCHITECTURE 2.1, "Multiple
//! windows").

use std::collections::{BTreeSet, HashMap, VecDeque};

use twigo_ipc::PageId;

/// The numbers a page's record holds above its floor at most. Past them every
/// number not yet received below the lowest one kept counts as received, so a
/// command that arrives after more than this many later ones is refused as a
/// repeat.
const IN_FLIGHT: usize = 1024;

/// The pages that ended whose records stay, since their documents may still
/// send a command again. A command that names a page older than these is
/// refused as one that names no page.
const ENDED: usize = 8;

/// The records of the pages the windows show and of the last [`ENDED`] that
/// ended.
#[derive(Default)]
pub(super) struct Sent {
    pages: HashMap<PageId, Numbers>,
    ended: VecDeque<PageId>,
}

/// The numbers one page's commands named, from 1.
#[derive(Default)]
struct Numbers {
    /// Every number up to it was received.
    floor: u64,
    /// The numbers received above `floor + 1`, which was not.
    above: BTreeSet<u64>,
}

impl Sent {
    pub(super) fn open(&mut self, page: PageId) {
        self.pages.insert(page, Numbers::default());
    }

    pub(super) fn end(&mut self, page: PageId) {
        self.ended.push_back(page);
        if self.ended.len() > ENDED
            && let Some(oldest) = self.ended.pop_front()
        {
            self.pages.remove(&oldest);
        }
    }

    /// Whether `page` sends `number` for the first time; `None` for a page
    /// with no record.
    pub(super) fn take(&mut self, page: PageId, number: u64) -> Option<bool> {
        self.pages
            .get_mut(&page)
            .map(|numbers| numbers.take(number))
    }
}

impl Numbers {
    fn take(&mut self, number: u64) -> bool {
        if number <= self.floor || !self.above.insert(number) {
            return false;
        }
        if self.above.len() > IN_FLIGHT
            && let Some(&lowest) = self.above.first()
        {
            self.floor = lowest - 1;
        }
        while let Some(&lowest) = self.above.first()
            && lowest - 1 == self.floor
        {
            self.above.pop_first();
            self.floor = lowest;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_run_in_order_keeps_no_number_above_its_floor() {
        let mut numbers = Numbers::default();
        for number in 1..=100_000 {
            assert!(numbers.take(number), "{number} is new");
            assert!(
                numbers.above.is_empty(),
                "{number} kept {:?}",
                numbers.above
            );
        }
        assert!(!numbers.take(1));
        assert!(!numbers.take(100_000));
        assert!(numbers.take(100_001));
    }

    #[test]
    fn a_gap_that_never_fills_keeps_at_most_the_commands_in_flight() {
        let mut numbers = Numbers::default();
        for number in 2..=100_000 {
            assert!(numbers.take(number), "{number} is new");
            assert!(
                numbers.above.len() <= IN_FLIGHT,
                "{number} kept {}",
                numbers.above.len()
            );
        }
        assert!(!numbers.take(2));
        assert!(!numbers.take(100_000));
        assert!(!numbers.take(1), "given up for received");
        assert!(numbers.take(100_001));
    }

    #[test]
    fn records_stay_for_the_pages_shown_and_the_last_that_ended() {
        let mut sent = Sent::default();
        sent.open(PageId(0));
        for page in 1..=100 {
            sent.open(PageId(page));
            sent.end(PageId(page - 1));
            assert!(
                sent.pages.len() <= ENDED + 1,
                "{} records",
                sent.pages.len()
            );
        }
        assert_eq!(sent.take(PageId(100), 1), Some(true));
        assert_eq!(sent.take(PageId(100 - ENDED as u64), 1), Some(true));
        assert_eq!(sent.take(PageId(99 - ENDED as u64), 1), None);
    }
}
