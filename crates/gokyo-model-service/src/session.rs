//! Bounded generation sessions for application and FFI callers.
//!
//! The queue stores at most the configured number of deltas. One extra slot is
//! reserved for the terminal update, so a slow consumer cannot block reporting.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvError, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use gokyo_core::model::{CancellationToken, ModelEvent};
use gokyo_core::runtime::{LocalModelRuntime, RuntimeError};
use gokyo_core::{validate_request, CoreError, CoreRequest, RequestId};

/// Maximum number of queued text deltas accepted by a generation task.
pub const MAX_QUEUED_DELTAS: usize = 4096;
/// Maximum UTF-8 bytes accepted in one delta.
pub const MAX_DELTA_BYTES: usize = 65_536;
/// Maximum UTF-8 bytes retained in a task's pending delta queue.
pub const MAX_QUEUED_BYTES: usize = 1_048_576;

/// A validated update delivered to the application layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationUpdate {
    /// A text fragment. Sequence numbers start at zero for each task.
    Delta {
        request_id: RequestId,
        sequence: u64,
        text: String,
    },
    /// The one terminal result for this task.
    Finished {
        request_id: RequestId,
        result: Result<(), GenerationError>,
    },
}

/// Why a generation task did not complete successfully.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationError {
    Runtime(RuntimeError),
    Protocol(CoreError),
    EventQueueFull,
    DeltaTooLarge,
    ConsumerDisconnected,
    MissingCompletion,
    Cancelled,
}

/// Invalid configuration for a generation session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionConfigError {
    EmptyModelId,
    InvalidQueueCapacity,
}

/// Failure to start a generation worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStartError {
    InvalidRequest(CoreError),
    WorkerSpawn(String),
}

/// A reusable handle to a loaded model runtime and its selected model ID.
pub struct GenerationSession<R> {
    runtime: Arc<R>,
    model_id: String,
    queue_capacity: usize,
}

