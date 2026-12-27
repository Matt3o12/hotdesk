//! Places for connections. Those that have not shown yet what they want have places of their own, so that they cannot take
//! them away from others, and the port never stops looking at new ones.

use std::{
    net::{Shutdown, TcpStream},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

/// A new connection may keep its place for this time in any case.
const MIN_AGE: Duration = Duration::from_millis(100);

/// The same if it already said what it wants, and only waits for its session. This is much longer than most requests take,
/// but if a server hangs, the names of others work again after this time.
const MIN_QUEUED: Duration = Duration::from_secs(10);

/// How many connections may be on their way to the same session at once. If it hangs, the others still have places. This is
/// also less than what a session answers at once.
const MAX_PASSING: usize = 30;

const PAUSE: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nobody has looked at it yet.
    New,
    /// The client or the server has to say something first, or the client has to take an answer.
    Silent,
    /// The first request arrives.
    Reading,
    /// Another session is asked to take it.
    Passing(String),
    /// Waits for a place in its session.
    Queued,
}

struct Entry {
    number: u64,
    state: State,
    since: Instant,
    client: Weak<TcpStream>,
    /// Its thread does not know it yet.
    is_dropped: bool,
}

/// The connections that have not found their session yet
pub struct Waiting {
    max: usize,
    /// In the order of their arrival, and the number of the next one
    all: Mutex<(Vec<Entry>, u64)>,
}

/// The place of one of them. It is free again when this is dropped.
pub struct Ticket {
    all: Arc<Waiting>,
    number: u64,
}

impl Waiting {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(Self {
            max,
            all: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, (Vec<Entry>, u64)> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enter(self: &Arc<Self>, client: &Arc<TcpStream>) -> Ticket {
        let (all, next) = &mut *self.lock();
        *next += 1;
        all.push(Entry {
            number: *next,
            state: State::New,
            since: Instant::now(),
            client: Arc::downgrade(client),
            is_dropped: false,
        });
        Ticket {
            all: Arc::clone(self),
            number: *next,
        }
    }

    /// Whether another one can come. Otherwise breaks off a few, so that there is room in a moment: those that have been
    /// silent for the longest time, or else those that wait for their session for the longest time.
    pub fn has_room(&self) -> bool {
        let (all, _) = &mut *self.lock();
        if all.len() < self.max {
            return true;
        }
        // One by one would take too long if many more are waiting outside.
        let wanted = 1 + self.max / 20;
        let is_silent = |entry: &Entry| {
            matches!(entry.state, State::Silent | State::Reading) && entry.since.elapsed() > MIN_AGE
        };
        let is_queued =
            |entry: &Entry| entry.state == State::Queued && entry.since.elapsed() > MIN_QUEUED;
        let mut dropped = all.iter().filter(|entry| entry.is_dropped).count();
        for may_go in [&is_silent as &dyn Fn(&Entry) -> bool, &is_queued] {
            for entry in all.iter_mut() {
                if dropped >= wanted {
                    return false;
                }
                if !entry.is_dropped && may_go(entry) {
                    dropped += 1;
                    entry.is_dropped = true;
                    if let Some(client) = entry.client.upgrade() {
                        // Wakes its thread.
                        let _ = client.shutdown(Shutdown::Read);
                    }
                }
            }
        }
        false
    }

    /// Whether some may just be on their way to another session. A client that has only just connected probably sends its
    /// request in a moment.
    pub fn is_busy(&self) -> bool {
        let is_busy = |entry: &Entry| match entry.state {
            State::New | State::Reading | State::Passing(_) => !entry.is_dropped,
            State::Silent => entry.since.elapsed() < MIN_AGE,
            State::Queued => false,
        };
        self.lock().0.iter().any(is_busy)
    }
}

impl Ticket {
    /// Returns false if the connection was broken off. Then nothing more may happen with it.
    #[must_use]
    pub fn set(&self, state: State) -> bool {
        let (all, _) = &mut *self.all.lock();
        let entry = all.iter_mut().find(|entry| entry.number == self.number);
        let entry = entry.filter(|entry| !entry.is_dropped);
        entry.map(|entry| entry.state = state).is_some()
    }

    pub fn is_over(&self) -> bool {
        let (all, _) = &*self.all.lock();
        let ours = all.iter().find(|entry| entry.number == self.number);
        ours.is_none_or(|entry| entry.is_dropped)
    }

    /// Runs this until it has an answer, but only if few others do the same for this session, and not for longer than
    /// `limit`. Returns nothing if there was no answer, or if the connection was broken off.
    pub fn pass<T>(
        &self,
        session: &str,
        limit: Duration,
        mut step: impl FnMut() -> Option<T>,
    ) -> Option<T> {
        let start = Instant::now();
        while !self.is_over() {
            if self.may_pass(session) {
                if let Some(answer) = step() {
                    return Some(answer);
                }
                if !self.set(State::Queued) {
                    return None;
                }
            }
            if start.elapsed() > limit {
                return None;
            }
            sleep(PAUSE);
        }
        None
    }

    fn may_pass(&self, session: &str) -> bool {
        let (all, _) = &mut *self.all.lock();
        let state = State::Passing(session.to_owned());
        let is_possible = all.iter().filter(|entry| entry.state == state).count() < MAX_PASSING;
        let entry = all.iter_mut().find(|entry| entry.number == self.number);
        let entry = entry.filter(|entry| !entry.is_dropped);
        entry.is_some_and(|entry| {
            entry.state = if is_possible { state } else { State::Queued };
            is_possible
        })
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.all.lock().0.retain(|one| one.number != self.number);
    }
}

/// For the connections that lead to the VM
pub struct Places {
    max: usize,
    used: AtomicUsize,
}

/// Is free again when this is dropped.
pub struct Place(Arc<Places>);

impl Places {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(Self {
            max,
            used: AtomicUsize::new(0),
        })
    }

    /// Returns nothing if all are taken.
    pub fn take(self: &Arc<Self>) -> Option<Place> {
        let more = |used| (used < self.max).then_some(used + 1);
        let taken = self
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, more);
        taken.is_ok().then(|| Place(Arc::clone(self)))
    }

