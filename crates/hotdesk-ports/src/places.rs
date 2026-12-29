//! Places for connections. There is a limit for their number, for all ports of a session together.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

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
