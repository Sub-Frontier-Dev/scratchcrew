//! The rebuild of the code index after a merge, as a task beside the loop of `scratchcrew run`. This
//! module owns the rule that the loop never waits for a rebuild: it asks for one, starts it, and
//! looks in each round whether it ended.

use std::future::Future;

use tokio::task::{JoinError, JoinHandle};

/// At most one rebuild at a time. A rebuild that is asked for while one runs starts when that one ended.
pub(super) struct Refresh<T> {
    due: bool,
    running: Option<JoinHandle<T>>,
}

impl<T> Default for Refresh<T> {
    fn default() -> Refresh<T> {
        Refresh { due: false, running: None }
    }
}

impl<T: Send + 'static> Refresh<T> {
    pub(super) fn ask(&mut self) {
        self.due = true;
    }

    /// True while a rebuild runs or waits for its start, so that a run does not end before its result is recorded.
    pub(super) fn busy(&self) -> bool {
        self.due || self.running.is_some()
    }

    /// Starts the rebuild that was asked for, unless one runs. `rebuild` is only called for a start.
    pub(super) fn start<F: Future<Output = T> + Send + 'static>(&mut self, rebuild: impl FnOnce() -> F) {
        if self.due && self.running.is_none() {
            self.due = false;
            self.running = Some(tokio::spawn(rebuild()));
        }
    }

    /// The result of a rebuild that ended, and None while it runs or when none was started. It never waits for a rebuild.
    pub(super) async fn ended(&mut self) -> Option<Result<T, JoinError>> {
        if !self.running.as_ref().is_some_and(JoinHandle::is_finished) {
            return None;
        }
        Some(self.running.take()?.await)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    /// A rebuild that ends when the test lets it, and counts its starts.
    fn held(starts: &Arc<AtomicUsize>, gate: &Arc<tokio::sync::Notify>) -> impl FnOnce() -> std::pin::Pin<Box<dyn Future<Output = usize> + Send>> + use<> {
        let (starts, gate) = (starts.clone(), gate.clone());
        move || {
            Box::pin(async move {
                let number = starts.fetch_add(1, Ordering::SeqCst) + 1;
                gate.notified().await;
                number
            })
        }
    }

    async fn result_of(refresh: &mut Refresh<usize>) -> usize {
        for _ in 0..500 {
            if let Some(ended) = refresh.ended().await {
                return ended.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the rebuild did not end");
    }

    #[tokio::test]
    async fn the_loop_never_waits_for_a_rebuild_and_gets_its_result_when_it_ended() {
        let (starts, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(tokio::sync::Notify::new()));
        let mut refresh = Refresh::default();
        assert!(!refresh.busy());
        refresh.start(held(&starts, &gate));
        assert_eq!(starts.load(Ordering::SeqCst), 0, "no rebuild without a merge that asks for one");
        refresh.ask();
        assert!(refresh.busy(), "a rebuild that waits for its start keeps the run open");
        refresh.start(held(&starts, &gate));
        // The rebuild runs and does not end by itself. Each look comes back at once, as a round of the loop needs it.
        for _ in 0..3 {
            let look = tokio::time::timeout(Duration::from_millis(200), refresh.ended()).await.expect("a look at a rebuild that runs does not wait");
            assert!(look.is_none() && refresh.busy());
        }
        gate.notify_one();
        assert_eq!(result_of(&mut refresh).await, 1);
        assert!(!refresh.busy() && refresh.ended().await.is_none(), "a result is given once");
    }

    #[tokio::test]
    async fn a_merge_during_a_rebuild_gives_one_more_rebuild_after_it_and_not_two_at_once() {
        let (starts, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(tokio::sync::Notify::new()));
        let mut refresh = Refresh::default();
        refresh.ask();
        refresh.start(held(&starts, &gate));
        // Two merges while the first rebuild runs.
        for _ in 0..2 {
            refresh.ask();
            refresh.start(held(&starts, &gate));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(starts.load(Ordering::SeqCst), 1, "one rebuild at a time");
        gate.notify_one();
        assert_eq!(result_of(&mut refresh).await, 1);
        assert!(refresh.busy(), "the rebuild that the merges asked for is still owed");
        refresh.start(held(&starts, &gate));
        gate.notify_one();
        assert_eq!(result_of(&mut refresh).await, 2);
        assert!(!refresh.busy());
        refresh.start(held(&starts, &gate));
        assert_eq!(starts.load(Ordering::SeqCst), 2, "two merges during one rebuild give one more rebuild");
    }

    #[tokio::test]
    async fn a_rebuild_that_stops_by_a_fault_is_an_error_and_the_next_one_can_start() {
        let mut refresh: Refresh<usize> = Refresh::default();
        refresh.ask();
        refresh.start(|| async { panic!("a fault in the rebuild") });
        let mut ended = None;
        for _ in 0..500 {
            ended = refresh.ended().await;
            if ended.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(ended.expect("the rebuild ended").is_err());
        refresh.ask();
        refresh.start(|| async { 7 });
        assert_eq!(result_of(&mut refresh).await, 7);
    }
}
