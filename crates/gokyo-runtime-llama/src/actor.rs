//! Single-owner worker actor for native inference runtimes.
//!
//! All engine lifecycle and generation calls are serialized on one dedicated
//! thread. Native backend/model/context objects should be created and dropped
//! inside the engine implementation on this worker, not shared with callers.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

use gokyo_core::model::{CancellationToken, ModelEvent};
use gokyo_core::model_manager::{ModelSpec, VerifiedArtifact};
use gokyo_core::runtime::{
    LocalModelRuntime, RuntimeCapabilities, RuntimeError, RuntimeLoadOptions,
};
use gokyo_core::{CoreError, CoreRequest};

/// Backend implementation owned exclusively by the runtime worker.
///
/// Implementations should keep native backend, model, context, sampler and
/// staged artifact values in this worker-owned object. Avoid unsafe
/// self-referential storage: create borrowed contexts in a scoped operation
/// or use an internal owner-thread state machine with explicit drop order.
pub trait RuntimeEngine: Send + 'static {
    /// Loads a model using the already-verified file handle.
    fn load(
        &mut self,
        spec: ModelSpec,
        artifact: VerifiedArtifact,
        options: RuntimeLoadOptions,
    ) -> Result<(), RuntimeError>;

    /// Releases the selected model and all resources that depend on it.
    fn unload(&mut self, model_id: &str) -> Result<(), RuntimeError>;

    /// Generates events. Implementations must check cancellation between
    /// bounded units of work, normally after each decoded token.
    fn generate_stream(
        &mut self,
        model_id: &str,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), RuntimeError>;
}

enum Command {
    Load {
        spec: ModelSpec,
        artifact: VerifiedArtifact,
        options: RuntimeLoadOptions,
        reply: SyncSender<Result<(), RuntimeError>>,
    },
    Unload {
        model_id: String,
        reply: SyncSender<Result<(), RuntimeError>>,
    },
    Generate {
        model_id: String,
        request: CoreRequest,
        cancellation: CancellationToken,
        events: Sender<ModelEvent>,
        reply: SyncSender<Result<(), RuntimeError>>,
    },
    Shutdown,
}

/// A serialized runtime facade backed by one dedicated owner thread.
///
/// The actor does not itself implement llama.cpp inference. It provides the
/// lifecycle and thread-ownership boundary into which the native engine is
/// plugged after its API and resource lifetimes are validated.
pub struct RuntimeActor {
    sender: Sender<Command>,
    capabilities: RuntimeCapabilities,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RuntimeActor {
    /// Starts a dedicated worker and transfers engine ownership to it.
    pub fn new(
        engine: impl RuntimeEngine,
        capabilities: RuntimeCapabilities,
    ) -> Result<Self, RuntimeError> {
        let (sender, receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("gokyo-inference-runtime".to_owned())
            .spawn(move || worker_loop(Box::new(engine), receiver))
            .map_err(|error| RuntimeError::BackendUnavailable(error.to_string()))?;

        Ok(Self {
            sender,
            capabilities,
            worker: Mutex::new(Some(worker)),
        })
    }

    fn send_and_wait(
        &self,
        build: impl FnOnce(SyncSender<Result<(), RuntimeError>>) -> Command,
    ) -> Result<(), RuntimeError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.sender
            .send(build(reply_tx))
            .map_err(|_| RuntimeError::BackendUnavailable("runtime worker stopped".to_owned()))?;
        reply_rx
            .recv()
            .map_err(|_| RuntimeError::BackendUnavailable("runtime worker stopped".to_owned()))?
    }
}

impl LocalModelRuntime for RuntimeActor {
    fn id(&self) -> &'static str {
        "gokyo-runtime-actor"
    }

    fn capabilities(&self) -> RuntimeCapabilities {
        self.capabilities.clone()
    }

    fn load(
        &self,
        spec: &ModelSpec,
        artifact: VerifiedArtifact,
        options: &RuntimeLoadOptions,
    ) -> Result<(), RuntimeError> {
        let spec = spec.clone();
        let options = options.clone();
        self.send_and_wait(|reply| Command::Load {
            spec,
            artifact,
            options,
            reply,
        })
    }

    fn unload(&self, model_id: &str) -> Result<(), RuntimeError> {
        let model_id = model_id.to_owned();
        self.send_and_wait(|reply| Command::Unload { model_id, reply })
    }

    fn generate_stream(
        &self,
        model_id: &str,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), RuntimeError> {
        let (events_tx, events_rx) = mpsc::channel();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.sender
            .send(Command::Generate {
                model_id: model_id.to_owned(),
                request: request.clone(),
                cancellation: cancellation.clone(),
                events: events_tx,
                reply: reply_tx,
            })
            .map_err(|_| RuntimeError::BackendUnavailable("runtime worker stopped".to_owned()))?;

        let mut callback_error = None;
        while let Ok(event) = events_rx.recv() {
            if callback_error.is_none() {
                if let Err(error) = emit(event) {
                    cancellation.cancel();
                    callback_error = Some(error);
                }
            } else {
                // Keep draining until the worker finishes, so it cannot block
                // forever trying to send an event to a caller that has exited.
            }
        }

        let engine_result = reply_rx
            .recv()
            .map_err(|_| RuntimeError::BackendUnavailable("runtime worker stopped".to_owned()))?;

        if let Some(error) = callback_error {
            return Err(RuntimeError::InferenceFailed(format!(
                "stream consumer rejected an event: {error:?}"
            )));
        }
        engine_result
    }
}

impl Drop for RuntimeActor {
    fn drop(&mut self) {
        let _ = self.sender.send(Command::Shutdown);
        if let Ok(worker) = self.worker.get_mut() {
            if let Some(handle) = worker.take() {
                let _ = handle.join();
            }
        }
    }
}

