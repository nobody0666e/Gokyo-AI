//! CPU-first native llama.cpp adapter with bounded raw-text generation.
//!
//! This initial path deliberately does not apply model chat templates or expose
//! configurable sampling parameters. Those require a richer request contract.

use std::num::NonZeroU32;
use std::path::PathBuf;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::sampling::LlamaSampler;

use gokyo_core::model::{CancellationToken, ModelEvent};
use gokyo_core::model_manager::{ModelFormat, ModelSpec, VerifiedArtifact};
use gokyo_core::runtime::{RuntimeError, RuntimeLoadOptions};
use gokyo_core::{CoreError, CoreRequest};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;

use crate::actor::RuntimeEngine;
use crate::staging::StagedArtifact;

struct LoadedModel {
    // Field order is deliberate: the model must be dropped before its staged file.
    model: LlamaModel,
    _staged: StagedArtifact,
    context_window: u32,
}

const MAX_GENERATION_TOKENS: u32 = 256;
const MAX_BATCH_TOKENS: u32 = 512;

fn append_utf8_piece(pending: &mut Vec<u8>, piece: &[u8]) -> Result<String, String> {
    pending.extend_from_slice(piece);
    match std::str::from_utf8(pending) {
        Ok(text) => {
            let decoded = text.to_owned();
            pending.clear();
            Ok(decoded)
        }
        Err(error) => {
            let valid_up_to = error.valid_up_to();
            if error.error_len().is_some() {
                return Err("model emitted invalid UTF-8".to_owned());
            }
            let decoded = std::str::from_utf8(&pending[..valid_up_to])
                .map_err(|_| "model emitted invalid UTF-8".to_owned())?
                .to_owned();
            pending.drain(..valid_up_to);
            Ok(decoded)
        }
    }
}

/// Concrete CPU-first llama.cpp engine.
///
/// Create one instance per process-level inference runtime. The backend API
/// enforces a process-global initialization singleton. The staging root must
/// already exist and be private to the application/user.
pub struct NativeLlamaEngine {
    // Drop is implemented to release the model and staged file before backend.
    backend: Option<LlamaBackend>,
    loaded: Option<(String, LoadedModel)>,
    staging_root: PathBuf,
}

impl NativeLlamaEngine {
    /// Creates an engine that stages verified artifacts under `staging_root`.
    pub fn new(staging_root: impl Into<PathBuf>) -> Self {
        Self {
            backend: None,
            loaded: None,
            staging_root: staging_root.into(),
        }
    }
}

impl RuntimeEngine for NativeLlamaEngine {
    fn load(
        &mut self,
        spec: ModelSpec,
        artifact: VerifiedArtifact,
        options: RuntimeLoadOptions,
    ) -> Result<(), RuntimeError> {
        if self.loaded.is_some() {
            return Err(RuntimeError::LoadFailed(
                "this runtime already has a loaded model; unload it first".to_owned(),
            ));
        }
        if spec.format != ModelFormat::Gguf
            || options.context_window == 0
            || options.context_window > spec.context_window
            || options.memory_budget_bytes == 0
            || options.allow_gpu
        {
            return Err(RuntimeError::InvalidLoadOptions);
        }
        // This is only a hard lower-bound check: tensor mappings, context KV
        // cache, and runtime overhead can exceed the artifact file size.
        if spec.size_bytes > options.memory_budget_bytes {
            return Err(RuntimeError::ResourceLimitExceeded);
        }
        spec.validate().map_err(|error| {
            RuntimeError::LoadFailed(format!("invalid model metadata: {error:?}"))
        })?;

        // llama-cpp-2 accepts a path, so stage from the exact verified handle.
        // The staged file remains owned until after the native model is dropped.
        let staged =
            StagedArtifact::from_verified(artifact, &self.staging_root).map_err(|error| {
                RuntimeError::LoadFailed(format!("secure staging failed: {error:?}"))
            })?;

        if self.backend.is_none() {
            let backend = LlamaBackend::init().map_err(|error| {
                RuntimeError::BackendUnavailable(format!(
                    "llama backend initialization failed: {error:?}"
                ))
            })?;
            self.backend = Some(backend);
        }

        let backend = self.backend.as_ref().expect("backend initialized above");
        // Force CPU-only loading for this first native slice. GPU selection
        // requires separately validated device discovery and memory budgeting.
        let model_params = LlamaModelParams::default().with_n_gpu_layers(0);
        let model =
            LlamaModel::load_from_file(backend, staged.path(), &model_params).map_err(|error| {
                RuntimeError::LoadFailed(format!("GGUF model load failed: {error:?}"))
            })?;

        self.loaded = Some((
            spec.id,
            LoadedModel {
                model,
                _staged: staged,
                context_window: options.context_window,
            },
        ));
        Ok(())
    }