impl<R: LocalModelRuntime + 'static> GenerationSession<R> {
    /// Creates a session. The model must already be loaded in runtime.
    pub fn new(
        runtime: Arc<R>,
        model_id: impl Into<String>,
        queue_capacity: usize,
    ) -> Result<Self, SessionConfigError> {
        let model_id = model_id.into();
        if model_id.trim().is_empty() {
            return Err(SessionConfigError::EmptyModelId);
        }
        if queue_capacity == 0 || queue_capacity > MAX_QUEUED_DELTAS {
            return Err(SessionConfigError::InvalidQueueCapacity);
        }
        Ok(Self {
            runtime,
            model_id,
            queue_capacity,
        })
    }

    /// Starts one generation on a dedicated worker thread.
    ///
    /// The bounded queue stores at most queue_capacity deltas. A separate
    /// reserved slot guarantees room for exactly one terminal update.
    pub fn start(&self, request: CoreRequest) -> Result<GenerationTask, SessionStartError> {
        validate_request(&request).map_err(SessionStartError::InvalidRequest)?;

        let (sender, receiver) = mpsc::sync_channel(self.queue_capacity + 1);
        let queued_deltas = Arc::new(AtomicUsize::new(0));
        let worker_queued_deltas = Arc::clone(&queued_deltas);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let worker_queued_bytes = Arc::clone(&queued_bytes);
        let cancellation = CancellationToken::new();
        let worker_cancellation = cancellation.clone();
        let runtime = Arc::clone(&self.runtime);
        let model_id = self.model_id.clone();
        let request_id = request.id.clone();
        let capacity = self.queue_capacity;

        let worker = thread::Builder::new()
            .name("gokyo-generation-task".to_owned())
            .spawn(move || {
                let mut sequence = 0_u64;
                let mut completed = false;
                let mut protocol_error = None;
                let mut queue_full = false;
                let mut delta_too_large = false;
                let mut consumer_disconnected = false;

                let runtime_result = runtime.generate_stream(
                    &model_id,
                    &request,
                    &worker_cancellation,
                    &mut |event| {
                        if completed {
                            protocol_error = Some(CoreError::StreamAlreadyCompleted);
                            return Err(CoreError::StreamAlreadyCompleted);
                        }

                        match event {
                            ModelEvent::TextDelta {
                                request_id: event_id,
                                text,
                            } => {
                                if event_id != request_id {
                                    protocol_error = Some(CoreError::StreamRequestMismatch);
                                    return Err(CoreError::StreamRequestMismatch);
                                }

                                let delta_bytes = text.len();
                                if delta_bytes > MAX_DELTA_BYTES {
                                    delta_too_large = true;
                                    worker_cancellation.cancel();
                                    return Err(CoreError::Cancelled);
                                }

                                let mut queued_bytes_now =
                                    worker_queued_bytes.load(Ordering::Acquire);
                                loop {
                                    let next = queued_bytes_now.saturating_add(delta_bytes);
                                    if next > MAX_QUEUED_BYTES {
                                        queue_full = true;
                                        worker_cancellation.cancel();
                                        return Err(CoreError::Cancelled);
                                    }
                                    match worker_queued_bytes.compare_exchange_weak(
                                        queued_bytes_now,
                                        next,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    ) {
                                        Ok(_) => break,
                                        Err(actual) => queued_bytes_now = actual,
                                    }
                                }

                                let mut queued = worker_queued_deltas.load(Ordering::Acquire);
                                loop {
                                    if queued >= capacity {
                                        worker_queued_bytes
                                            .fetch_sub(delta_bytes, Ordering::AcqRel);
                                        queue_full = true;
                                        worker_cancellation.cancel();
                                        return Err(CoreError::Cancelled);
                                    }
                                    match worker_queued_deltas.compare_exchange_weak(
                                        queued,
                                        queued + 1,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    ) {
                                        Ok(_) => break,
                                        Err(actual) => queued = actual,
                                    }
                                }

                                let update = GenerationUpdate::Delta {
                                    request_id: request_id.clone(),
                                    sequence,
                                    text,
                                };
                                match sender.try_send(update) {
                                    Ok(()) => {
                                        sequence = sequence.saturating_add(1);
                                        Ok(())
                                    }
                                    Err(TrySendError::Disconnected(_)) => {
                                        worker_queued_deltas.fetch_sub(1, Ordering::AcqRel);
                                        worker_queued_bytes
                                            .fetch_sub(delta_bytes, Ordering::AcqRel);
                                        consumer_disconnected = true;
                                        worker_cancellation.cancel();
                                        Err(CoreError::Cancelled)
                                    }
                                    Err(TrySendError::Full(_)) => {
                                        // The reserved terminal slot makes this unreachable
                                        // unless the channel invariant is changed incorrectly.
                                        worker_queued_deltas.fetch_sub(1, Ordering::AcqRel);
                                        worker_queued_bytes
                                            .fetch_sub(delta_bytes, Ordering::AcqRel);
                                        queue_full = true;
                                        worker_cancellation.cancel();
                                        Err(CoreError::Cancelled)
                                    }
                                }
                            }
                            ModelEvent::Completed {
                                request_id: event_id,
                            } => {
                                if event_id != request_id {
                                    protocol_error = Some(CoreError::StreamRequestMismatch);
                                    return Err(CoreError::StreamRequestMismatch);
                                }
                                completed = true;
                                Ok(())
                            }
                        }
                    },
                );

                let result = if let Some(error) = protocol_error {
                    Err(GenerationError::Protocol(error))
                } else if queue_full {
                    Err(GenerationError::EventQueueFull)
                } else if delta_too_large {
                    Err(GenerationError::DeltaTooLarge)
                } else if consumer_disconnected {
                    Err(GenerationError::ConsumerDisconnected)
                } else {
                    match runtime_result {
                        Err(RuntimeError::Cancelled) => Err(GenerationError::Cancelled),
                        Err(error) => Err(GenerationError::Runtime(error)),
                        Ok(()) if !completed => Err(GenerationError::MissingCompletion),
                        Ok(()) => Ok(()),
                    }
                };

                // At most capacity deltas can be queued, and the channel has
                // capacity + 1 slots. This terminal send therefore cannot block.
                let _ = sender.send(GenerationUpdate::Finished { request_id, result });
            })
            .map_err(|error| SessionStartError::WorkerSpawn(error.to_string()))?;

        Ok(GenerationTask {
            receiver: Mutex::new(receiver),
            cancellation,
            queued_deltas,
            queued_bytes,
            worker: Mutex::new(Some(worker)),
        })
    }
}

