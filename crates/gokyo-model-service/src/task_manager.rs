//! Stable task IDs and lifecycle management for generation sessions.
//!
//! This is the application-facing layer intended to sit immediately above the
//! future C ABI. It owns task handles while callers interact using numeric IDs.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvError, TryRecvError};
use std::sync::{Arc, Mutex};

use gokyo_core::runtime::LocalModelRuntime;
use gokyo_core::CoreRequest;

use crate::session::{GenerationSession, GenerationTask, GenerationUpdate, SessionStartError};

/// Maximum number of tasks retained by one manager.
pub const MAX_MANAGED_TASKS: usize = 4;

/// Opaque numeric identity for one generation task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskId(u64);

impl TaskId {
    /// Returns the stable numeric representation used by the native boundary.
    pub fn get(self) -> u64 {
        self.0
    }

    /// Reconstructs an ID received from the native boundary.
    ///
    /// Zero is reserved and never issued by this manager.
    pub fn from_raw(value: u64) -> Option<Self> {
        (value != 0).then_some(Self(value))
    }
}

/// Errors raised while creating a managed task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskManagerStartError {
    Session(SessionStartError),
    TaskIdExhausted,
    TaskLimitReached,
    LockPoisoned,
}

/// Errors raised when looking up or controlling a managed task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskManagerError {
    UnknownTask,
    LockPoisoned,
    WorkerDisconnected,
    WorkerPanicked,
}

/// A non-blocking poll can be empty without indicating task failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskPollError {
    UnknownTask,
    LockPoisoned,
    Empty,
    Disconnected,
}

/// Owns active generation tasks and exposes stable IDs for FFI callers.
pub struct GenerationTaskManager<R> {
    session: GenerationSession<R>,
    next_id: AtomicU64,
    tasks: Mutex<HashMap<TaskId, Arc<GenerationTask>>>,
}