    fn unload(&mut self, model_id: &str) -> Result<(), RuntimeError> {
        match self.loaded.as_ref() {
            Some((loaded_id, _)) if loaded_id == model_id => {
                // LoadedModel field order drops LlamaModel before StagedArtifact.
                drop(self.loaded.take());
                Ok(())
            }
            Some((loaded_id, _)) => Err(RuntimeError::UnloadFailed(format!(
                "requested model {model_id:?}, but {loaded_id:?} is loaded"
            ))),
            None => Err(RuntimeError::UnloadFailed(
                "no model is currently loaded".to_owned(),
            )),
        }
    }

    fn generate_stream(
        &mut self,
        model_id: &str,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), RuntimeError> {
        let (loaded_id, loaded) = self.loaded.as_mut().ok_or_else(|| {
            RuntimeError::InferenceFailed("no model is currently loaded".to_owned())
        })?;
        if loaded_id != model_id {
            return Err(RuntimeError::InferenceFailed(format!(
                "requested model {model_id:?}, but {loaded_id:?} is loaded"
            )));
        }
        if request.input.trim().is_empty() {
            return Err(RuntimeError::InferenceFailed(
                "prompt must not be empty".to_owned(),
            ));
        }
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Cancelled);
        }

        let backend = self.backend.as_ref().ok_or_else(|| {
            RuntimeError::BackendUnavailable("native backend is not initialized".to_owned())
        })?;
        let vocab = loaded.model.vocab();
        // Treat user text literally. Special/control token spellings in input
        // are not parsed as control tokens in this raw-text adapter.
        let prompt_tokens = vocab.tokenize(request.input.as_bytes(), true, false);
        if prompt_tokens.is_empty() {
            return Err(RuntimeError::InferenceFailed(
                "prompt tokenization produced no tokens".to_owned(),
            ));
        }
        if prompt_tokens.len() >= loaded.context_window as usize {
            return Err(RuntimeError::ResourceLimitExceeded);
        }

        let batch_capacity = loaded.context_window.clamp(1, MAX_BATCH_TOKENS);
        let context_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(loaded.context_window))
            .with_n_batch(batch_capacity);
        let mut context = loaded
            .model
            .new_context(backend, context_params)
            .map_err(|error| {
                RuntimeError::InferenceFailed(format!("context creation failed: {error:?}"))
            })?;

        // Feed the prompt in bounded batches while preserving absolute positions.
        let mut batch = LlamaBatch::new(batch_capacity as usize, 1);
        for (position, token) in prompt_tokens.iter().enumerate() {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            batch
                .add(
                    *token,
                    position as i32,
                    &[0],
                    position + 1 == prompt_tokens.len(),
                )
                .map_err(|error| {
                    RuntimeError::InferenceFailed(format!("prompt batch rejected: {error:?}"))
                })?;
            if batch.n_tokens() as u32 == batch_capacity || position + 1 == prompt_tokens.len() {
                context.decode(&mut batch).map_err(|error| {
                    RuntimeError::InferenceFailed(format!("prompt decode failed: {error:?}"))
                })?;
                batch.clear();
            }
        }

        let mut sampler = LlamaSampler::chain_simple([LlamaSampler::dist(42)]);
        let max_new_tokens = MAX_GENERATION_TOKENS.min(
            loaded
                .context_window
                .saturating_sub(prompt_tokens.len() as u32),
        );
        let mut pending_utf8 = Vec::new();

        for generated in 0..max_new_tokens {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }

            let token = sampler.sample(&context, -1);
            if vocab.is_eog(token) {
                break;
            }

            let piece = vocab.token_to_piece(token, false, None);
            let decoded = append_utf8_piece(&mut pending_utf8, &piece).map_err(|error| {
                RuntimeError::InferenceFailed(format!("token decoding failed: {error}"))
            })?;
            if !decoded.is_empty() {
                emit(ModelEvent::TextDelta {
                    request_id: request.id.clone(),
                    text: decoded,
                })
                .map_err(|error| {
                    RuntimeError::InferenceFailed(format!("stream consumer failed: {error:?}"))
                })?;
            }

            // The sampled token must be decoded before the next token can be sampled.
            if generated + 1 < max_new_tokens {
                let position = prompt_tokens.len() as u32 + generated;
                batch.clear();
                batch
                    .add(token, position as i32, &[0], true)
                    .map_err(|error| {
                        RuntimeError::InferenceFailed(format!(
                            "generation batch rejected: {error:?}"
                        ))
                    })?;
                context.decode(&mut batch).map_err(|error| {
                    RuntimeError::InferenceFailed(format!("generation decode failed: {error:?}"))
                })?;
            }
        }

        if !pending_utf8.is_empty() {
            return Err(RuntimeError::InferenceFailed(
                "generation ended with an incomplete UTF-8 sequence".to_owned(),
            ));
        }
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Cancelled);
        }

        emit(ModelEvent::Completed {
            request_id: request.id.clone(),
        })
        .map_err(|error| {
            RuntimeError::InferenceFailed(format!("completion event rejected: {error:?}"))
        })?;
        Ok(())
    }
}

