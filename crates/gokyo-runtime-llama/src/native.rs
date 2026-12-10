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
