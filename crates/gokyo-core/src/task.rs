//! Background execution for conversation requests.
//!
//! Tasks run on standard-library worker threads and report streaming updates
//! over a bounded channel. This is a lightweight thread boundary, not an async
//! runtime. Backpressure prevents a slow UI consumer from growing memory
//! without limit.

use std::sync::mpsc::{self, Receiver, RecvError, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::conversation::ConversationEngine;
use crate::model::{CancellationToken, ModelAdapter};
use crate::{CoreError, CoreRequest, CoreResponse};

/// Maximum number of pending conversation updates retained for a consumer.
const UPDATE_CHANNEL_CAPACITY: usize = 16;

/// An update produced by a running conversation task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationUpdate {
    /// A validated fragment of generated text.
    Delta(String),
    /// The final result, including a model or validation error.
    Finished(Result<CoreResponse, CoreError>),
}

/// A background conversation with streaming updates and cooperative cancel.
pub struct ConversationTask {
    updates: Receiver<ConversationUpdate>,
    cancellation: CancellationToken,
    worker: Option<JoinHandle<()>>,
}

impl ConversationTask {
    /// Starts a conversation on a dedicated standard-library worker thread.
    pub fn spawn<M>(model: M, request: CoreRequest) -> Self
    where
        M: ModelAdapter + 'static,
    {
        let (sender, updates) = mpsc::sync_channel(UPDATE_CHANNEL_CAPACITY);
        let cancellation = CancellationToken::new();
        let worker_cancellation = cancellation.clone();

        let worker = thread::spawn(move || {
            let engine = ConversationEngine::new(model);
            let result = engine.process_stream(&request, &worker_cancellation, |delta| {
                let mut update = ConversationUpdate::Delta(delta.to_owned());

                loop {
                    if worker_cancellation.is_cancelled() {
                        break;
                    }

                    match sender.try_send(update) {
                        Ok(()) => break,
                        Err(TrySendError::Full(returned_update)) => {
                            update = returned_update;
                            // Avoid both unbounded buffering and a busy-spin while
                            // the UI catches up with the model's output.
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            worker_cancellation.cancel();
                            break;
                        }
                    }
                }
            });

            // join drains pending updates before waiting for this worker, so
            // this terminal event can always make progress with a bounded queue.
            let _ = sender.send(ConversationUpdate::Finished(result));
        });

        Self {
            updates,
            cancellation,
            worker: Some(worker),
        }
    }

    /// Requests cooperative cancellation of the running task.
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    /// Waits for the next streaming update.
    pub fn recv(&self) -> Result<ConversationUpdate, RecvError> {
        self.updates.recv()
    }

    /// Checks for a streaming update without blocking.
    pub fn try_recv(&self) -> Result<ConversationUpdate, TryRecvError> {
        self.updates.try_recv()
    }

    /// Drains remaining updates and joins the worker thread.
    ///
    /// Draining is required because the update queue is bounded: a worker may
    /// be waiting to publish its terminal event while the queue is full.
    pub fn join(mut self) -> thread::Result<()> {
        while self.updates.recv().is_ok() {}

        match self.worker.take() {
            Some(worker) => worker.join(),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModelEvent;
    use crate::RequestId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    struct IncrementalModel;

    impl ModelAdapter for IncrementalModel {
        fn id(&self) -> &'static str {
            "incremental-test-model"
        }

        fn generate(&self, _request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            unreachable!("this test exercises the streaming path")
        }

        fn generate_stream(
            &self,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), CoreError> {
            for part in ["Hello", " from", " Gokyo"] {
                if cancellation.is_cancelled() {
                    return Err(CoreError::Cancelled);
                }
                emit(ModelEvent::TextDelta {
                    request_id: request.id.clone(),
                    text: part.to_owned(),
                })?;
            }

            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
        }
    }

    struct FloodModel {
        emitted: Arc<AtomicUsize>,
    }

    impl ModelAdapter for FloodModel {
        fn id(&self) -> &'static str {
            "flood-test-model"
        }

        fn generate(&self, _request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            unreachable!("this test exercises the streaming path")
        }

        fn generate_stream(
            &self,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), CoreError> {
            for _ in 0..10_000 {
                if cancellation.is_cancelled() {
                    return Err(CoreError::Cancelled);
                }

                self.emitted.fetch_add(1, Ordering::SeqCst);
                emit(ModelEvent::TextDelta {
                    request_id: request.id.clone(),
                    text: "x".to_owned(),
                })?;
            }

            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
        }
    }

    fn request() -> CoreRequest {
        CoreRequest {
            id: RequestId::new("task-001").expect("valid request id"),
            input: "Say hello".to_owned(),
        }
    }

    #[test]
    fn streams_deltas_from_a_background_worker() {
        let task = ConversationTask::spawn(IncrementalModel, request());
        let mut output = String::new();

        loop {
            match task.recv().expect("worker channel remains open") {
                ConversationUpdate::Delta(delta) => output.push_str(&delta),
                ConversationUpdate::Finished(result) => {
                    let response = result.expect("conversation succeeds");
                    assert_eq!(response.output, "Hello from Gokyo");
                    break;
                }
            }
        }

        assert_eq!(output, "Hello from Gokyo");
        task.join().expect("worker must not panic");
    }

    #[test]
    fn cancellation_token_is_shared_with_the_task() {
        let task = ConversationTask::spawn(IncrementalModel, request());
        task.cancel();

        assert!(task.is_cancelled());
        task.join().expect("worker must not panic");
    }

    #[test]
    fn bounded_queue_applies_backpressure_and_cancellation_unblocks_worker() {
        let emitted = Arc::new(AtomicUsize::new(0));
        let task = ConversationTask::spawn(
            FloodModel {
                emitted: Arc::clone(&emitted),
            },
            request(),
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while emitted.load(Ordering::SeqCst) < UPDATE_CHANNEL_CAPACITY + 1
            && Instant::now() < deadline
        {
            thread::yield_now();
        }

        assert_eq!(
            emitted.load(Ordering::SeqCst),
            UPDATE_CHANNEL_CAPACITY + 1,
            "the producer should stop at the bounded queue capacity"
        );

        task.cancel();
        task.join()
            .expect("cancelled worker must finish after draining");
        assert_eq!(emitted.load(Ordering::SeqCst), UPDATE_CHANNEL_CAPACITY + 1);
    }

    #[test]
    fn task_reports_invalid_input_as_a_finished_error() {
        let mut invalid = request();
        invalid.input = "  ".to_owned();
        let task = ConversationTask::spawn(IncrementalModel, invalid);

        assert_eq!(
            task.recv().expect("finished update"),
            ConversationUpdate::Finished(Err(CoreError::EmptyInput))
        );
        task.join().expect("worker must not panic");
    }
}
