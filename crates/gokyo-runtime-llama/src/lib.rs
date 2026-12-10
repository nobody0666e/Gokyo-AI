//! Isolated boundary for the experimental llama.cpp runtime.
//!
//! The actor and staging primitives are implemented, while the concrete
//! llama.cpp engine adapter remains behind a separate acceptance gate.

#![forbid(unsafe_code)]

pub mod actor;
pub mod staging;

pub use actor::{RuntimeActor, RuntimeEngine};

/// Current implementation state of this crate's inference backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAvailability {
    /// The optional native llama.cpp dependency is not enabled.
    FeatureDisabled,
    /// The dependency feature is enabled, but the native engine adapter is not implemented.
    AdapterNotImplemented,
}

/// Reports whether this crate can currently perform local inference.
///
/// Enabling the `llama-cpp` feature only enables dependency resolution; it
/// does not make inference available until a concrete engine is implemented.
pub const fn backend_availability() -> BackendAvailability {
    if cfg!(feature = "llama-cpp") {
        BackendAvailability::AdapterNotImplemented
    } else {
        BackendAvailability::FeatureDisabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_build_does_not_claim_inference_is_available() {
        #[cfg(not(feature = "llama-cpp"))]
        assert_eq!(backend_availability(), BackendAvailability::FeatureDisabled);

        #[cfg(feature = "llama-cpp")]
        assert_eq!(
            backend_availability(),
            BackendAvailability::AdapterNotImplemented
        );
    }
}
