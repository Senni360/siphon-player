//! Small building blocks for the optimistic interface (see `AGENTS.md`).
//!
//! [`Held`] keeps a value the interface shows ahead of the backend, and when
//! it was chosen. [`Latest`] numbers requests so that only the answer to the
//! newest one is taken.

use std::time::{Duration, Instant};

/// A value shown before the backend confirms it, with the moment it was set.
///
/// Expiry is lazy: a value older than its time to live stays stored, and
/// [`Held::peek`] still returns it, until it is cleared, resolved or
/// replaced. [`Held::get`] and [`Held::shown`] only answer while it is fresh.
#[derive(Clone, Debug)]
pub(crate) struct Held<T> {
    slot: Option<(T, Instant)>,
    ttl: Duration,
}

impl<T> Held<T> {
    pub(crate) const fn new(ttl: Duration) -> Self {
        Self { slot: None, ttl }
    }

    /// Holds `value` from now on, replacing whatever was held.
    pub(crate) fn set(&mut self, value: T) {
        self.slot = Some((value, Instant::now()));
    }

    /// Starts the held value's time again, keeping the value.
    pub(crate) fn touch(&mut self) {
        if let Some((_, at)) = &mut self.slot {
            *at = Instant::now();
        }
    }

    pub(crate) fn clear(&mut self) {
        self.slot = None;
    }

    /// Takes the value out, whatever its age.
    #[cfg(test)]
    pub(crate) fn take(&mut self) -> Option<T> {
        self.slot.take().map(|(value, _)| value)
    }

    /// Empties the hold, and returns the value only if it was still fresh.
    pub(crate) fn take_fresh(&mut self) -> Option<T> {
        let ttl = self.ttl;
        self.slot
            .take()
            .filter(|(_, at)| at.elapsed() < ttl)
            .map(|(value, _)| value)
    }

    /// The value while it is fresh.
    pub(crate) fn get(&self) -> Option<&T> {
        self.slot
            .as_ref()
            .filter(|(_, at)| at.elapsed() < self.ttl)
            .map(|(value, _)| value)
    }

    /// The value while it is fresh, to change in place.
    #[cfg(test)]
    pub(crate) fn get_mut(&mut self) -> Option<&mut T> {
        let ttl = self.ttl;
        self.slot
            .as_mut()
            .filter(|(_, at)| at.elapsed() < ttl)
            .map(|(value, _)| value)
    }

    /// The value and how long it has been held, while it is fresh.
    pub(crate) fn get_with_age(&self) -> Option<(&T, Duration)> {
        self.slot
            .as_ref()
            .map(|(value, at)| (value, at.elapsed()))
            .filter(|(_, age)| *age < self.ttl)
    }

    /// The stored value at any age.
    pub(crate) fn peek(&self) -> Option<&T> {
        self.slot.as_ref().map(|(value, _)| value)
    }

    /// The stored value at any age, to change in place.
    pub(crate) fn peek_mut(&mut self) -> Option<&mut T> {
        self.slot.as_mut().map(|(value, _)| value)
    }

    /// Whether a value is stored, at any age.
    pub(crate) fn is_set(&self) -> bool {
        self.slot.is_some()
    }

    /// Whether a value is stored and still fresh.
    pub(crate) fn is_active(&self) -> bool {
        self.slot
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < self.ttl)
    }

    /// When the stored value was set.
    pub(crate) fn since(&self) -> Option<Instant> {
        self.slot.as_ref().map(|(_, at)| *at)
    }

    /// Makes the stored value look `by` older, so a test needs no sleep.
    #[cfg(test)]
    pub(crate) fn backdate(&mut self, by: Duration) {
        if let Some((_, at)) = &mut self.slot {
            *at = at.checked_sub(by).expect("an instant that far back");
        }
    }
}

impl<T: Copy> Held<T> {
    /// The held value while it is fresh, otherwise what the backend reports.
    pub(crate) fn shown(&self, reported: T) -> T {
        self.get().copied().unwrap_or(reported)
    }
}

impl<T: PartialEq> Held<T> {
    /// Clears the hold once the backend reports the held value, at any age.
    /// Returns whether it did.
    pub(crate) fn resolve(&mut self, reported: &T) -> bool {
        let agrees = self.peek() == Some(reported);
        if agrees {
            self.clear();
        }
        agrees
    }

