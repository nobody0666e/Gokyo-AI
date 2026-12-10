//! Conversation orchestration for the Gokyo AI Core.
//!
//! The engine validates requests, delegates generation to a model adapter,
//! and verifies response envelopes and streaming events. It does not implement a model.

use crate::model::{CancellationToken, ModelAdapter, ModelEvent};
use crate::{validate_request, CoreError, CoreRequest, CoreResponse};

/// Coordinates request/response cycles with a configured model adapter.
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

    /// Processes a request through the streaming contract.
    ///
    /// The callback receives each validated text delta. The method returns
    /// the complete assembled response only after a valid completion event.
    pub fn process_stream(
        &self,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        mut on_delta: impl FnMut(&str),
    ) -> Result<CoreResponse, CoreError> {
        validate_request(request)?;
        if cancellation.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let mut output = String::new();
        let mut completed = false;

        self.model
            .generate_stream(request, cancellation, &mut |event| {
                if cancellation.is_cancelled() {
                    return Err(CoreError::Cancelled);
                }

                match event {
                    ModelEvent::TextDelta { request_id, text } => {
                        if request_id != request.id {
                            return Err(CoreError::StreamRequestMismatch);
                        }
                        if completed {
                            return Err(CoreError::StreamAlreadyCompleted);
                        }
                        output.push_str(&text);
                        on_delta(&text);
                    }
                    ModelEvent::Completed { request_id } => {
                        if request_id != request.id {
                            return Err(CoreError::StreamRequestMismatch);
                        }
                        if completed {
                            return Err(CoreError::StreamAlreadyCompleted);
                        }
                        completed = true;
                    }
                }

                Ok(())
            })?;

        if cancellation.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        if !completed {
            return Err(CoreError::StreamNotCompleted);
        }
        if output.trim().is_empty() {
            return Err(CoreError::EmptyModelOutput);
        }

        Ok(CoreResponse {
            request_id: request.id.clone(),
            output,
        })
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

    struct BrokenStreamModel;

    impl ModelAdapter for BrokenStreamModel {
        fn id(&self) -> &'static str {
            "broken-stream-model"
        }

        fn generate(&self, _request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            unreachable!("streaming test must use generate_stream")
        }

        fn generate_stream(
            &self,
            request: &CoreRequest,
            _cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), CoreError> {
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: "partial".to_owned(),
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

        assert_eq!(engine.process(&request()), Err(CoreError::EmptyModelOutput));
    }

    #[test]
    fn streams_and_assembles_a_valid_response() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "conversation-001",
            output: "streamed response",
        });
        let cancellation = CancellationToken::new();
        let mut received = String::new();

        let response = engine
            .process_stream(&request(), &cancellation, |delta| received.push_str(delta))
            .expect("valid streamed response");

        assert_eq!(received, "streamed response");
        assert_eq!(response.output, received);
    }

    struct ScriptedStreamModel {
        events: Vec<ModelEvent>,
    }

    impl ModelAdapter for ScriptedStreamModel {
        fn id(&self) -> &'static str {
            "scripted-stream-model"
        }

        fn generate(&self, _request: &CoreRequest) -> Result<CoreResponse, CoreError> {
            unreachable!("streaming tests must use generate_stream")
        }

        fn generate_stream(
            &self,
            _request: &CoreRequest,
            _cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), CoreError> {
            for event in self.events.iter().cloned() {
                emit(event)?;
            }
            Ok(())
        }
    }

    #[test]
    fn rejects_stream_events_for_another_request() {
        let engine = ConversationEngine::new(ScriptedStreamModel {
            events: vec![ModelEvent::TextDelta {
                request_id: RequestId::new("different-request").expect("valid id"),
                text: "wrong stream".to_owned(),
            }],
        });
        let cancellation = CancellationToken::new();

        assert_eq!(
            engine.process_stream(&request(), &cancellation, |_| {}),
            Err(CoreError::StreamRequestMismatch)
        );
    }

    #[test]
    fn rejects_events_after_stream_completion() {
        let request_id = RequestId::new("conversation-001").expect("valid id");
        let engine = ConversationEngine::new(ScriptedStreamModel {
            events: vec![
                ModelEvent::TextDelta {
                    request_id: request_id.clone(),
                    text: "done".to_owned(),
                },
                ModelEvent::Completed {
                    request_id: request_id.clone(),
                },
                ModelEvent::Completed { request_id },
            ],
        });
        let cancellation = CancellationToken::new();

        assert_eq!(
            engine.process_stream(&request(), &cancellation, |_| {}),
            Err(CoreError::StreamAlreadyCompleted)
        );
    }

    #[test]
    fn rejects_a_stream_that_never_completes() {
        let engine = ConversationEngine::new(BrokenStreamModel);
        let cancellation = CancellationToken::new();

        assert_eq!(
            engine.process_stream(&request(), &cancellation, |_| {}),
            Err(CoreError::StreamNotCompleted)
        );
    }

    #[test]
    fn rejects_a_request_cancelled_before_streaming() {
        let engine = ConversationEngine::new(MockModel {
            response_id: "conversation-001",
            output: "must not appear",
        });
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        assert_eq!(
            engine.process_stream(&request(), &cancellation, |_| {}),
            Err(CoreError::Cancelled)
        );
    }
}