/// A running generation with bounded streaming updates and cooperative cancel.
pub struct GenerationTask {
    receiver: Mutex<Receiver<GenerationUpdate>>,
    cancellation: CancellationToken,
    queued_deltas: Arc<AtomicUsize>,
    queued_bytes: Arc<AtomicUsize>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl GenerationTask {
    /// Requests cooperative cancellation.
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    /// Waits for the next update.
    pub fn recv(&self) -> Result<GenerationUpdate, RecvError> {
        let update = self.receiver.lock().expect("task receiver lock").recv()?;
        self.account_for_received_delta(&update);
        Ok(update)
    }

    /// Checks for an update without blocking.
    pub fn try_recv(&self) -> Result<GenerationUpdate, TryRecvError> {
        let update = self
            .receiver
            .lock()
            .expect("task receiver lock")
            .try_recv()?;
        self.account_for_received_delta(&update);
        Ok(update)
    }

    fn account_for_received_delta(&self, update: &GenerationUpdate) {
        if let GenerationUpdate::Delta { text, .. } = update {
            self.queued_deltas.fetch_sub(1, Ordering::AcqRel);
            self.queued_bytes.fetch_sub(text.len(), Ordering::AcqRel);
        }
    }

    /// Joins the worker and reports whether it panicked.
    pub fn join(&self) -> thread::Result<()> {
        match self.worker.lock().expect("task worker lock").take() {
            Some(worker) => worker.join(),
            None => Ok(()),
        }
    }
}

impl Drop for GenerationTask {
    fn drop(&mut self) {
        // Dropping the receiver causes the worker's next send to cancel.
        self.cancellation.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model_manager::{ModelFormat, ModelSpec, VerifiedArtifact};
    use gokyo_core::runtime::{RuntimeCapabilities, RuntimeLoadOptions};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    struct TestRuntime {
        events: Mutex<Vec<ModelEvent>>,
        second_emit_attempted: Option<Arc<AtomicBool>>,
    }

    impl LocalModelRuntime for TestRuntime {
        fn id(&self) -> &'static str {
            "session-test-runtime"
        }

        fn capabilities(&self) -> RuntimeCapabilities {
            RuntimeCapabilities {
                supported_formats: vec![ModelFormat::Gguf],
                streaming: true,
                cooperative_cancellation: true,
                gpu_acceleration: false,
            }
        }

        fn load(
            &self,
            _spec: &ModelSpec,
            _artifact: VerifiedArtifact,
            _options: &RuntimeLoadOptions,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn unload(&self, _model_id: &str) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn generate_stream(
            &self,
            _model_id: &str,
            _request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), RuntimeError> {
            let events = self.events.lock().expect("events lock").clone();
            for (index, event) in events.into_iter().enumerate() {
                if cancellation.is_cancelled() {
                    return Err(RuntimeError::Cancelled);
                }
                let result = emit(event);
                if index == 1 {
                    if let Some(attempted) = &self.second_emit_attempted {
                        attempted.store(true, Ordering::Release);
                    }
                }
                result.map_err(|error| {
                    if error == CoreError::Cancelled {
                        RuntimeError::Cancelled
                    } else {
                        RuntimeError::InferenceFailed(format!("{error:?}"))
                    }
                })?;
            }
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            Ok(())
        }
    }

    fn request() -> CoreRequest {
        CoreRequest {
            id: RequestId::new("session-test-1").expect("valid request ID"),
            input: "hello".to_owned(),
        }
    }

    fn delta(text: &str) -> ModelEvent {
        ModelEvent::TextDelta {
            request_id: request().id,
            text: text.to_owned(),
        }
    }

    fn completed() -> ModelEvent {
        ModelEvent::Completed {
            request_id: request().id,
        }
    }

    fn session(events: Vec<ModelEvent>, capacity: usize) -> GenerationSession<TestRuntime> {
        GenerationSession::new(
            Arc::new(TestRuntime {
                events: Mutex::new(events),
                second_emit_attempted: None,
            }),
            "test-model",
            capacity,
        )
        .expect("valid session")
    }

    #[test]
    fn streams_ordered_deltas_and_one_terminal_success() {
        let task = session(vec![delta("A"), delta("B"), completed()], 4)
            .start(request())
            .expect("start task");

        assert_eq!(
            task.recv().expect("first delta"),
            GenerationUpdate::Delta {
                request_id: request().id.clone(),
                sequence: 0,
                text: "A".to_owned(),
            }
        );
        assert_eq!(
            task.recv().expect("second delta"),
            GenerationUpdate::Delta {
                request_id: request().id.clone(),
                sequence: 1,
                text: "B".to_owned(),
            }
        );
        assert_eq!(
            task.recv().expect("terminal update"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Ok(()),
            }
        );
        task.join().expect("worker did not panic");
    }

    #[test]
    fn bounded_queue_reports_overflow_and_keeps_terminal_slot() {
        let second_emit_attempted = Arc::new(AtomicBool::new(false));
        let runtime = TestRuntime {
            events: Mutex::new(vec![delta("A"), delta("B"), completed()]),
            second_emit_attempted: Some(Arc::clone(&second_emit_attempted)),
        };
        let task = GenerationSession::new(Arc::new(runtime), "test-model", 1)
            .expect("valid session")
            .start(request())
            .expect("start task");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !second_emit_attempted.load(Ordering::Acquire) && std::time::Instant::now() < deadline
        {
            thread::yield_now();
        }
        assert!(second_emit_attempted.load(Ordering::Acquire));
        assert!(matches!(
            task.recv().expect("first delta"),
            GenerationUpdate::Delta { sequence: 0, .. }
        ));
        assert_eq!(
            task.recv().expect("terminal update"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Err(GenerationError::EventQueueFull),
            }
        );
        task.join().expect("worker did not panic");
    }

    #[test]
    fn rejects_events_for_a_different_request() {
        let mut wrong = request();
        wrong.id = RequestId::new("other-request").expect("valid request ID");
        let task = session(
            vec![
                ModelEvent::TextDelta {
                    request_id: wrong.id,
                    text: "wrong".to_owned(),
                },
                completed(),
            ],
            2,
        )
        .start(request())
        .expect("start task");

        assert_eq!(
            task.recv().expect("terminal update"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Err(GenerationError::Protocol(CoreError::StreamRequestMismatch)),
            }
        );
        task.join().expect("worker did not panic");
    }

    #[test]
    fn requires_a_completion_event() {
        let task = session(vec![delta("A")], 2)
            .start(request())
            .expect("start task");
        let _ = task.recv().expect("delta");
        assert_eq!(
            task.recv().expect("terminal update"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Err(GenerationError::MissingCompletion),
            }
        );
        task.join().expect("worker did not panic");
    }

    #[test]
    fn rejects_oversized_delta_and_still_reports_terminal_event() {
        let huge = "x".repeat(MAX_DELTA_BYTES + 1);
        let task = session(vec![delta(&huge), completed()], 2)
            .start(request())
            .expect("start task");

        assert_eq!(
            task.recv().expect("terminal update"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Err(GenerationError::DeltaTooLarge),
            }
        );
        task.join().expect("worker did not panic");
    }

    #[test]
    fn rejects_blank_requests_before_spawning() {
        let mut invalid = request();
        invalid.input = "  ".to_owned();
        let result = session(vec![completed()], 2).start(invalid);
        assert_eq!(
            result.err(),
            Some(SessionStartError::InvalidRequest(CoreError::EmptyInput))
        );
    }

    #[test]
    fn rejects_invalid_queue_capacity() {
        let runtime = Arc::new(TestRuntime {
            events: Mutex::new(Vec::new()),
            second_emit_attempted: None,
        });
        assert_eq!(
            GenerationSession::new(runtime, "test-model", 0).err(),
            Some(SessionConfigError::InvalidQueueCapacity)
        );
    }
}
