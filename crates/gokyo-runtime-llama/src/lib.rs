//! Isolated boundary for the experimental llama.cpp runtime.
//!
//! Verified GGUF staging and native model loading are implemented behind the
//! optional feature. Token generation is still gated on its own acceptance tests.

#![forbid(unsafe_code)]

pub mod actor;
pub mod staging;

#[cfg(feature = "llama-cpp")]
pub mod native;

pub use actor::{RuntimeActor, RuntimeEngine};

#[cfg(feature = "llama-cpp")]
pub use native::NativeLlamaEngine;

/// Current implementation state of this crate's inference backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAvailability {
    /// The optional native llama.cpp dependency is not enabled.
    FeatureDisabled,
    /// Native GGUF model loading is available, but token generation is not implemented.
    ModelLoadingOnly,
}

/// Reports the current capability boundary of local inference.
pub const fn backend_availability() -> BackendAvailability {
    if cfg!(feature = "llama-cpp") {
        BackendAvailability::ModelLoadingOnly
    } else {
        BackendAvailability::FeatureDisabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_build_does_not_claim_native_model_loading_is_available() {
        #[cfg(not(feature = "llama-cpp"))]
        assert_eq!(backend_availability(), BackendAvailability::FeatureDisabled);

        #[cfg(feature = "llama-cpp")]
        assert_eq!(
            backend_availability(),
            BackendAvailability::ModelLoadingOnly
        );
    }
}
