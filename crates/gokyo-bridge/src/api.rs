//! Concrete Flutter-facing API.
//!
//! Keep this module free of generic model types and worker handles until the
//! concrete runtime and FRB lifecycle contract are ready.

use crate::{
    bridge_status, validate_conversation_request, BridgeError, BridgeStatus, ValidatedRequest,
};

/// Returns the current bridge status without claiming a model is connected.
pub fn get_bridge_status() -> BridgeStatus {
    bridge_status()
}

/// Validates a user request before it is submitted to the Core task system.
///
/// Errors are deliberately converted to stable, UI-safe messages rather than
/// exposing internal Core implementation details.
pub fn validate_request(
    request_id: String,
    input: String,
) -> Result<ValidatedRequest, String> {
    validate_conversation_request(request_id, input).map_err(|error| match error {
        BridgeError::InvalidRequestId => "The request identifier is invalid.".to_owned(),
        BridgeError::EmptyInput => "The request input cannot be empty.".to_owned(),
        BridgeError::Cancelled => "The request was cancelled.".to_owned(),
        BridgeError::CoreFailure => "The Core could not process the request.".to_owned(),
        BridgeError::ModelFailure => "The model request failed.".to_owned(),
        BridgeError::StreamFailure => "The response stream failed.".to_owned(),
        BridgeError::WorkerDisconnected => "The Core worker disconnected.".to_owned(),
        BridgeError::WorkerPanicked => "The Core worker stopped unexpectedly.".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_no_connected_runtime() {
        let status = get_bridge_status();
        assert!(status.initialized);
        assert!(!status.runtime_connected);
    }

    #[test]
    fn request_validation_returns_a_typed_request() {
        let request = validate_request("frb-001".to_owned(), "Hello Gokyo".to_owned())
            .expect("valid request");
        assert_eq!(request.request_id, "frb-001");
        assert_eq!(request.input, "Hello Gokyo");
    }

    #[test]
    fn request_validation_returns_a_safe_message() {
        assert_eq!(
            validate_request("frb-002".to_owned(), "  ".to_owned()),
            Err("The request input cannot be empty.".to_owned())
        );
    }
}