impl<R: LocalModelRuntime + 'static> GenerationTaskManager<R> {
    /// Creates a manager around one selected model session.
    pub fn new(session: GenerationSession<R>) -> Self {
        Self {
            session,
            next_id: AtomicU64::new(1),
            tasks: Mutex::new(HashMap::new()),
        }
    }

    /// Starts generation and returns a stable task ID.
    pub fn start(&self, request: CoreRequest) -> Result<TaskId, TaskManagerStartError> {
        let mut tasks = self
            .tasks
            .lock()
            .map_err(|_| TaskManagerStartError::LockPoisoned)?;
        if tasks.len() >= MAX_MANAGED_TASKS {
            return Err(TaskManagerStartError::TaskLimitReached);
        }

        // The task-map mutex serializes ID allocation, so relaxed atomic
        // access is sufficient and remains compatible with the declared MSRV.
        let raw_id = self.next_id.load(Ordering::Relaxed);
        let next_id = raw_id
            .checked_add(1)
            .ok_or(TaskManagerStartError::TaskIdExhausted)?;

        let task = Arc::new(
            self.session
                .start(request)
                .map_err(TaskManagerStartError::Session)?,
        );
        self.next_id.store(next_id, Ordering::Relaxed);
        let id = TaskId(raw_id);
        tasks.insert(id, task);
        Ok(id)
    }

    /// Waits for the next update from a task.
    pub fn next_update(&self, id: TaskId) -> Result<GenerationUpdate, TaskManagerError> {
        let task = self.get_task(id)?;
        task.recv()
            .map_err(|_: RecvError| TaskManagerError::WorkerDisconnected)
    }

    /// Checks for the next update without blocking.
    pub fn try_next_update(&self, id: TaskId) -> Result<GenerationUpdate, TaskPollError> {
        let task = self
            .tasks
            .lock()
            .map_err(|_| TaskPollError::LockPoisoned)?
            .get(&id)
            .cloned()
            .ok_or(TaskPollError::UnknownTask)?;
        task.try_recv().map_err(|error| match error {
            TryRecvError::Empty => TaskPollError::Empty,
            TryRecvError::Disconnected => TaskPollError::Disconnected,
        })
    }

    /// Requests cooperative cancellation for a task.
    pub fn cancel(&self, id: TaskId) -> Result<(), TaskManagerError> {
        self.get_task(id)?.cancel();
        Ok(())
    }

    /// Removes a task, requests cancellation, and joins its worker.
    ///
    /// Call after consuming its terminal update, or when abandoning it.
    pub fn remove(&self, id: TaskId) -> Result<(), TaskManagerError> {
        let task = self
            .tasks
            .lock()
            .map_err(|_| TaskManagerError::LockPoisoned)?
            .remove(&id)
            .ok_or(TaskManagerError::UnknownTask)?;
        task.cancel();
        task.join().map_err(|_| TaskManagerError::WorkerPanicked)
    }

    /// Returns the number of tasks still retained by this manager.
    pub fn task_count(&self) -> Result<usize, TaskManagerError> {
        self.tasks
            .lock()
            .map(|tasks| tasks.len())
            .map_err(|_| TaskManagerError::LockPoisoned)
    }

    fn get_task(&self, id: TaskId) -> Result<Arc<GenerationTask>, TaskManagerError> {
        self.tasks
            .lock()
            .map_err(|_| TaskManagerError::LockPoisoned)?
            .get(&id)
            .cloned()
            .ok_or(TaskManagerError::UnknownTask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::GenerationUpdate;
    use gokyo_core::model::{CancellationToken, ModelEvent};
    use gokyo_core::model_manager::{ModelFormat, ModelSpec, VerifiedArtifact};
    use gokyo_core::runtime::{RuntimeCapabilities, RuntimeError, RuntimeLoadOptions};
    use gokyo_core::{CoreError, RequestId};

    struct OneShotRuntime;

    impl LocalModelRuntime for OneShotRuntime {
        fn id(&self) -> &'static str {
            "task-manager-test"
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
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), RuntimeError> {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: "ok".to_owned(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            Ok(())
        }
    }

    fn manager() -> GenerationTaskManager<OneShotRuntime> {
        let session = GenerationSession::new(Arc::new(OneShotRuntime), "test-model", 4)
            .expect("valid session");
        GenerationTaskManager::new(session)
    }

    fn request() -> CoreRequest {
        CoreRequest {
            id: RequestId::new("manager-test").expect("valid request ID"),
            input: "hello".to_owned(),
        }
    }

    #[test]
    fn assigns_ids_and_delivers_updates_until_terminal() {
        let manager = manager();
        let id = manager.start(request()).expect("start task");
        assert_eq!(id.get(), 1);
        assert_eq!(
            manager.next_update(id).expect("delta"),
            GenerationUpdate::Delta {
                request_id: request().id.clone(),
                sequence: 0,
                text: "ok".to_owned(),
            }
        );
        assert_eq!(
            manager.next_update(id).expect("terminal"),
            GenerationUpdate::Finished {
                request_id: request().id,
                result: Ok(()),
            }
        );
        manager.remove(id).expect("remove completed task");
        assert_eq!(manager.task_count().expect("count tasks"), 0);
    }

    #[test]
    fn reports_empty_poll_and_unknown_task_distinctly() {
        let manager = manager();
        let id = manager.start(request()).expect("start task");
        match manager.try_next_update(id) {
            Ok(GenerationUpdate::Delta { .. }) | Err(TaskPollError::Empty) => {}
            other => panic!("unexpected poll result: {other:?}"),
        }
        manager.remove(id).expect("remove task");
        assert_eq!(manager.try_next_update(id), Err(TaskPollError::UnknownTask));
    }

    #[test]
    fn enforces_manager_task_limit_until_tasks_are_removed() {
        let manager = manager();
        let mut ids = Vec::new();
        for _ in 0..MAX_MANAGED_TASKS {
            ids.push(manager.start(request()).expect("start within limit"));
        }
        assert_eq!(
            manager.start(request()),
            Err(TaskManagerStartError::TaskLimitReached)
        );

        for id in ids {
            manager.remove(id).expect("remove task");
        }
        assert_eq!(manager.task_count().expect("count tasks"), 0);
        manager.start(request()).expect("slot becomes available");
    }

    #[test]
    fn rejects_task_id_overflow_without_spawning_a_worker() {
        let manager = manager();
        manager.next_id.store(u64::MAX, Ordering::Relaxed);

        assert_eq!(
            manager.start(request()),
            Err(TaskManagerStartError::TaskIdExhausted)
        );
        assert_eq!(manager.task_count().expect("count tasks"), 0);
    }

    #[test]
    fn rejects_unknown_task_cancellation() {
        let manager = manager();
        assert_eq!(
            manager.cancel(TaskId(999)),
            Err(TaskManagerError::UnknownTask)
        );
    }
}
