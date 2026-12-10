//! Conversation orchestration for the Gokyo AI Core.
//!
//! The engine validates requests, delegates generation to a model adapter,
//! and verifies the returned response envelope. It does not implement a model.

use crate::model::ModelAdapter;
use crate::{validate_request, CoreError, CoreRequest, CoreResponse};

/// Coordinates one request/response cycle with a configured model adapter.
pub struct ConversationEngine<M> {
    model: M,
}

impl<M: ModelAdapter> ConversationEngine<M> {
    /// Creates an engine backed by the supplied model adapter.
    pub fn new(model: M) -> Self {
        Self { model }
    }

    /// Returns the stable identifier of the configured model adapter.
    pub fn model_id(&self) -> &'static str {
        self.model.id()
    }

    /// Validates, executes, and verifies a single conversation request.
    pub fn process(&self, request: &CoreRequest) -> Result<CoreResponse, CoreError> {
        validate_request(request)?;

        let response = self.model.generate(request)?;

        if response.request_id != request.id {
            return Err(CoreError::ModelResponseMismatch);
        }

        if response.output.trim().is_empty() {
            return Err(CoreError::EmptyModelOutput);
        }

        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RequestId;

    struct MockModel {
        response_id: &'static str,
        output: &'static str,
    }

    impl ModelAdapter for MockModel {
        fn id(&self) -> &'static str {
            "mock-model"
        }

        fn generate(&self, _request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            Ok(CoreResponse {
                request_id: RequestId::new(self.response_id)?,
                output: self.output.to_owned(),
            })
        }
    }

    fn request() -> CoreRequest {
        CoreRequest {
            id: RequestId::new("conversation-001").expect("valid request id"),
            input: "Hello Gokyo".to_owned(),
        }
    }

    #[test]
    fn processes_and_returns_a_valid_model_response() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "conversation-001",
            output: "Hello from the test adapter.",
        });

        let response = engine.process(&request()).expect("valid response");

        assert_eq!(response.request_id.as_str(), "conversation-001");
        assert_eq!(response.output, "Hello from the test adapter.");
        assert_eq!(engine.model_id(), "mock-model");
    }

    #[test]
    fn rejects_blank_input_before_calling_the_model() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "conversation-001",
            output: "This must not be returned.",
        });
        let mut input = request();
        input.input = "   ".to_owned();

        assert_eq!(engine.process(&input), Err(CoreError::EmptyInput));
    }

    #[test]
    fn rejects_a_response_for_a_different_request() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "another-request",
            output: "Wrong conversation.",
        });

        assert_eq!(
            engine.process(&request()),
            Err(CoreError::ModelResponseMismatch)
        );
    }

    #[test]
    fn rejects_blank_model_output() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "conversation-001",
            output: "  \n ",
        });

        assert_eq!(
            engine.process(&request()),
            Err(CoreError::EmptyModelOutput)
        );
    }
}
