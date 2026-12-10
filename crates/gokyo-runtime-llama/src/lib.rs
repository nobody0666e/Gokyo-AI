//! Isolated boundary for the experimental llama.cpp runtime.
//!
//! Verified GGUF staging, native model loading, and a bounded CPU token-generation
//! path are implemented behind the optional feature. Real-model smoke testing is
//! still required before treating inference as production-ready.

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
    /// Native token generation is implemented, but has not passed a real-model smoke test.
    GenerationImplementedUnverified,
}

/// Reports the current capability boundary of local inference.
pub const fn backend_availability() -> BackendAvailability {
    if cfg!(feature = "llama-cpp") {
        BackendAvailability::GenerationImplementedUnverified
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
            BackendAvailability::GenerationImplementedUnverified
        );
    }
}