    /// Keeps the hold only while it is fresh and the backend still reports
    /// something else, and returns it then. Otherwise clears it.
    pub(crate) fn settle(&mut self, reported: &T) -> Option<&T> {
        if self.get().is_some_and(|held| held != reported) {
            self.peek()
        } else {
            self.clear();
            None
        }
    }
}

/// Numbers requests so that an answer to anything but the newest is dropped.
///
/// `next` issues a number and opens it; `cancel` stops waiting for the newest
/// without issuing another, and `invalidate` makes every number issued so far
/// stale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Latest {
    last: u64,
    open: bool,
}

impl Latest {
    pub(crate) const fn new() -> Self {
        Self {
            last: 0,
            open: false,
        }
    }

    /// A serial that issued `id` last and still waits for its answer.
    #[cfg(test)]
    pub(crate) const fn awaiting(id: u64) -> Self {
        Self {
            last: id,
            open: true,
        }
    }

    /// Issues the next number, which is now the one awaited.
    pub(crate) fn next(&mut self) -> u64 {
        self.last = self.last.wrapping_add(1);
        self.open = true;
        self.last
    }

    /// The newest number issued.
    pub(crate) fn current(&self) -> u64 {
        self.last
    }

    /// Whether `id` is the newest number issued.
    pub(crate) fn is_current(&self, id: u64) -> bool {
        id == self.last
    }

    /// Makes every number issued so far stale, waiting for none.
    pub(crate) fn invalidate(&mut self) {
        self.last = self.last.wrapping_add(1);
        self.open = false;
    }

    /// Whether any number was issued (or invalidated) yet.
    pub(crate) fn issued(&self) -> bool {
        self.last != 0
    }

    /// Whether the newest number still waits for its answer.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Whether `id` is the newest number and still waits for its answer.
    pub(crate) fn is_awaiting(&self, id: u64) -> bool {
        self.open && id == self.last
    }