fn worker_loop(mut engine: Box<dyn RuntimeEngine>, receiver: Receiver<Command>) {
    while let Ok(command) = receiver.recv() {
        match command {
            Command::Load {
                spec,
                artifact,
                options,
                reply,
            } => {
                let _ = reply.send(engine.load(spec, artifact, options));
            }
            Command::Unload { model_id, reply } => {
                let _ = reply.send(engine.unload(&model_id));
            }
            Command::Generate {
                model_id,
                request,
                cancellation,
                events,
                reply,
            } => {
                let mut emit = |event| events.send(event).map_err(|_| CoreError::Cancelled);
                let result = engine.generate_stream(&model_id, &request, &cancellation, &mut emit);
                let _ = reply.send(result);
            }
            Command::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model_manager::ModelFormat;
    use gokyo_core::runtime::RuntimeCapabilities;
    use gokyo_core::RequestId;
    use std::sync::{Arc, Mutex};

    struct FakeEngine {
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl RuntimeEngine for FakeEngine {
        fn load(
            &mut self,
            spec: ModelSpec,
            _artifact: VerifiedArtifact,
            _options: RuntimeLoadOptions,
        ) -> Result<(), RuntimeError> {
            self.calls
                .lock()
                .expect("calls lock")
                .push(format!("load:{}", spec.id));
            Ok(())
        }

        fn unload(&mut self, model_id: &str) -> Result<(), RuntimeError> {
            self.calls
                .lock()
                .expect("calls lock")
                .push(format!("unload:{model_id}"));
            Ok(())
        }

        fn generate_stream(
            &mut self,
            model_id: &str,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), RuntimeError> {
            self.calls
                .lock()
                .expect("calls lock")
                .push(format!("generate:{model_id}"));
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: "Gokyo ".to_owned(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: "runtime".to_owned(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            Ok(())
        }
    }

    fn capabilities() -> RuntimeCapabilities {
        RuntimeCapabilities {
            supported_formats: vec![ModelFormat::Gguf],
            streaming: true,
            cooperative_cancellation: true,
            gpu_acceleration: false,
        }
    }

    #[test]
    fn actor_streams_events_from_its_worker() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let actor = RuntimeActor::new(
            FakeEngine {
                calls: Arc::clone(&calls),
            },
            capabilities(),
        )
        .expect("start runtime actor");
        let request = CoreRequest {
            id: RequestId::new("actor-test").expect("valid id"),
            input: "hello".to_owned(),
        };
        let cancellation = CancellationToken::new();
        let mut output = String::new();

        actor
            .generate_stream("test-model", &request, &cancellation, &mut |event| {
                if let ModelEvent::TextDelta { text, .. } = event {
                    output.push_str(&text);
                }
                Ok(())
            })
            .expect("generate through actor");

        assert_eq!(output, "Gokyo runtime");
        assert_eq!(
            calls.lock().expect("calls lock").as_slice(),
            ["generate:test-model"]
        );
    }

    #[test]
    fn actor_reports_its_declared_capabilities() {
        let actor = RuntimeActor::new(
            FakeEngine {
                calls: Arc::new(Mutex::new(Vec::new())),
            },
            capabilities(),
        )
        .expect("start runtime actor");

        assert_eq!(actor.id(), "gokyo-runtime-actor");
        assert!(actor.capabilities().streaming);
        assert!(actor.capabilities().cooperative_cancellation);
        assert!(!actor.capabilities().gpu_acceleration);
    }


    struct ConcurrencyProbeEngine {
        active: Arc<std::sync::atomic::AtomicUsize>,
        max_active: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl RuntimeEngine for ConcurrencyProbeEngine {
        fn load(
            &mut self,
            _spec: ModelSpec,
            _artifact: VerifiedArtifact,
            _options: RuntimeLoadOptions,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn unload(&mut self, _model_id: &str) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn generate_stream(
            &mut self,
            _model_id: &str,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), RuntimeError> {
            use std::sync::atomic::Ordering;

            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }

            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(40));
            self.active.fetch_sub(1, Ordering::SeqCst);

            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))
        }
    }

    #[test]
    fn concurrent_requests_are_serialized_on_the_owner_worker() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let actor = Arc::new(
            RuntimeActor::new(
                ConcurrencyProbeEngine {
                    active: Arc::clone(&active),
                    max_active: Arc::clone(&max_active),
                },
                capabilities(),
            )
            .expect("start runtime actor"),
        );
        let barrier = Arc::new(Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|index| {
                let actor = Arc::clone(&actor);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let request = CoreRequest {
                        id: RequestId::new(format!("parallel-{index}")).expect("valid id"),
                        input: "hello".to_owned(),
                    };
                    let cancellation = CancellationToken::new();
                    barrier.wait();
                    actor
                        .generate_stream(
                            "test-model",
                            &request,
                            &cancellation,
                            &mut |_| Ok(()),
                        )
                        .expect("serialized generation");
                })
            })
            .collect();

        barrier.wait();
        for worker in workers {
            worker.join().expect("generation worker");
        }

        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn callback_failure_requests_cancellation_and_returns_error() {
        let actor = RuntimeActor::new(
            FakeEngine {
                calls: Arc::new(Mutex::new(Vec::new())),
            },
            capabilities(),
        )
        .expect("start runtime actor");
        let request = CoreRequest {
            id: RequestId::new("callback-failure").expect("valid id"),
            input: "hello".to_owned(),
        };
        let cancellation = CancellationToken::new();

        let result = actor.generate_stream("test-model", &request, &cancellation, &mut |_| {
            Err(CoreError::StreamRequestMismatch)
        });

        assert!(matches!(result, Err(RuntimeError::InferenceFailed(_))));
        assert!(cancellation.is_cancelled());
    }
}
