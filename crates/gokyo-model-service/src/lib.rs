//! Application-level orchestration for approved local model releases.
//!
//! This crate joins the persistent trust registry to the runtime boundary.
//! It does not download models or authenticate reviewers; it only permits
//! runtime loading after the registry's approval and local integrity gates pass.

pub mod session;
pub mod task_manager;

use std::path::Path;
use std::sync::Arc;

use gokyo_core::model::{CancellationToken, ModelEvent};
use gokyo_core::runtime::{LocalModelRuntime, RuntimeError, RuntimeLoadOptions};
use gokyo_core::{CoreError, CoreRequest};
use gokyo_registry_store::{SqliteModelRegistry, StoreError};
use session::{GenerationSession, SessionConfigError};
use task_manager::GenerationTaskManager;

/// Failures while resolving and loading an approved model release.
#[derive(Debug)]
pub enum ModelLoadError {
    Registry(StoreError),
    Runtime(RuntimeError),
}

impl From<StoreError> for ModelLoadError {
    fn from(error: StoreError) -> Self {
        Self::Registry(error)
    }
}

/// Connects approved registry releases to a concrete local inference runtime.
pub struct ModelLoadService<R> {
    registry: SqliteModelRegistry,
    runtime: Arc<R>,
}

#[cfg(feature = "native-llama")]
use std::path::PathBuf;

#[cfg(feature = "native-llama")]
use gokyo_core::model_manager::ModelFormat;
#[cfg(feature = "native-llama")]
use gokyo_core::runtime::RuntimeCapabilities;
#[cfg(feature = "native-llama")]
use gokyo_runtime_llama::{NativeLlamaEngine, RuntimeActor};

#[cfg(feature = "native-llama")]
impl ModelLoadService<RuntimeActor> {
    /// Creates the concrete CPU-only llama.cpp runtime.
    ///
    /// The optional native-llama feature must be enabled. The staging
    /// directory must already exist and be private to the application user.
    pub fn with_native_llama(
        registry: SqliteModelRegistry,
        staging_root: impl Into<PathBuf>,
    ) -> Result<Self, ModelLoadError> {
        let capabilities = RuntimeCapabilities {
            supported_formats: vec![ModelFormat::Gguf],
            streaming: true,
            cooperative_cancellation: true,
            gpu_acceleration: false,
        };
        let runtime = RuntimeActor::new(NativeLlamaEngine::new(staging_root), capabilities)
            .map_err(ModelLoadError::Runtime)?;
        Ok(Self {
            registry,
            runtime: Arc::new(runtime),
        })
    }
}

