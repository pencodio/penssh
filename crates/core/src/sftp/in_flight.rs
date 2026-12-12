//! Requests kept in flight together on one SFTP session, so their round trips overlap instead of
//! following each other: walks, listings and the folder steps of a transfer send up to
//! [`REMOTE_REQUESTS`] at a time.

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

/// The most requests a walk, a listing or a folder step keeps in flight on one session.
pub const REMOTE_REQUESTS: usize = 16;

/// Work run together, at most a fixed number at a time. Only the inputs of work that has not
/// started wait (in the order they were added); each piece of work is made from its input when a
/// place is free, and given back as soon as it ends.
pub struct InFlight<Input, Work, Start>
where
    Work: Future,
    Start: FnMut(Input) -> Work,
{
    limit: usize,
    start: Start,
    waiting: VecDeque<Input>,
    running: Vec<Pin<Box<Work>>>,
}

impl<Input, Work, Start> InFlight<Input, Work, Start>
where
    Work: Future,
    Start: FnMut(Input) -> Work,
{
    /// An empty set.
    ///
    /// @param limit the most pieces running at once (at least one).
    /// @param start makes the work of an input.
    /// @return the set.
    pub fn new(limit: usize, start: Start) -> InFlight<Input, Work, Start> {
        InFlight {
            limit: limit.max(1),
            start,
            waiting: VecDeque::new(),
            running: Vec::new(),
        }
    }

    /// Adds the input of a piece of work; the work starts when a place is free.
    ///
    /// @param input the input.
    pub fn push(&mut self, input: Input) {
        self.waiting.push_back(input);
    }

    /// Waits for the next piece of work to end.
    ///
    /// @return its output, or None when nothing is running or waiting.
    pub async fn next(&mut self) -> Option<Work::Output> {
        poll_fn(|context| {
            while self.running.len() < self.limit
                && let Some(input) = self.waiting.pop_front()
            {
                let work = (self.start)(input);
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

/// Runs a piece of work for each input, at most `limit` at a time; each piece is made from its
/// input just before it starts.
///
/// @param inputs the inputs, in order.
/// @param limit the most pieces running at once.
/// @param start makes the work of an input.
/// @return the outputs in the order of the inputs.
pub async fn all_in_order<Input, Work, Start>(
    inputs: Vec<Input>,
    limit: usize,
    mut start: Start,
) -> Vec<Work::Output>
where
    Work: Future,
    Start: FnMut(Input) -> Work,
{
    let count = inputs.len();
    let mut in_flight = InFlight::new(limit, |(index, input): (usize, Input)| {
        numbered(index, start(input))
    });
    for numbered_input in inputs.into_iter().enumerate() {
        in_flight.push(numbered_input);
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
            // Work made but not ended: the work is made only when a place is free.
            let made = Cell::new(0_usize);
            let most_made = Cell::new(0_usize);
            let work = |index: usize| {
                let running = &running;
                let most = &most;
                let made = &made;
                let most_made = &most_made;
                made.set(made.get() + 1);
                most_made.set(most_made.get().max(made.get()));
                async move {
                    running.set(running.get() + 1);
                    most.set(most.get().max(running.get()));
                    // Later work ends first.
                    give_way(40 - index).await;
                    running.set(running.get() - 1);
                    made.set(made.get() - 1);
                    index * 10
                }
            };
            let outputs = all_in_order((0..40).collect(), 6, work).await;
            assert_eq!(outputs, (0..40).map(|index| index * 10).collect::<Vec<_>>());
            assert_eq!(most.get(), 6, "six at a time, never more");
            assert!(most_made.get() <= 7, "made {} ahead", most_made.get());
        });
    }

    #[test]
    fn work_added_while_running_starts_and_ends() {
        runtime().block_on(async {
            let mut in_flight = InFlight::new(2, give_way);
            in_flight.push(3);
            let mut ended = 0;
            while in_flight.next().await.is_some() {
                ended += 1;
                if ended < 5 {
                    in_flight.push(ended);
                }
            }
            assert_eq!(ended, 5);
            assert!(in_flight.next().await.is_none());
        });
    }
}
