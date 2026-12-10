//! Isolated boundary for the experimental llama.cpp runtime.
//!
//! This crate intentionally does not expose a working inference adapter yet.
//! The optional native dependency is kept out of default workspace builds
//! until its toolchain, target, artifact-staging, and runtime acceptance gates
//! have been demonstrated.

#![forbid(unsafe_code)]

/// Current implementation state of this crate's inference backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAvailability {
    /// The optional native llama.cpp dependency is not enabled.
    FeatureDisabled,
    /// The dependency feature is enabled, but the adapter is not implemented.
    AdapterNotImplemented,
}

/// Reports whether this crate can currently perform local inference.
///
/// Enabling the `llama-cpp` feature only enables dependency resolution; it
/// does not make inference available until a concrete adapter is implemented.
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
        assert_eq!(
            backend_availability(),
            BackendAvailability::FeatureDisabled
        );

        #[cfg(feature = "llama-cpp")]
        assert_eq!(
            backend_availability(),
            BackendAvailability::AdapterNotImplemented
        );
    }
}
