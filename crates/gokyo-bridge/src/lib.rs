//! Safe application-facing facade for the Gokyo Core.
//!
//! This crate contains the narrow application contract. The generated
//! Flutter Rust Bridge module is added and reviewed by the codegen workflow.
//! Generic model-worker handles remain Rust-only until a concrete runtime
//! lifecycle is ready to expose safely.

#[allow(unsafe_code)]
mod frb_generated;
#[allow(unsafe_code)]
#[allow(unsafe_code)]
use gokyo_core::{validate_request, CoreError, CoreRequest, RequestId};

/// Public status snapshot safe to expose to the application UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeStatus {
    /// Whether the Rust bridge facade has initialized.
    pub initialized: bool,
    /// Whether a model runtime is currently connected.
    pub runtime_connected: bool,
    /// Stable identifier of this application bridge.
    pub bridge_version: String,
}

/// Validated request data crossing the application boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRequest {
    /// Stable request identifier supplied by the application.
    pub request_id: String,
    /// User input after validation.
    pub input: String,
}

/// Errors intentionally safe to expose to Flutter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    InvalidRequestId,
    EmptyInput,
    CoreFailure,
    Cancelled,
    ModelFailure,
    StreamFailure,
    WorkerDisconnected,
    WorkerPanicked,
}

impl From<CoreError> for BridgeError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::InvalidRequestId => Self::InvalidRequestId,
            CoreError::EmptyInput => Self::EmptyInput,
            // The facade only invokes request validation. Any other Core
            // error indicates a programming-contract mismatch.
            CoreError::Cancelled => Self::Cancelled,
            CoreError::ModelResponseMismatch | CoreError::EmptyModelOutput => Self::ModelFailure,
            CoreError::StreamRequestMismatch
            | CoreError::StreamNotCompleted
            | CoreError::StreamAlreadyCompleted => Self::StreamFailure,
        }
    }
}

/// Returns a truthful status snapshot for the current Core Alpha.
pub fn bridge_status() -> BridgeStatus {
    BridgeStatus {
        initialized: true,
        runtime_connected: false,
        bridge_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// Validates an application request before it enters the Core task system.
pub fn validate_conversation_request(
    request_id: String,
    input: String,
) -> Result<ValidatedRequest, BridgeError> {
    let id = RequestId::new(request_id.clone()).map_err(BridgeError::from)?;
    let request = CoreRequest {
        id,
        input: input.clone(),
    };
    validate_request(&request).map_err(BridgeError::from)?;

    Ok(ValidatedRequest { request_id, input })
}

use std::sync::mpsc::TryRecvError;

use gokyo_core::model::ModelAdapter;
use gokyo_core::task::{ConversationTask, ConversationUpdate};
/// Streaming event exposed by the application-facing bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeUpdate {
    /// Incremental text emitted by the model adapter.
    Delta(String),
    /// Terminal result. A successful result contains the complete response.
    Finished(Result<String, BridgeError>),
}

/// A running conversation owned by the application layer.
///
/// Dropping this handle requests cooperative cancellation. The worker runs
/// outside the UI thread and reports deltas through a bounded API surface.
pub struct BridgeConversation<M: ModelAdapter + 'static> {
    task: Option<ConversationTask>,
    _model: std::marker::PhantomData<M>,
}

impl<M: ModelAdapter + 'static> BridgeConversation<M> {
    /// Validates and starts a conversation on the Core worker thread.
    pub fn start(model: M, request_id: String, input: String) -> Result<Self, BridgeError> {
        let validated = validate_conversation_request(request_id, input)?;
        let id = RequestId::new(validated.request_id).map_err(BridgeError::from)?;
        let request = CoreRequest {
            id,
            input: validated.input,
        };

        Ok(Self {
            task: Some(ConversationTask::spawn(model, request)),
            _model: std::marker::PhantomData,
        })
    }

    /// Requests cooperative cancellation of this conversation.
    pub fn cancel(&self) {
        if let Some(task) = &self.task {
            task.cancel();
        }
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(ConversationTask::is_cancelled)
    }

    /// Waits for the next update and converts Core errors to UI-safe errors.
    pub fn recv(&self) -> Result<BridgeUpdate, BridgeError> {
        let task = self.task.as_ref().ok_or(BridgeError::WorkerDisconnected)?;
        let update = task.recv().map_err(|_| BridgeError::WorkerDisconnected)?;
        Ok(map_update(update))
    }

    /// Checks for an update without blocking. Returns None when no update is ready.
    pub fn try_recv(&self) -> Result<Option<BridgeUpdate>, BridgeError> {
        let task = self.task.as_ref().ok_or(BridgeError::WorkerDisconnected)?;
        match task.try_recv() {
            Ok(update) => Ok(Some(map_update(update))),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(BridgeError::WorkerDisconnected),
        }
    }

    /// Joins the worker and reports a safe error if it panicked.
    pub fn join(mut self) -> Result<(), BridgeError> {
        let task = self.task.take().ok_or(BridgeError::WorkerDisconnected)?;
        task.join().map_err(|_| BridgeError::WorkerPanicked)
    }
}

