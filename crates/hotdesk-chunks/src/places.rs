use std::sync::mpsc::{Receiver, Sender, channel};

/// Limits how many connections there are at once.
pub struct Places {
    free: Receiver<()>,
    give_back: Sender<()>,
}

/// Is free again when it is dropped, also after a panic.
pub struct Place(Sender<()>);

impl Places {
    pub fn new(number: usize) -> Self {
        let (give_back, free) = channel();
        for _ in 0..number {
            let _ = give_back.send(());
        }
        Self { free, give_back }
    }

    /// Waits for a free one.
    pub fn take(&self) -> Place {
        // Never fails, because we always have a sender.
        let _ = self.free.recv();
        Place(self.give_back.clone())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::catch_unwind,
        thread::{sleep, spawn},
        time::Duration,
    };

    #[test]
    fn a_place_is_free_again_after_a_panic() {
        let places = Places::new(1);
        let first = places.take();
        let second = spawn(move || drop(places.take()));
        sleep(Duration::from_millis(50));
        assert!(!second.is_finished());
        let result = catch_unwind(move || {
            let _first = first;
            panic!("expected by this test");
        });
        assert!(result.is_err());
        second.join().unwrap();
    }
}
