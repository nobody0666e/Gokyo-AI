//! First native llama.cpp integration slice: verified GGUF staging and model loading.
//!
//! Generation remains intentionally unavailable until tokenization, context,
//! batching, sampler, and cancellation behavior have dedicated tests.

use std::path::PathBuf;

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
    _model: LlamaModel,
    _staged: StagedArtifact,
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
                _model: model,
                _staged: staged,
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
        _request: &CoreRequest,
        _cancellation: &CancellationToken,
        _emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), RuntimeError> {
        match self.loaded.as_ref() {
            Some((loaded_id, _)) if loaded_id == model_id => Err(RuntimeError::InferenceFailed(
                "native model loading is implemented; token generation is not enabled yet"
                    .to_owned(),
            )),
            Some((loaded_id, _)) => Err(RuntimeError::InferenceFailed(format!(
                "requested model {model_id:?}, but {loaded_id:?} is loaded"
            ))),
            None => Err(RuntimeError::InferenceFailed(
                "no model is currently loaded".to_owned(),
            )),
        }
    }
}

impl Drop for NativeLlamaEngine {
    fn drop(&mut self) {
        // Explicit ordering: model -> staged artifact -> backend.
        drop(self.loaded.take());
        drop(self.backend.take());
    }
}