impl<M: ModelAdapter + 'static> Drop for BridgeConversation<M> {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.cancel();
        }
    }
}

fn map_update(update: ConversationUpdate) -> BridgeUpdate {
    match update {
        ConversationUpdate::Delta(text) => BridgeUpdate::Delta(text),
        ConversationUpdate::Finished(result) => BridgeUpdate::Finished(
            result
                .map(|response| response.output)
                .map_err(BridgeError::from),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model::{CancellationToken, ModelAdapter, ModelEvent};
    use gokyo_core::CoreResponse;

    struct EchoStreamModel;

    impl ModelAdapter for EchoStreamModel {
        fn id(&self) -> &'static str {
            "bridge-echo-test"
        }

        fn generate(&self, request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            Ok(CoreResponse {
                request_id: request.id.clone(),
                output: request.input.clone(),
            })
        }

        fn generate_stream(
            &self,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), CoreError> {
            if cancellation.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: request.input.clone(),
            })?;
            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
        }
    }

    #[test]
    fn bridge_streams_core_task_updates_and_joins() {
        let conversation = BridgeConversation::start(
            EchoStreamModel,
            "bridge-001".to_owned(),
            "Hello through bridge".to_owned(),
        )
        .expect("valid bridge request");

        assert_eq!(
            conversation.recv().expect("delta"),
            BridgeUpdate::Delta("Hello through bridge".to_owned())
        );
        assert_eq!(
            conversation.recv().expect("finished"),
            BridgeUpdate::Finished(Ok("Hello through bridge".to_owned()))
        );
        conversation.join().expect("worker joins");
    }

    #[test]
    fn bridge_rejects_invalid_input_before_spawning() {
        assert!(matches!(
            BridgeConversation::start(EchoStreamModel, "bridge-002".to_owned(), "   ".to_owned()),
            Err(BridgeError::EmptyInput)
        ));
    }

    #[test]
    fn bridge_cancel_exposes_shared_cancellation_state() {
        let conversation = BridgeConversation::start(
            EchoStreamModel,
            "bridge-003".to_owned(),
            "cancel test".to_owned(),
        )
        .expect("valid bridge request");
        conversation.cancel();
        assert!(conversation.is_cancelled());
        conversation.join().expect("worker joins");
    }

    #[test]
    fn status_does_not_claim_a_runtime_is_connected() {
        let status = bridge_status();

        assert!(status.initialized);
        assert!(!status.runtime_connected);
        assert_eq!(status.bridge_version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn validates_a_normal_conversation_request() {
        let request = validate_conversation_request("req-001".to_owned(), "Hello Gokyo".to_owned())
            .expect("valid request");

        assert_eq!(request.request_id, "req-001");
        assert_eq!(request.input, "Hello Gokyo");
    }

    #[test]
    fn rejects_blank_input() {
        assert_eq!(
            validate_conversation_request("req-001".to_owned(), "  ".to_owned()),
            Err(BridgeError::EmptyInput)
        );
    }

    #[test]
    fn rejects_invalid_request_ids() {
        assert_eq!(
            validate_conversation_request("".to_owned(), "Hello".to_owned()),
            Err(BridgeError::InvalidRequestId)
        );
    }
}

/// Concrete, non-generic API surface intended for Flutter Rust Bridge codegen.
pub mod api;
