//! Lets a background loop sleep until a signal changes instead of polling it.
//!
//! A `loop { sleep(250 ms); if *signal.read() != seen { .. } }` wakes the UI thread four
//! times a second for as long as the app is open, whether or not anything happens. A
//! [`SignalWatch`] subscribes the loop to the signals it reads and wakes it only when one
//! of them is written.

use dioxus::core::{ReactiveContext, current_scope_id};
use std::sync::Arc;
use tokio::sync::Notify;

/// Create one per loop, outside of it: its subscription lives as long as the scope.
pub struct SignalWatch {
    context: ReactiveContext,
    changed: Arc<Notify>,
}

impl SignalWatch {
    /// Must be called inside a component, hook or a task spawned from one.
    #[track_caller]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let changed = Arc::new(Notify::new());
        let notify = changed.clone();
        let context = ReactiveContext::new_with_callback(
            move || notify.notify_one(),
            current_scope_id(),
            std::panic::Location::caller(),
        );
        Self { context, changed }
    }

    /// Runs `read` and subscribes to every signal it `read()`s (not `peek()`s),
    /// replacing the previous subscription.
    pub fn track<T>(&self, read: impl FnOnce() -> T) -> T {
        self.context.reset_and_run_in(read)
    }

    /// Resolves once a tracked signal was written since the last call. A write between
    /// `track` and `changed` is not lost.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    /// Resolves as soon as `ready` holds (immediately if it already does). `ready` is
    /// evaluated again only when a signal it reads was written.
    pub async fn until(&self, mut ready: impl FnMut() -> bool) {
        while !self.track(&mut ready) {
            self.changed().await;
        }
        self.context.clear_subscribers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Duration;

    #[derive(Clone, Default)]
    struct Probe {
        value: Rc<RefCell<Option<Signal<u32>>>>,
        checks: Rc<Cell<u32>>,
        woken: Rc<Cell<bool>>,
    }

    /// Waits for `value >= 2`, counting how often the condition is looked at.
    #[component]
    fn Waiter() -> Element {
        let probe = use_context::<Probe>();
        let value = use_signal(|| 0u32);
        *probe.value.borrow_mut() = Some(value);
        use_future(move || {
            let probe = probe.clone();
            async move {
                let watch = SignalWatch::new();
                watch
                    .until(|| {
                        probe.checks.set(probe.checks.get() + 1);
                        *value.read() >= 2
                    })
                    .await;
                probe.woken.set(true);
            }
        });
        rsx! {}
    }

    /// Drives the app until it has been quiet for a moment.
    async fn settle(dom: &mut VirtualDom) {
        while tokio::time::timeout(Duration::from_millis(30), dom.wait_for_work())
            .await
            .is_ok()
        {
            dom.render_immediate(&mut dioxus::core::NoOpMutations);
        }
    }

    #[test]
    fn wakes_only_when_the_signal_is_written() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let probe = Probe::default();
            let mut dom = VirtualDom::new(Waiter);
            dom.insert_any_root_context(Box::new(probe.clone()));
            dom.rebuild_in_place();
            settle(&mut dom).await;
            assert_eq!(probe.checks.get(), 1, "checked once, then asleep");

            let mut value = probe.value.borrow().unwrap();
            dom.in_scope(ScopeId::ROOT, || value.set(1));
            settle(&mut dom).await;
            assert_eq!(probe.checks.get(), 2);
            assert!(!probe.woken.get());

            dom.in_scope(ScopeId::ROOT, || value.set(2));
            settle(&mut dom).await;
            assert!(probe.woken.get());
            // Unsubscribed afterwards: further writes are not even looked at.
            dom.in_scope(ScopeId::ROOT, || value.set(3));
            settle(&mut dom).await;
            assert_eq!(probe.checks.get(), 3);
        });
    }
}
