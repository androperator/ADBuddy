//! What has been read and not yet been told.
//!
//! This is the only place where entries are dropped. Reading never waits for it: Android would
//! then skip entries without a word.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::{Entry, Gap, Update};

/// Above what is kept of the past, which comes all at once.
const LIMIT: usize = super::PAST_LIMIT + 16 * 1024 * 1024;
const BATCH: usize = 500;
const BATCH_SIZE: usize = 128 * 1024;
/// How long an entry waits for others.
const BATCH_WAIT: Duration = Duration::from_millis(100);
/// How long the last entries may take once there will be no more.
const LAST: Duration = Duration::from_secs(10);

enum Item {
    Entry(Entry),
    Other(Update),
}

#[derive(Default)]
struct State {
    items: VecDeque<Item>,
    /// How many of them are entries, and how large those are.
    entries: usize,
    size: usize,
    give_up: Option<Instant>,
}

#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|it| it.into_inner())
    }

    pub fn add(&self, entries: impl IntoIterator<Item = Entry>) {
        let mut state = self.lock();
        for entry in entries {
            state.entries += 1;
            state.size += entry.size();
            state.items.push_back(Item::Entry(entry));
            state.drop_oldest(LIMIT);
        }
        drop(state);
        self.changed.notify_one();
    }

    pub fn tell(&self, update: Update) {
        self.lock().items.push_back(Item::Other(update));
        self.changed.notify_one();
    }

    /// Nothing more will come.
    pub fn close(&self) {
        self.lock().give_up = Some(Instant::now() + LAST);
        self.changed.notify_one();
    }

    /// Waits for what to tell next. `None` if that was all.
    pub fn next(&self) -> Option<Update> {
        let waits = |state: &mut State| state.items.is_empty() && state.give_up.is_none();
        let state = self.changed.wait_while(self.lock(), waits);
        let mut state = state.unwrap_or_else(|it| it.into_inner());
        if matches!(state.items.front(), Some(Item::Entry(_))) {
            let is_short = |state: &mut State| {
                state.entries < BATCH
                    && state.size < BATCH_SIZE
                    && state.give_up.is_none()
                    && state.entries == state.items.len()
            };
            let waited = self.changed.wait_timeout_while(state, BATCH_WAIT, is_short);
            state = waited.unwrap_or_else(|it| it.into_inner()).0;
        }
        if state.give_up.is_some_and(|it| Instant::now() >= it) {
            state.drop_oldest(0);
        }
        state.take()
    }
}

impl State {
    fn take(&mut self) -> Option<Update> {
        let mut batch = Vec::new();
        let mut size = 0;
        while batch.len() < BATCH && size < BATCH_SIZE {
            match self.items.pop_front() {
                Some(Item::Entry(entry)) => {
                    size += entry.size();
                    batch.push(entry);
                }
                Some(Item::Other(update)) if batch.is_empty() => return Some(update),
                Some(other) => {
                    self.items.push_front(other);
                    break;
                }
                None => break,
            }
        }
        self.entries -= batch.len();
        self.size -= size;
        (!batch.is_empty()).then_some(Update::Entries(batch))
    }

    /// Counts what it drops into one gap, which stays where those entries were.
    fn drop_oldest(&mut self, limit: usize) {
        while self.size > limit {
            let is_entry = |item: &Item| matches!(item, Item::Entry(_));
            let Some(at) = self.items.iter().position(is_entry) else {
                return;
            };
            if let Some(Item::Entry(entry)) = self.items.remove(at) {
                self.entries -= 1;
                self.size -= entry.size();
            }
            let before = at.checked_sub(1).and_then(|at| self.items.get_mut(at));
            if let Some(Item::Other(Update::Gap(Gap::SlowReader(count)))) = before {
                *count += 1;
            } else {
                let gap = Update::Gap(Gap::SlowReader(1));
                self.items.insert(at, Item::Other(gap));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::entry::Parser;
    use super::*;

    fn entry(number: usize, length: usize) -> Entry {
        let text = format!("{number} {}", "x".repeat(length));
        let mut bytes = ((text.len() + 2) as u16).to_le_bytes().to_vec();
        bytes.extend([28, 0]);
        bytes.extend([0; 24]);
        bytes.extend([4, 0]);
        bytes.extend(text.bytes());
        let mut parser = Parser::default();
        parser.add(&bytes);
        parser.next().unwrap().unwrap()
    }

    fn numbers(update: Option<Update>) -> Vec<usize> {
        let Some(Update::Entries(entries)) = update else {
            panic!("{update:?}");
        };
        let number = |it: &Entry| it.message.split(' ').next().unwrap().parse().unwrap();
        entries.iter().map(number).collect()
    }

    #[test]
    fn hands_over_batches_in_order() {
        let queue = Queue::default();
        queue.add((0..1100).map(|it| entry(it, 1)));
        queue.tell(Update::Gap(Gap::NotInLog));
        queue.add([entry(1100, 1)]);
        assert_eq!(numbers(queue.next()), (0..500).collect::<Vec<_>>());
        assert_eq!(numbers(queue.next()), (500..1000).collect::<Vec<_>>());
        assert_eq!(numbers(queue.next()), (1000..1100).collect::<Vec<_>>());
        assert!(matches!(queue.next(), Some(Update::Gap(Gap::NotInLog))));
        assert_eq!(numbers(queue.next()), [1100]);
        queue.close();
        assert!(queue.next().is_none());
    }

    #[test]
    fn a_batch_is_not_much_larger_than_its_limit() {
        let queue = Queue::default();
        queue.add((0..100).map(|it| entry(it, 4000)));
        let first = numbers(queue.next()).len();
        assert!((30..35).contains(&first), "{first}");
    }

    #[test]
    fn collects_what_comes_at_about_the_same_time() {
        let queue = Queue::default();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for number in 0..3 {
                    queue.add([entry(number, 1)]);
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            assert_eq!(numbers(queue.next()), [0, 1, 2]);
        });
    }

    #[test]
    fn drops_the_oldest_and_says_how_many() {
        let queue = Queue::default();
        let size = entry(10_000, 4000).size();
        let all = LIMIT / size * 2;
        queue.add([entry(0, 4000)]);
        queue.tell(Update::Gap(Gap::Restarted));
        queue.add((1..all).map(|it| entry(it, 4000)));
        assert!(queue.lock().size <= LIMIT);
        assert!(matches!(
            queue.next(),
            Some(Update::Gap(Gap::SlowReader(1)))
        ));
        assert!(matches!(queue.next(), Some(Update::Gap(Gap::Restarted))));
        let Some(Update::Gap(Gap::SlowReader(dropped))) = queue.next() else {
            panic!("nothing was dropped");
        };
        queue.close();
        let mut kept = Vec::new();
        while let Some(update) = queue.next() {
            kept.extend(numbers(Some(update)));
        }
        assert_eq!(kept, (dropped + 1..all).collect::<Vec<_>>());
        let state = queue.lock();
        assert_eq!((state.size, state.entries), (0, 0));
    }

    #[test]
    fn gives_up_on_the_last_entries_and_says_so() {
        let queue = Queue::default();
        queue.add((0..1000).map(|it| entry(it, 1)));
        queue.close();
        assert_eq!(numbers(queue.next()).len(), 500);
        queue.lock().give_up = Some(Instant::now());
        assert!(matches!(
            queue.next(),
            Some(Update::Gap(Gap::SlowReader(500)))
        ));
        assert!(queue.next().is_none());
    }
}