impl<R: LocalModelRuntime + 'static> ModelLoadService<R> {
    /// Creates a service around the persistent registry and runtime facade.
    pub fn new(registry: SqliteModelRegistry, runtime: R) -> Self {
        Self {
            registry,
            runtime: Arc::new(runtime),
        }
    }

    /// Verifies and loads one approved release.
    ///
    /// The registry supplies both the runtime specification and the already
    /// verified open file handle. No caller-provided model metadata is trusted.
    pub fn load_release(
        &self,
        model_id: &str,
        release_version: &str,
        artifact_path: impl AsRef<Path>,
        options: RuntimeLoadOptions,
    ) -> Result<(), ModelLoadError> {
        let release = self.registry.open_verified_release(
            model_id,
            release_version,
            artifact_path,
            options.context_window,
        )?;
        self.runtime
            .load(&release.spec, release.artifact, &options)
            .map_err(ModelLoadError::Runtime)
    }

    /// Creates a bounded generation session for a model already loaded here.
    ///
    /// The session shares the exact same runtime instance, so generation and
    /// unload operations remain serialized by the runtime's ownership policy.
    pub fn generation_session(
        &self,
        model_id: impl Into<String>,
        queue_capacity: usize,
    ) -> Result<GenerationSession<R>, SessionConfigError> {
        GenerationSession::new(Arc::clone(&self.runtime), model_id, queue_capacity)
    }

    /// Creates a bounded task manager for the selected loaded model.
    ///
    /// The manager owns stable task IDs and limits concurrent retained tasks.
    /// It shares this service's runtime instance with the generated sessions.
    pub fn task_manager(
        &self,
        model_id: impl Into<String>,
        queue_capacity: usize,
    ) -> Result<GenerationTaskManager<R>, SessionConfigError> {
        let session = self.generation_session(model_id, queue_capacity)?;
        Ok(GenerationTaskManager::new(session))
    }

    /// Streams generation synchronously from a model that has already been loaded.
    /// Cancellation is cooperative and forwarded to the concrete runtime.
    pub fn generate_stream(
        &self,
        model_id: &str,
        request: &CoreRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
    ) -> Result<(), ModelLoadError> {
        self.runtime
            .generate_stream(model_id, request, cancellation, emit)
            .map_err(ModelLoadError::Runtime)
    }

    /// Unloads the named model through the same runtime boundary.
    pub fn unload(&self, model_id: &str) -> Result<(), ModelLoadError> {
        self.runtime
            .unload(model_id)
            .map_err(ModelLoadError::Runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model::{CancellationToken, ModelEvent};
    use gokyo_core::model_manager::{ModelFormat, ModelSpec};
    use gokyo_core::model_registry::{ModelReleaseRecord, ModelReviewState, RedistributionStatus};
    use gokyo_core::runtime::RuntimeCapabilities;
    use gokyo_core::{CoreError, CoreRequest, RequestId};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::io::Read;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    type LoadedState = Arc<Mutex<Option<(String, Vec<u8>)>>>;

    struct FakeRuntime {
        loaded: LoadedState,
    }

    impl LocalModelRuntime for FakeRuntime {
        fn id(&self) -> &'static str {
            "test-runtime"
        }

        fn capabilities(&self) -> RuntimeCapabilities {
            RuntimeCapabilities {
                supported_formats: vec![ModelFormat::Gguf],
                streaming: true,
                cooperative_cancellation: true,
                gpu_acceleration: false,
            }
        }

        fn load(
            &self,
            spec: &ModelSpec,
            artifact: gokyo_core::model_manager::VerifiedArtifact,
            _options: &RuntimeLoadOptions,
        ) -> Result<(), RuntimeError> {
            let mut file = artifact.into_file();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .map_err(|error| RuntimeError::LoadFailed(error.to_string()))?;
            *self.loaded.lock().expect("loaded lock") = Some((spec.id.clone(), bytes));
            Ok(())
        }

        fn unload(&self, model_id: &str) -> Result<(), RuntimeError> {
            let mut loaded = self.loaded.lock().expect("loaded lock");
            if loaded.as_ref().map(|(id, _)| id.as_str()) != Some(model_id) {
                return Err(RuntimeError::UnloadFailed("model not loaded".to_owned()));
            }
            *loaded = None;
            Ok(())
        }

        fn generate_stream(
            &self,
            model_id: &str,
            request: &CoreRequest,
            cancellation: &CancellationToken,
            emit: &mut dyn FnMut(ModelEvent) -> Result<(), CoreError>,
        ) -> Result<(), RuntimeError> {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            emit(ModelEvent::TextDelta {
                request_id: request.id.clone(),
                text: format!("generated by {model_id}"),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            emit(ModelEvent::Completed {
                request_id: request.id.clone(),
            })
            .map_err(|error| RuntimeError::InferenceFailed(format!("{error:?}")))?;
            Ok(())
        }
    }

    fn setup(approved: bool) -> (SqliteModelRegistry, PathBuf, LoadedState) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "gokyo-model-service-{}-{nonce}-{id}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create test directory");
        let path = root.join("tiny.gguf");
        let bytes = b"test-model-artifact";
        fs::write(&path, bytes).expect("write model fixture");

        let record = ModelReleaseRecord {
            model_id: "example-tiny".to_owned(),
            display_name: "Example Tiny".to_owned(),
            publisher: "Example Publisher".to_owned(),
            source_uri: "https://example.org/models/tiny".to_owned(),
            release_version: "1.0.0".to_owned(),
            artifact_filename: "tiny.gguf".to_owned(),
            size_bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            license_id: Some("Apache-2.0".to_owned()),
            license_uri: Some("https://example.org/license".to_owned()),
            redistribution: RedistributionStatus::Allowed,
            intended_use: "inference".to_owned(),
            provenance_evidence: vec!["https://example.org/releases/1.0.0".to_owned()],
            review_state: ModelReviewState::Discovered,
        };
        let mut registry = SqliteModelRegistry::open_in_memory().expect("open registry");
        registry
            .register_discovered(record)
            .expect("register model");
        registry
            .set_review_state("example-tiny", "1.0.0", ModelReviewState::UnderReview)
            .expect("start review");
        if approved {
            registry
                .set_review_state("example-tiny", "1.0.0", ModelReviewState::Approved)
                .expect("approve release");
        }
        let loaded = Arc::new(Mutex::new(None));
        (registry, path, loaded)
    }

    fn options() -> RuntimeLoadOptions {
        RuntimeLoadOptions {
            context_window: 128,
            memory_budget_bytes: 1024 * 1024,
            allow_gpu: false,
        }
    }

    #[test]
    fn approved_release_flows_from_registry_into_runtime() {
        let (registry, path, loaded) = setup(true);
        let service = ModelLoadService::new(
            registry,
            FakeRuntime {
                loaded: Arc::clone(&loaded),
            },
        );

        service
            .load_release("example-tiny", "1.0.0", &path, options())
            .expect("load approved release");

        assert_eq!(
            loaded.lock().expect("loaded lock").as_ref(),
            Some(&("example-tiny".to_owned(), b"test-model-artifact".to_vec()))
        );
        service.unload("example-tiny").expect("unload model");
        assert!(loaded.lock().expect("loaded lock").is_none());
        fs::remove_dir_all(path.parent().expect("test directory")).expect("remove test directory");
    }

    #[test]
    fn service_forwards_streamed_generation_events() {
        let (registry, path, loaded) = setup(true);
        let service = ModelLoadService::new(
            registry,
            FakeRuntime {
                loaded: Arc::clone(&loaded),
            },
        );
        service
            .load_release("example-tiny", "1.0.0", &path, options())
            .expect("load approved release");

        let request = CoreRequest {
            id: RequestId::new("service-stream").expect("valid request id"),
            input: "hello".to_owned(),
        };
        let cancellation = CancellationToken::new();
        let mut output = String::new();
        let mut completed = false;
        service
            .generate_stream("example-tiny", &request, &cancellation, &mut |event| {
                match event {
                    ModelEvent::TextDelta { text, .. } => output.push_str(&text),
                    ModelEvent::Completed { .. } => completed = true,
                }
                Ok(())
            })
            .expect("stream through model service");

        assert_eq!(output, "generated by example-tiny");
        assert!(completed);
        service.unload("example-tiny").expect("unload model");
        fs::remove_dir_all(path.parent().expect("test directory")).expect("remove test directory");
    }

    #[test]
    fn generation_session_uses_the_service_runtime() {
        let (registry, path, loaded) = setup(true);
        let service = ModelLoadService::new(
            registry,
            FakeRuntime {
                loaded: Arc::clone(&loaded),
            },
        );
        service
            .load_release("example-tiny", "1.0.0", &path, options())
            .expect("load approved release");

        let session = service
            .generation_session("example-tiny", 8)
            .expect("create generation session");
        let request = CoreRequest {
            id: RequestId::new("session-integration").expect("valid request ID"),
            input: "hello".to_owned(),
        };
        let task = session.start(request).expect("start generation");
        let mut output = String::new();
        loop {
            match task.recv().expect("task channel remains open") {
                session::GenerationUpdate::Delta { text, .. } => output.push_str(&text),
                session::GenerationUpdate::Finished { result, .. } => {
                    result.expect("generation succeeds");
                    break;
                }
            }
        }
        task.join().expect("generation worker did not panic");
        assert_eq!(output, "generated by example-tiny");

        service.unload("example-tiny").expect("unload model");
        fs::remove_dir_all(path.parent().expect("test directory")).expect("remove test directory");
    }

    #[test]
    fn service_task_manager_runs_generation_and_releases_task_slots() {
        let (registry, path, loaded) = setup(true);
        let service = ModelLoadService::new(
            registry,
            FakeRuntime {
                loaded: Arc::clone(&loaded),
            },
        );
        service
            .load_release("example-tiny", "1.0.0", &path, options())
            .expect("load approved release");

        let manager = service
            .task_manager("example-tiny", 8)
            .expect("create task manager");
        let request = CoreRequest {
            id: RequestId::new("service-task-manager").expect("valid request ID"),
            input: "hello".to_owned(),
        };
        let task_id = manager.start(request).expect("start managed generation");
        let mut output = String::new();
        loop {
            match manager.next_update(task_id).expect("receive task update") {
                session::GenerationUpdate::Delta { text, .. } => output.push_str(&text),
                session::GenerationUpdate::Finished { result, .. } => {
                    result.expect("generation succeeds");
                    break;
                }
            }
        }
        manager.remove(task_id).expect("release completed task");
        assert_eq!(manager.task_count().expect("task count"), 0);
        assert_eq!(output, "generated by example-tiny");

        service.unload("example-tiny").expect("unload model");
        fs::remove_dir_all(path.parent().expect("test directory"))
            .expect("remove test directory");
    }

    #[test]
    fn unapproved_release_never_reaches_runtime() {
        let (registry, path, loaded) = setup(false);
        let service = ModelLoadService::new(
            registry,
            FakeRuntime {
                loaded: Arc::clone(&loaded),
            },
        );

        let result = service.load_release("example-tiny", "1.0.0", &path, options());

        assert!(matches!(
            result,
            Err(ModelLoadError::Registry(StoreError::ModelNotApproved))
        ));
        assert!(loaded.lock().expect("loaded lock").is_none());
        fs::remove_dir_all(path.parent().expect("test directory")).expect("remove test directory");
    }
}
