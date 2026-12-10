//! Local model catalog and lifecycle metadata.
//!
//! This module validates model descriptions and tracks intended lifecycle
//! state. It does not inspect model files, allocate memory, or load inference
//! backends; those responsibilities belong to a concrete runtime.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

/// Supported local model artifact formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFormat {
    /// GGUF artifacts intended for compatible llama.cpp-based runtimes.
    Gguf,
}

/// Descriptive metadata for a local model artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSpec {
    /// Stable, machine-readable identifier.
    pub id: String,
    /// Human-readable model name.
    pub display_name: String,
    /// Local path to the model artifact.
    pub artifact_path: PathBuf,
    /// Artifact format.
    pub format: ModelFormat,
    /// Artifact size in bytes, as declared by the importer.
    pub size_bytes: u64,
    /// Maximum context window supported by this model configuration.
    pub context_window: u32,
    /// License identifier or a human-readable license reference.
    pub license: String,
    /// Optional SHA-256 digest represented as 64 hexadecimal characters.
    pub checksum_sha256: Option<String>,
}

impl ModelSpec {
    /// Validates metadata without opening or trusting the artifact on disk.
    pub fn validate(&self) -> Result<(), ModelManagerError> {
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "-_.".contains(ch))
        {
            return Err(ModelManagerError::InvalidId);
        }

        if self.display_name.trim().is_empty() {
            return Err(ModelManagerError::InvalidDisplayName);
        }
        if self.artifact_path.as_os_str().is_empty() {
            return Err(ModelManagerError::InvalidArtifactPath);
        }

        match self.format {
            ModelFormat::Gguf => {
                let is_gguf = self
                    .artifact_path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"));
                if !is_gguf {
                    return Err(ModelManagerError::UnsupportedArtifactFormat);
                }
            }
        }

        if self.size_bytes == 0 {
            return Err(ModelManagerError::InvalidArtifactSize);
        }
        if self.context_window == 0 {
            return Err(ModelManagerError::InvalidContextWindow);
        }
        if self.license.trim().is_empty() {
            return Err(ModelManagerError::MissingLicense);
        }

        if let Some(checksum) = &self.checksum_sha256 {
            if checksum.len() != 64 || !checksum.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(ModelManagerError::InvalidChecksum);
            }
        }

        Ok(())
    }
}

/// Result of verifying a model artifact against its registered metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactVerification {
    /// Actual size read from the opened file.
    pub size_bytes: u64,
    /// Lowercase SHA-256 digest of the file contents.
    pub checksum_sha256: String,
}

/// An opened artifact whose contents matched the registered size and checksum.
///
/// The owned file handle lets a runtime consume the same opened file that was
/// verified, rather than reopening a path that may have been replaced.
pub struct VerifiedArtifact {
    file: File,
    /// Integrity details established during verification.
    pub verification: ArtifactVerification,
}

impl VerifiedArtifact {
    /// Transfers the verified open file handle to a runtime implementation.
    pub fn into_file(self) -> File {
        self.file
    }
}

/// Opens and verifies an artifact, retaining the exact verified file handle.
pub fn open_verified_artifact(
    spec: &ModelSpec,
) -> Result<VerifiedArtifact, ModelManagerError> {
    spec.validate()?;

    let expected_checksum = spec
        .checksum_sha256
        .as_deref()
        .ok_or(ModelManagerError::MissingChecksum)?;

    let mut file = File::open(&spec.artifact_path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ModelManagerError::ArtifactNotFound
        } else {
            ModelManagerError::ArtifactIo(error.to_string())
        }
    })?;

    let metadata = file
        .metadata()
        .map_err(|error| ModelManagerError::ArtifactIo(error.to_string()))?;
    if !metadata.is_file() {
        return Err(ModelManagerError::ArtifactNotRegularFile);
    }

    let actual_size = metadata.len();
    if actual_size != spec.size_bytes {
        return Err(ModelManagerError::ArtifactSizeMismatch {
            expected: spec.size_bytes,
            actual: actual_size,
        });
    }

    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let bytes_read = file
            .read(&mut buffer)
            .map_err(|error| ModelManagerError::ArtifactIo(error.to_string()))?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }

    let actual_checksum = format!("{:x}", hasher.finalize());
    if !actual_checksum.eq_ignore_ascii_case(expected_checksum) {
        return Err(ModelManagerError::ChecksumMismatch);
    }

    file.seek(SeekFrom::Start(0))
        .map_err(|error| ModelManagerError::ArtifactIo(error.to_string()))?;

    Ok(VerifiedArtifact {
        file,
        verification: ArtifactVerification {
            size_bytes: actual_size,
            checksum_sha256: actual_checksum,
        },
    })
}

