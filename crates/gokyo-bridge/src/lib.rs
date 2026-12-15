//! Safe application-facing facade for the Gokyo Core.
//!
//! This crate deliberately contains no FFI or generated bindings yet. It
//! defines the narrow request and status contract that the Flutter Rust
//! Bridge transport will expose in the next integration step.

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
}

impl From<CoreError> for BridgeError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::InvalidRequestId => Self::InvalidRequestId,
            CoreError::EmptyInput => Self::EmptyInput,
            // The facade only invokes request validation. Any other Core
            // error indicates a programming-contract mismatch.
            _ => Self::CoreFailure,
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

    Ok(ValidatedRequest {
        request_id,
        input,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_does_not_claim_a_runtime_is_connected() {
        let status = bridge_status();

        assert!(status.initialized);
        assert!(!status.runtime_connected);
        assert_eq!(status.bridge_version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn validates_a_normal_conversation_request() {
        let request = validate_conversation_request(
            "req-001".to_owned(),
            "Hello Gokyo".to_owned(),
        )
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
