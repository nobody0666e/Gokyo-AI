//! Model adapter contracts.
//!
//! Concrete local and cloud runtimes will implement this interface later.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use crate::{CoreError, CoreRequest, CoreResponse, RequestId};

/// A clonable cancellation signal shared with a running model operation.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Creates a fresh, not-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. Adapters should check this between work units.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// An event emitted while a model is generating a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelEvent {
    /// A newly generated piece of response text.
    TextDelta { request_id: RequestId, text: String },
    /// Indicates that the adapter has finished this response.
    Completed { request_id: RequestId },
}

/// Describes a model backend that can process a Core request.
pub trait ModelAdapter: Send + Sync {
    /// Stable adapter identifier, such as "local-llama" or "cloud-provider".
    fn id(&self) -> &'static str;

    /// Processes one request and returns a complete response.
    fn generate(&self, request: &CoreRequest) -> Result<CoreResponse, CoreError>;

    /// Streams model events. The default implementation adapts a complete
    /// response into one text event, preserving compatibility with simple
    /// adapters. Real streaming adapters should override this method and
    /// check the cancellation token between generation steps.
    fn generate_stream(
        &self,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        if cancellation.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let response = self.generate(request)?;
        if cancellation.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        if !response.output.is_empty() {
            emit(ModelEvent::TextDelta {
                request_id: response.request_id.clone(),
                text: response.output,
            })?;
        }

        if cancellation.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        emit(ModelEvent::Completed {
            request_id: response.request_id,
        })
    }
}
