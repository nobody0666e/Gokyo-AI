//! Platform-independent contract for local model inference runtimes.
//!
//! This module defines the boundary only. It does not contain a llama.cpp
//! binding or claim that a concrete inference backend is available.

use crate::model::{CancellationToken, ModelEvent};
use crate::model_manager::{ModelFormat, ModelSpec, VerifiedArtifact};
use crate::{CoreError, CoreRequest};

/// Runtime features reported by a concrete backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeCapabilities {
    /// Artifact formats the backend can load.
    pub supported_formats: Vec<ModelFormat>,
    /// Whether the backend can emit incremental output.
    pub streaming: bool,
    /// Whether generation checks cooperative cancellation.
    pub cooperative_cancellation: bool,
    /// Whether this backend can use an available GPU.
    pub gpu_acceleration: bool,
}

/// Resource and execution preferences for loading a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeLoadOptions {
    /// Requested context window; must be validated against model metadata.
    pub context_window: u32,
    /// Maximum memory budget in bytes assigned to this model.
    pub memory_budget_bytes: u64,
    /// Whether GPU offload may be used when supported.
    pub allow_gpu: bool,
}

/// Errors returned by a concrete local inference backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeError {
    UnsupportedFormat,
    InvalidLoadOptions,
    ResourceLimitExceeded,
    BackendUnavailable(String),
    LoadFailed(String),
    UnloadFailed(String),
    InferenceFailed(String),
    Cancelled,
}

/// Contract implemented by a concrete local inference backend.
///
/// Loading receives the already-verified open file handle. Implementations
/// must consume that handle directly or securely stage bytes copied from that
/// same handle when a native API only accepts filesystem paths. They must never
/// reopen the original untrusted artifact path. Any staged file must remain
/// protected and alive until the backend has fully released the model.
/// Runtime-specific parser limits and memory budgets remain mandatory.
pub trait LocalModelRuntime: Send + Sync {
    /// Backend identifier, for example "llama-cpp".
    fn id(&self) -> &'static str;

    /// Reports features supported by this backend on the current device.
    fn capabilities(&self) -> RuntimeCapabilities;

    /// Loads a model from the exact file handle that passed integrity checks.
    fn load(
        &self,
        spec: &ModelSpec,
        artifact: VerifiedArtifact,
        options: &RuntimeLoadOptions,
    ) -> Result<(), RuntimeError>;

    /// Releases the model and its backend resources.
    fn unload(&self, model_id: &str) -> Result<(), RuntimeError>;

    /// Generates output incrementally for a previously loaded model.
    fn generate_stream(
        &self,
        model_id: &str,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), RuntimeError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_options_retain_explicit_resource_limits() {
        let options = RuntimeLoadOptions {
            context_window: 2048,
            memory_budget_bytes: 512 * 1024 * 1024,
            allow_gpu: false,
        };

        assert_eq!(options.context_window, 2048);
        assert_eq!(options.memory_budget_bytes, 512 * 1024 * 1024);
        assert!(!options.allow_gpu);
    }
}
