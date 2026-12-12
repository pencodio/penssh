//! Requests kept in flight together on one SFTP session, so their round trips overlap instead of
//! following each other: walks, listings and the folder steps of a transfer send up to
//! [`REMOTE_REQUESTS`] at a time.

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

/// The most requests a walk, a listing or a folder step keeps in flight on one session.
pub const REMOTE_REQUESTS: usize = 16;

/// Work run together, at most a fixed number at a time; the rest waits its turn in the order
/// it was added. Each finished piece is given back as soon as it ends.
pub struct InFlight<Work: Future> {
    limit: usize,
    waiting: VecDeque<Work>,
    running: Vec<Pin<Box<Work>>>,
}

impl<Work: Future> InFlight<Work> {
    /// An empty set.
    ///
    /// @param limit the most pieces running at once (at least one).
    /// @return the set.
    pub fn new(limit: usize) -> InFlight<Work> {
        InFlight {
            limit: limit.max(1),
            waiting: VecDeque::new(),
            running: Vec::new(),
        }
    }

    /// Adds a piece of work; it starts when a place is free.
    ///
    /// @param work the work.
    pub fn push(&mut self, work: Work) {
        self.waiting.push_back(work);
    }

    /// Waits for the next piece of work to end.
    ///
    /// @return its output, or None when nothing is running or waiting.
    pub async fn next(&mut self) -> Option<Work::Output> {
        poll_fn(|context| {
            while self.running.len() < self.limit
                && let Some(work) = self.waiting.pop_front()
            {
                self.running.push(Box::pin(work));
            }
            if self.running.is_empty() {
                return Poll::Ready(None);
            }
            let mut finished = None;
            for (index, work) in self.running.iter_mut().enumerate() {
                if let Poll::Ready(output) = work.as_mut().poll(context) {
                    finished = Some((index, output));
                    break;
                }
            }
            match finished {
                Some((index, output)) => {
                    // `remove` keeps the others in the order they were added.
                    drop(self.running.remove(index));
                    Poll::Ready(Some(output))
                }
                None => Poll::Pending,
            }
        })
        .await
    }
}

/// Runs all the work, at most `limit` pieces at a time.
///
/// @param works the work, in order.
/// @param limit the most pieces running at once.
/// @return the outputs in the order of the work.
pub async fn all_in_order<Work: Future>(
    works: impl IntoIterator<Item = Work>,
    limit: usize,
) -> Vec<Work::Output> {
    let mut in_flight = InFlight::new(limit);
    let mut count = 0;
    for (index, work) in works.into_iter().enumerate() {
        in_flight.push(numbered(index, work));
        count += 1;
    }
    let mut outputs: Vec<Option<Work::Output>> = (0..count).map(|_| None).collect();
    while let Some((index, output)) = in_flight.next().await {
        if let Some(slot) = outputs.get_mut(index) {
            *slot = Some(output);
        }
    }
    outputs.into_iter().flatten().collect()
}

/// Runs one piece of work and gives its place in the order with its output.
///
/// @param index its place.
/// @param work the work.
/// @return (place, output).
async fn numbered<Work: Future>(index: usize, work: Work) -> (usize, Work::Output) {
    (index, work.await)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{InFlight, all_in_order};

    /// Gives way to the other work a number of times, then ends.
    ///
    /// @param turns how often it gives way.
    async fn give_way(turns: usize) {
        for _ in 0..turns {
            tokio::task::yield_now().await;
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn outputs_keep_the_order_of_the_work_and_the_limit_holds() {
        runtime().block_on(async {
            let running = Cell::new(0_usize);
            let most = Cell::new(0_usize);
            let work = |index: usize| {
                let running = &running;
                let most = &most;
                async move {
                    running.set(running.get() + 1);
                    most.set(most.get().max(running.get()));
                    // Later work ends first.
                    give_way(40 - index).await;
                    running.set(running.get() - 1);
                    index * 10
                }
            };
            let outputs = all_in_order((0..40).map(work), 6).await;
            assert_eq!(outputs, (0..40).map(|index| index * 10).collect::<Vec<_>>());
            assert_eq!(most.get(), 6, "six at a time, never more");
        });
    }

    #[test]
    fn work_added_while_running_starts_and_ends() {
        runtime().block_on(async {
            let mut in_flight = InFlight::new(2);
            in_flight.push(give_way(3));
            let mut ended = 0;
            while in_flight.next().await.is_some() {
                ended += 1;
                if ended < 5 {
                    in_flight.push(give_way(ended));
                }
            }
            assert_eq!(ended, 5);
            assert!(in_flight.next().await.is_none());
        });
    }
}