impl Drop for NativeLlamaEngine {
    fn drop(&mut self) {
        // Explicit ordering: model -> staged artifact -> backend.
        drop(self.loaded.take());
        drop(self.backend.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model_manager::open_verified_artifact;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (PathBuf, PathBuf, ModelSpec, VerifiedArtifact) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gokyo-native-loader-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create test root");
        let source = root.join("fixture.gguf");
        let bytes = b"not-a-real-model-file";
        fs::write(&source, bytes).expect("write test artifact");
        let spec = ModelSpec {
            id: "native-fixture".to_owned(),
            display_name: "Native fixture".to_owned(),
            artifact_path: source,
            format: ModelFormat::Gguf,
            size_bytes: bytes.len() as u64,
            context_window: 128,
            license: "test-only".to_owned(),
            checksum_sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        };
        let artifact = open_verified_artifact(&spec).expect("verify test artifact");
        (root.clone(), root, spec, artifact)
    }

    fn options() -> RuntimeLoadOptions {
        RuntimeLoadOptions {
            context_window: 128,
            memory_budget_bytes: 1024 * 1024,
            allow_gpu: false,
        }
    }

    #[test]
    fn utf8_decoder_retains_incomplete_multibyte_sequences() {
        let mut pending = Vec::new();
        assert_eq!(append_utf8_piece(&mut pending, &[0xD8, 0xA7]).unwrap(), "ا");
        assert!(pending.is_empty());

        assert_eq!(append_utf8_piece(&mut pending, &[0xF0, 0x9F]).unwrap(), "");
        assert_eq!(pending, [0xF0, 0x9F]);
        assert_eq!(
            append_utf8_piece(&mut pending, &[0x8C, 0x8D]).unwrap(),
            "🌍"
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn utf8_decoder_rejects_invalid_sequences() {
        let mut pending = Vec::new();
        assert!(append_utf8_piece(&mut pending, &[0xFF]).is_err());
    }

    #[test]
    fn rejects_gpu_request_before_native_backend_initialization() {
        let (root, staging_root, spec, artifact) = fixture();
        let mut engine = NativeLlamaEngine::new(staging_root);
        let mut load_options = options();
        load_options.allow_gpu = true;

        let result = engine.load(spec, artifact, load_options);

        assert_eq!(result, Err(RuntimeError::InvalidLoadOptions));
        assert!(engine.backend.is_none());
        assert!(engine.loaded.is_none());
        assert_eq!(fs::read_dir(&root).expect("read test root").count(), 1);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn rejects_context_window_above_model_metadata_before_staging() {
        let (root, staging_root, spec, artifact) = fixture();
        let mut engine = NativeLlamaEngine::new(staging_root);
        let mut load_options = options();
        load_options.context_window = 129;

        let result = engine.load(spec, artifact, load_options);

        assert_eq!(result, Err(RuntimeError::InvalidLoadOptions));
        assert!(engine.backend.is_none());
        assert!(engine.loaded.is_none());
        assert_eq!(fs::read_dir(&root).expect("read test root").count(), 1);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn rejects_artifact_larger_than_declared_memory_budget() {
        let (root, staging_root, spec, artifact) = fixture();
        let mut engine = NativeLlamaEngine::new(staging_root);
        let mut load_options = options();
        load_options.memory_budget_bytes = 1;

        let result = engine.load(spec, artifact, load_options);

        assert_eq!(result, Err(RuntimeError::ResourceLimitExceeded));
        assert!(engine.backend.is_none());
        assert!(engine.loaded.is_none());
        assert_eq!(fs::read_dir(&root).expect("read test root").count(), 1);
        fs::remove_dir_all(root).expect("remove test root");
    }
}
