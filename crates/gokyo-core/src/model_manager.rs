//! Local model catalog and lifecycle metadata.
//!
//! This module validates model descriptions and tracks intended lifecycle
//! state. It does not inspect model files, allocate memory, or load inference
//! backends; those responsibilities belong to a concrete runtime.

use std::collections::BTreeMap;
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

        assert_eq!(
            invalid.validate(),
            Err(ModelManagerError::InvalidChecksum)
        );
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
