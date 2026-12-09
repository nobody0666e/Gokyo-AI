//! Model adapter contract.
//!
//! Concrete local and cloud runtimes will implement this interface later.

use crate::{CoreError, CoreRequest, CoreResponse};

/// Describes a model backend that can process a validated Core request.
pub trait ModelAdapter: Send + Sync {
    /// Stable adapter identifier, such as "local-llama" or "cloud-provider".
    fn id(&self) -> &'static str;

    /// Processes one request and returns a complete response.
    fn generate(&self, request: &CoreRequest) -> Result<CoreResponse, CoreError>;
}
