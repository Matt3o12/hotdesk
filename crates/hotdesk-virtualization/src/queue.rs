//! Keeps objects of the framework on the queue to which they belong.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    process::abort,
};

use dispatch2::{DispatchAutoReleaseFrequency, DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::{exception::catch, rc::autoreleasepool};

/// Objects that are only used on a serial queue, one after the other. They live until the process ends.
pub struct OnQueue<T: 'static> {
    queue: DispatchRetained<DispatchQueue>,
    /// Private, and only [`Self::run`] uses it.
    objects: T,
}

// SAFETY: Other threads can only share a reference to it, and with that, only `run` gets to the objects. It uses them on the
// serial queue, where they were also created. So never more than one thread uses them, and which thread runs the queue does
// not matter to the framework. They are never dropped, because `create` leaks them.
unsafe impl<T> Sync for OnQueue<T> {}

impl<T> OnQueue<T> {
    /// Calls `create` on a new queue, and waits for it.
    pub fn create<E: Send>(
        create: impl FnOnce(&DispatchQueue) -> Result<T, E> + Send,
    ) -> Result<&'static Self, E> {
        on_new_queue(|queue| {
            let objects = create(queue)?;
            let queue = queue.clone();
            Ok(&*Box::leak(Box::new(Self { queue, objects })))
        })
    }

    /// Lets the queue do something with the objects, and does not wait for it.
    pub fn run(&'static self, work: impl FnOnce(&T) + Send + 'static) {
        self.queue.exec_async(move || guard(|| work(&self.objects)));
    }
}

/// Calls `work` on a new serial queue, and waits for it. Without objects that stay, the queue is gone after that.
pub fn on_new_queue<R: Send>(work: impl FnOnce(&DispatchRetained<DispatchQueue>) -> R + Send) -> R {
    // This is about what the framework itself does on the queue, such as calling back. `None` stands for a serial queue.
    let frequency = DispatchAutoReleaseFrequency::WORK_ITEM;
    let attributes = DispatchQueueAttr::with_autorelease_frequency(None, frequency);
    let queue = DispatchQueue::new("hotdesk.vm", Some(&attributes));
    let mut result = None;
    queue.exec_sync(|| result = Some(guard(|| work(&queue))));
    let Some(result) = result else {
        unreachable!("the queue has waited for it");
    };
    result
}

/// Ends the process if the framework throws an exception, or after a panic. Neither must get into the code of the queue,
/// which knows nothing about them.
fn guard<R>(work: impl FnOnce() -> R) -> R {
    // The queue has a pool for each piece of work, but `exec_sync` uses the thread of the caller.
    let work = || autoreleasepool(|_| work());
    end_on_unwind(|| match catch(AssertUnwindSafe(work)) {
        Ok(result) => result,
        Err(exception) => {
            let reason = exception.map(|exception| format!("{exception:?}"));
            let reason = reason.unwrap_or_else(|| "no reason given".to_owned());
            eprintln!("Apple's framework has failed: {reason}");
            abort()
        }
    })
}

/// Ends the process after a panic. Everything that the framework calls needs this, because a panic must not get into its
/// code. The message of the panic has already been written.
pub fn end_on_unwind<R>(work: impl FnOnce() -> R) -> R {
    // Nobody sees what the panic could have left behind.
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| abort())
}
