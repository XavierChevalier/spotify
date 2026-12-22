use std::future::Future;

use sillon_application::ports::PortError;
use tokio::task::JoinSet;

use crate::error::CallError;

/// Runs `task` over `items`, at most `limit` at a time, and stops at the first failure. Results
/// come in no particular order.
pub(crate) async fn run_bounded<I, T, F>(
    items: Vec<I>,
    limit: usize,
    task: impl Fn(I) -> F,
) -> Result<Vec<T>, CallError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, CallError>> + Send + 'static,
{
    let mut results = Vec::with_capacity(items.len());
    let mut waiting = items.into_iter();
    let mut running: JoinSet<_> = waiting.by_ref().take(limit).map(&task).collect();
    while let Some(result) = running.join_next().await {
        let result = result.map_err(|_| PortError::Protocol("request aborted".into()))?;
        results.push(result?);
        if let Some(item) = waiting.next() {
            running.spawn(task(item));
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
    }

    #[test]
    fn everything_runs_and_never_more_than_the_limit_at_once() {
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let mut results = block_on(run_bounded((0..20).collect(), 3, |n| {
            let (running, most) = (Arc::clone(&running), Arc::clone(&most));
            async move {
                most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(n)
            }
        }))
        .unwrap();
        results.sort_unstable();
        assert_eq!(results, (0..20).collect::<Vec<_>>());
        assert_eq!(most.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_first_failure_stops_the_rest() {
        let started = Arc::new(AtomicUsize::new(0));
        let result = block_on(run_bounded((0..20).collect(), 2, |n| {
            let started = Arc::clone(&started);
            async move {
                started.fetch_add(1, Ordering::SeqCst);
                if n == 1 { Err(PortError::Offline.into()) } else { Ok(n) }
            }
        }));
        assert_eq!(result, Err(PortError::Offline.into()));
        assert!(started.load(Ordering::SeqCst) < 20);
    }
}