/// Verifies an artifact and returns its integrity metadata.
pub fn verify_artifact(spec: &ModelSpec) -> Result<ArtifactVerification, ModelManagerError> {
    open_verified_artifact(spec).map(|artifact| artifact.verification)
}

/// Tracked lifecycle state for a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStatus {
    /// Metadata is registered; no inference runtime has loaded the model.
    Registered,
    /// A runtime has confirmed that this model is loaded.
    Loaded,
    /// A runtime reported a load or execution-related failure.
    Failed(String),
}

/// Errors returned by the local model catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelManagerError {
    InvalidId,
    InvalidDisplayName,
    InvalidArtifactPath,
    UnsupportedArtifactFormat,
    InvalidArtifactSize,
    InvalidContextWindow,
    MissingLicense,
    InvalidChecksum,
    MissingChecksum,
    ArtifactNotFound,
    ArtifactNotRegularFile,
    ArtifactIo(String),
    ArtifactSizeMismatch { expected: u64, actual: u64 },
    ChecksumMismatch,
    DuplicateModel,
    UnknownModel,
    InvalidStateTransition,
}

/// In-memory catalog for local model metadata and lifecycle state.
#[derive(Debug, Default)]
pub struct ModelManager {
    models: BTreeMap<String, (ModelSpec, ModelStatus)>,
}

impl ModelManager {
    /// Creates an empty model catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates and registers a model without loading its artifact.
    pub fn register(&mut self, spec: ModelSpec) -> Result<(), ModelManagerError> {
        spec.validate()?;
        if self.models.contains_key(&spec.id) {
            return Err(ModelManagerError::DuplicateModel);
        }

        self.models
            .insert(spec.id.clone(), (spec, ModelStatus::Registered));
        Ok(())
    }

    /// Returns the registered model metadata.
    pub fn get(&self, id: &str) -> Option<&ModelSpec> {
        self.models.get(id).map(|(spec, _)| spec)
    }

    /// Returns the current lifecycle state of a registered model.
    pub fn status(&self, id: &str) -> Option<&ModelStatus> {
        self.models.get(id).map(|(_, status)| status)
    }

    /// Records that an external runtime successfully loaded the model.
    pub fn mark_loaded(&mut self, id: &str) -> Result<(), ModelManagerError> {
        let (_, status) = self
            .models
            .get_mut(id)
            .ok_or(ModelManagerError::UnknownModel)?;

        if *status != ModelStatus::Registered {
            return Err(ModelManagerError::InvalidStateTransition);
        }

        *status = ModelStatus::Loaded;
        Ok(())
    }

    /// Records that an external runtime released a loaded model.
    pub fn mark_unloaded(&mut self, id: &str) -> Result<(), ModelManagerError> {
        let (_, status) = self
            .models
            .get_mut(id)
            .ok_or(ModelManagerError::UnknownModel)?;

        if *status != ModelStatus::Loaded {
            return Err(ModelManagerError::InvalidStateTransition);
        }

        *status = ModelStatus::Registered;
        Ok(())
    }

    /// Records a failure reported by an external runtime.
    pub fn mark_failed(
        &mut self,
        id: &str,
        reason: impl Into<String>,
    ) -> Result<(), ModelManagerError> {
        let (_, status) = self
            .models
            .get_mut(id)
            .ok_or(ModelManagerError::UnknownModel)?;
        *status = ModelStatus::Failed(reason.into());
        Ok(())
    }

    /// Returns the number of registered models.
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// Returns whether the catalog contains no models.
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ModelSpec {
        ModelSpec {
            id: "tiny-instruct-q4".to_owned(),
            display_name: "Tiny Instruct Q4".to_owned(),
            artifact_path: PathBuf::from("models/tiny-instruct-q4.gguf"),
            format: ModelFormat::Gguf,
            size_bytes: 1024,
            context_window: 2048,
            license: "Apache-2.0".to_owned(),
            checksum_sha256: Some("a".repeat(64)),
        }
    }

    fn write_test_artifact(contents: &[u8]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "gokyo-model-verifier-{}-{id}.gguf",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write temporary model artifact");
        path
    }

    #[test]
    fn verified_artifact_retains_open_file_handle_at_start() {
        use std::io::Read;

        let path = write_test_artifact(b"abc");
        let mut model = spec();
        model.artifact_path = path.clone();
        model.size_bytes = 3;
        model.checksum_sha256 =
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned());