    /// Stops waiting for the newest number, keeping it current.
    pub(crate) fn cancel(&mut self) {
        self.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(5);

    #[test]
    fn an_empty_hold_shows_nothing() {
        let mut held: Held<u32> = Held::new(TTL);
        assert!(!held.is_set());
        assert!(!held.is_active());
        assert_eq!(held.get(), None);
        assert_eq!(held.peek(), None);
        assert_eq!(held.since(), None);
        assert_eq!(held.shown(7), 7);
        assert_eq!(held.take(), None);
        assert_eq!(held.take_fresh(), None);
        assert!(!held.resolve(&7));
        assert_eq!(held.settle(&7), None);
    }

    #[test]
    fn a_set_value_shows_while_fresh() {
        let mut held = Held::new(TTL);
        let before = Instant::now();
        held.set(3_u32);
        assert!(held.is_set());
        assert!(held.is_active());
        assert_eq!(held.get(), Some(&3));
        assert_eq!(held.peek(), Some(&3));
        assert!(held.since().is_some_and(|at| at >= before));
        assert!(
            held.get_with_age()
                .is_some_and(|(value, age)| *value == 3 && age < TTL)
        );
        *held.get_mut().unwrap() = 4;
        assert_eq!(held.shown(9), 4);
        *held.peek_mut().unwrap() = 5;
        assert_eq!(held.take(), Some(5));
        assert!(!held.is_set());
    }

    #[test]
    fn expiry_is_lazy_and_the_boundary_is_exclusive() {
        let mut held = Held::new(TTL);
        held.set(1_u32);
        held.backdate(TTL - Duration::from_millis(1));
        // Elapsed time only grows, but a millisecond is plenty for a test.
        assert!(held.is_active(), "just inside the hold");
        assert_eq!(held.get(), Some(&1));

        held.backdate(Duration::from_millis(1));
        assert!(!held.is_active(), "the hold ends at its time to live");
        assert_eq!(held.get(), None);
        assert_eq!(held.get_mut(), None);
        assert_eq!(held.get_with_age(), None);
        assert_eq!(held.shown(2), 2);
        assert!(held.is_set(), "an expired value stays stored");
        assert_eq!(held.peek(), Some(&1));
        assert_eq!(held.peek_mut(), Some(&mut 1));
    }

    #[test]
    fn resolve_clears_a_matching_value_at_any_age() {
        let mut held = Held::new(TTL);
        held.set(true);
        assert!(!held.resolve(&false), "a different report keeps the hold");
        assert!(held.is_set());

        held.backdate(TTL * 10);
        assert!(!held.resolve(&false));
        assert!(held.is_set(), "an old value that disagrees is not cleared");
        assert!(held.resolve(&true), "an old value that agrees is cleared");
        assert!(!held.is_set());
    }

    #[test]
    fn settle_keeps_only_a_fresh_disagreeing_value() {
        let mut held = Held::new(TTL);
        held.set(1_u32);
        assert_eq!(held.settle(&2), Some(&1));
        assert!(held.is_set());
        assert_eq!(held.settle(&1), None, "agreement settles");
        assert!(!held.is_set());

        held.set(1);
        held.backdate(TTL);
        assert_eq!(held.settle(&2), None, "an expired value settles");
        assert!(!held.is_set());
    }

    #[test]
    fn take_fresh_always_empties() {
        let mut held = Held::new(TTL);
        held.set(1_u32);
        assert_eq!(held.take_fresh(), Some(1));
        assert!(!held.is_set());

        held.set(2);
        held.backdate(TTL);
        assert_eq!(held.take_fresh(), None);
        assert!(!held.is_set(), "an expired value is emptied too");
    }

    #[test]
    fn touch_restarts_the_time_and_keeps_the_value() {
        let mut held = Held::new(TTL);
        held.touch();
        assert!(!held.is_set(), "touching nothing holds nothing");

        held.set(1_u32);
        held.backdate(TTL);
        assert!(!held.is_active());
        held.touch();
        assert!(held.is_active());
        assert_eq!(held.get(), Some(&1));
    }

    #[test]
    fn clear_and_set_replace() {
        let mut held = Held::new(TTL);
        held.set(1_u32);
        held.backdate(TTL);
        held.set(2);
        assert_eq!(held.get(), Some(&2), "a new value holds afresh");
        held.clear();
        assert!(!held.is_set());
    }

    #[test]
    fn latest_takes_only_the_newest_answer() {
        let mut latest = Latest::new();
        assert_eq!(latest, Latest::default());
        assert!(!latest.issued());
        assert!(!latest.is_open());
        assert_eq!(latest.current(), 0);

        let first = latest.next();
        let second = latest.next();
        assert_eq!((first, second), (1, 2));
        assert!(latest.issued());
        assert!(latest.is_open());
        assert!(latest.is_current(second));
        assert!(!latest.is_current(first));
        assert!(latest.is_awaiting(second));
        assert!(!latest.is_awaiting(first));
    }

    #[test]
    fn latest_cancel_keeps_the_number_but_stops_waiting() {
        let mut latest = Latest::new();
        let id = latest.next();
        latest.cancel();
        assert!(latest.is_current(id));
        assert!(!latest.is_open());
        assert!(!latest.is_awaiting(id));
    }

    #[test]
    fn latest_invalidate_makes_every_issued_number_stale() {
        let mut latest = Latest::new();
        latest.invalidate();
        assert!(latest.issued(), "invalidating counts as issuing");
        assert!(!latest.is_open());

        let id = latest.next();
        latest.invalidate();
        assert!(!latest.is_current(id));
        assert!(!latest.is_awaiting(id));
        assert!(!latest.is_open());
        assert_eq!(latest.current(), id + 1);
    }

    #[test]
    fn latest_awaiting_stands_in_for_a_sent_request() {
        let mut latest = Latest::awaiting(7);
        assert!(latest.is_awaiting(7));
        assert_eq!(latest.next(), 8);
    }

    #[test]
    fn latest_wraps_around() {
        let mut latest = Latest {
            last: u64::MAX,
            open: false,
        };
        assert_eq!(latest.next(), 0);
        assert!(latest.is_awaiting(0));
        assert!(!latest.issued(), "zero reads as nothing issued");
        assert_eq!(latest.next(), 1);
        latest.last = u64::MAX;
        latest.invalidate();
        assert_eq!(latest.current(), 0);
    }
}