    /// Waits as long as `goes_on` returns true.
    pub fn wait(self: &Arc<Self>, goes_on: impl Fn() -> bool) -> Option<Place> {
        while goes_on() {
            if let Some(place) = self.take() {
                return Some(place);
            }
            sleep(PAUSE);
        }
        None
    }

    #[cfg(test)]
    pub fn used(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::PATIENCE;
    use std::net::TcpListener;

    fn connection() -> (TcpStream, Arc<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (client, Arc::new(listener.accept().unwrap().0))
    }

    #[test]
    fn the_longest_silent_one_makes_room() {
        let waiting = Waiting::new(3);
        let (_client, server) = connection();
        let tickets: Vec<_> = (0..3).map(|_| waiting.enter(&server)).collect();
        let states = [State::Queued, State::Reading, State::Silent];
        for (ticket, state) in tickets.iter().zip(states) {
            assert!(ticket.set(state));
        }
        let over = || tickets.iter().map(Ticket::is_over).collect::<Vec<_>>();
        sleep(MIN_AGE * 2);
        assert!(!waiting.has_room());
        assert_eq!(over(), [false, true, false]);
        // One after the other
        assert!(!waiting.has_room());
        assert_eq!(over(), [false, true, false]);
        assert!(!tickets[1].set(State::Reading));
    }

    #[test]
    fn those_that_only_wait_for_a_place_stay() {
        let waiting = Waiting::new(2);
        let (_client, server) = connection();
        let tickets = [waiting.enter(&server), waiting.enter(&server)];
        for ticket in &tickets {
            assert!(ticket.set(State::Queued));
        }
        let make_older = |age| {
            for entry in &mut waiting.lock().0 {
                entry.since = Instant::now().checked_sub(age).unwrap();
            }
        };
        make_older(MIN_QUEUED / 2);
        assert!(!waiting.has_room());
        assert!(!tickets.iter().any(Ticket::is_over));
        make_older(MIN_QUEUED * 2);
        assert!(!waiting.has_room());
        assert!(tickets[0].is_over());
    }

    #[test]
    fn only_a_few_wait_for_the_same_session() {
        let waiting = Waiting::new(100);
        let (_client, server) = connection();
        let tickets: Vec<_> = (0..=MAX_PASSING).map(|_| waiting.enter(&server)).collect();
        let (last, first) = tickets.split_last().unwrap();
        assert!(first.iter().all(|ticket| ticket.may_pass("a")));
        assert!(!last.may_pass("a"));
        assert!(last.may_pass("b"));
        assert!(first[0].set(State::Queued));
        assert!(last.may_pass("a"));
    }

    #[test]
    fn the_end_waits_for_requests_to_other_sessions() {
        let waiting = Waiting::new(1);
        let (_client, server) = connection();
        let ticket = waiting.enter(&server);
        let now = Instant::now();
        // Does not get old during the test.
        let new = now + PATIENCE;
        let old = now.checked_sub(MIN_AGE).unwrap();
        for (state, since, expected) in [
            (State::New, old, true),
            (State::Silent, new, true),
            (State::Silent, old, false),
            (State::Reading, old, true),
            (State::Passing("a".to_owned()), old, true),
            (State::Queued, new, false),
        ] {
            assert!(ticket.set(state.clone()));
            waiting.lock().0[0].since = since;
            assert_eq!(waiting.is_busy(), expected, "{state:?}");
        }
        drop(ticket);
        assert!(!waiting.is_busy());
    }

    #[test]
    fn places_are_free_again() {
        let places = Places::new(1);
        let place = places.take().unwrap();
        assert!(places.take().is_none());
        assert!(places.wait(|| false).is_none());
        drop(place);
        assert!(places.wait(|| true).is_some());
        assert_eq!(places.used(), 0);
    }
}