        let artifact = open_verified_artifact(&model).expect("artifact must verify");
        let mut file = artifact.into_file();
        let mut contents = Vec::new();
        file.read_to_end(&mut contents)
            .expect("read from verified handle");
        assert_eq!(contents, b"abc");
        std::fs::remove_file(path).expect("remove temporary artifact");
    }

    #[test]
    fn verifies_artifact_size_and_sha256() {
        let path = write_test_artifact(b"abc");
        let mut model = spec();
        model.artifact_path = path.clone();
        model.size_bytes = 3;
        model.checksum_sha256 =
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned());

        let result = verify_artifact(&model).expect("artifact must verify");
        assert_eq!(result.size_bytes, 3);
        assert_eq!(
            result.checksum_sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::remove_file(path).expect("remove temporary artifact");
    }

    #[test]
    fn rejects_artifact_with_wrong_checksum() {
        let path = write_test_artifact(b"abc");
        let mut model = spec();
        model.artifact_path = path.clone();
        model.size_bytes = 3;
        model.checksum_sha256 = Some("0".repeat(64));

        assert_eq!(
            verify_artifact(&model),
            Err(ModelManagerError::ChecksumMismatch)
        );
        std::fs::remove_file(path).expect("remove temporary artifact");
    }

    #[test]
    fn rejects_artifact_with_wrong_size() {
        let path = write_test_artifact(b"abc");
        let mut model = spec();
        model.artifact_path = path.clone();
        model.size_bytes = 4;
        model.checksum_sha256 =
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned());

        assert_eq!(
            verify_artifact(&model),
            Err(ModelManagerError::ArtifactSizeMismatch {
                expected: 4,
                actual: 3
            })
        );
        std::fs::remove_file(path).expect("remove temporary artifact");
    }

    #[test]
    fn requires_checksum_for_artifact_verification() {
        let path = write_test_artifact(b"abc");
        let mut model = spec();
        model.artifact_path = path.clone();
        model.size_bytes = 3;
        model.checksum_sha256 = None;

        assert_eq!(
            verify_artifact(&model),
            Err(ModelManagerError::MissingChecksum)
        );
        std::fs::remove_file(path).expect("remove temporary artifact");
    }

    #[test]
    fn reports_missing_artifact() {
        let mut model = spec();
        model.artifact_path =
            std::env::temp_dir().join(format!("gokyo-missing-{}.gguf", std::process::id()));

        assert_eq!(
            verify_artifact(&model),
            Err(ModelManagerError::ArtifactNotFound)
        );
    }

    #[test]
    fn validates_and_registers_model_metadata() {
        let mut manager = ModelManager::new();
        manager.register(spec()).expect("valid model metadata");

        assert_eq!(manager.len(), 1);
        assert!(manager.get("tiny-instruct-q4").is_some());
        assert_eq!(
            manager.status("tiny-instruct-q4"),
            Some(&ModelStatus::Registered)
        );
    }

    #[test]
    fn rejects_duplicate_model_ids() {
        let mut manager = ModelManager::new();
        manager.register(spec()).expect("first registration");

        assert_eq!(
            manager.register(spec()),
            Err(ModelManagerError::DuplicateModel)
        );
    }

    #[test]
    fn rejects_non_gguf_artifacts() {
        let mut invalid = spec();
        invalid.artifact_path = PathBuf::from("models/model.bin");

        assert_eq!(
            invalid.validate(),
            Err(ModelManagerError::UnsupportedArtifactFormat)
        );
    }

    #[test]
    fn rejects_invalid_checksum() {
        let mut invalid = spec();
        invalid.checksum_sha256 = Some("not-a-checksum".to_owned());

        assert_eq!(invalid.validate(), Err(ModelManagerError::InvalidChecksum));
    }

    #[test]
    fn tracks_load_and_unload_transitions() {
        let mut manager = ModelManager::new();
        manager.register(spec()).expect("register model");
        manager.mark_loaded("tiny-instruct-q4").expect("load model");
        assert_eq!(
            manager.status("tiny-instruct-q4"),
            Some(&ModelStatus::Loaded)
        );

        manager
            .mark_unloaded("tiny-instruct-q4")
            .expect("unload model");
        assert_eq!(
            manager.status("tiny-instruct-q4"),
            Some(&ModelStatus::Registered)
        );
    }

    #[test]
    fn rejects_invalid_lifecycle_transitions() {
        let mut manager = ModelManager::new();
        manager.register(spec()).expect("register model");

        assert_eq!(
            manager.mark_unloaded("tiny-instruct-q4"),
            Err(ModelManagerError::InvalidStateTransition)
        );
    }

    #[test]
    fn records_runtime_failures() {
        let mut manager = ModelManager::new();
        manager.register(spec()).expect("register model");
        manager
            .mark_failed("tiny-instruct-q4", "runtime unavailable")
            .expect("record failure");

        assert_eq!(
            manager.status("tiny-instruct-q4"),
            Some(&ModelStatus::Failed("runtime unavailable".to_owned()))
        );
    }

    #[test]
    fn rejects_unknown_models() {
        let mut manager = ModelManager::new();

        assert_eq!(
            manager.mark_loaded("missing"),
            Err(ModelManagerError::UnknownModel)
        );
    }
}
