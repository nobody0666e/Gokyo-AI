//! Shared contracts for the Gokyo AI Core Alpha.
//!
//! This crate intentionally contains no model runtime or network access yet.

pub mod conversation;
pub mod model;
pub mod model_manager;
pub mod model_registry;
pub mod runtime;
pub mod task;

/// Stable identifier for a single Core request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestId(String);

impl RequestId {
    /// Creates an identifier after validating its basic shape.
    pub fn new(value: impl Into<String>) -> Result<Self, CoreError> {
        let value = value.into();
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(CoreError::InvalidRequestId);
        }
        Ok(Self(value))
    }

    /// Returns the identifier as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A minimal request envelope for future UI/model adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreRequest {
    pub id: RequestId,
    pub input: String,
}

/// A minimal response envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreResponse {
    pub request_id: RequestId,
    pub output: String,
}

/// Errors returned by the Core foundation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    InvalidRequestId,
    EmptyInput,
    ModelResponseMismatch,
    EmptyModelOutput,
    Cancelled,
    StreamRequestMismatch,
    StreamNotCompleted,
    StreamAlreadyCompleted,
}

/// Validates a request without invoking a model.
pub fn validate_request(request: &CoreRequest) -> Result<(), CoreError> {
    if request.input.trim().is_empty() {
        return Err(CoreError::EmptyInput);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_request_id() {
        let id = RequestId::new("req-001").expect("valid id");
        assert_eq!(id.as_str(), "req-001");
    }

    #[test]
    fn rejects_empty_request_id() {
        assert_eq!(RequestId::new(""), Err(CoreError::InvalidRequestId));
    }

    #[test]
    fn rejects_control_characters() {
        assert_eq!(RequestId::new("req\n001"), Err(CoreError::InvalidRequestId));
    }

    #[test]
    fn rejects_blank_input() {
        let request = CoreRequest {
            id: RequestId::new("req-001").expect("valid id"),
            input: "   ".to_owned(),
        };
        assert_eq!(validate_request(&request), Err(CoreError::EmptyInput));
    }

    #[test]
    fn accepts_non_blank_input() {
        let request = CoreRequest {
            id: RequestId::new("req-002").expect("valid id"),
            input: "Hello Gokyo".to_owned(),
        };
        assert_eq!(validate_request(&request), Ok(()));
    }
}
