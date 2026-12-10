//! Trust and provenance metadata for immutable model releases.
//!
//! This is an in-memory policy/catalog foundation. It does not download,
//! persist, cryptographically authenticate publishers, or load model files.

use std::collections::BTreeMap;

fn is_basic_https_uri(uri: &str) -> bool {
    if !uri.starts_with("https://")
        || uri.len() > 2048
        || uri.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }

    let remainder = &uri["https://".len()..];
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();

    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map(|(host, _)| host)
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };

    !host.is_empty() && !host.starts_with('.')
}

/// Review state for a specific immutable model release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelReviewState {
    Discovered,
    MetadataIncomplete,
    UnderReview,
    Approved,
    Restricted,
    Rejected,
    Withdrawn,
}

/// Whether Gokyo may redistribute the exact model artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedistributionStatus {
    Allowed,
    Prohibited,
    Unknown,
}

/// Identity recorded for a model-review transition.
///
/// A reviewer ID is caller-supplied metadata, not proof of authentication.
/// The API/service boundary must authenticate the caller before using it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewActor {
    System,
    Reviewer(String),
}

/// Append-only record of one successful review-state transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewAuditEvent {
    pub model_id: String,
    pub release_version: String,
    pub previous_state: ModelReviewState,
    pub next_state: ModelReviewState,
    pub actor: ReviewActor,
}

/// Immutable metadata for one model release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelReleaseRecord {
    pub model_id: String,
    pub display_name: String,
    pub publisher: String,
    pub source_uri: String,
    pub release_version: String,
    pub artifact_filename: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub license_id: Option<String>,
    pub license_uri: Option<String>,
    pub redistribution: RedistributionStatus,
    pub intended_use: String,
    pub provenance_evidence: Vec<String>,
    pub review_state: ModelReviewState,
}

impl ModelReleaseRecord {
    /// Validates basic metadata shape. This does not establish truth or trust.
    pub fn validate(&self) -> Result<(), RegistryError> {
        for value in [
            self.model_id.as_str(),
            self.display_name.as_str(),
            self.publisher.as_str(),
            self.release_version.as_str(),
            self.artifact_filename.as_str(),
            self.intended_use.as_str(),
        ] {
            if value.trim().is_empty() {
                return Err(RegistryError::MissingRequiredField);
            }
        }

        if self.model_id.len() > 128
            || !self
                .model_id
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "-_.".contains(ch))
        {
            return Err(RegistryError::InvalidModelId);
        }

        if !is_basic_https_uri(&self.source_uri) {
            return Err(RegistryError::InvalidSourceUri);
        }

        if self.release_version.len() > 128
            || self.release_version.chars().any(char::is_whitespace)
            || self.release_version.chars().any(char::is_control)
            || self.publisher.len() > 256
            || self.publisher.chars().any(char::is_control)
        {
            return Err(RegistryError::MissingRequiredField);
        }

        if !self
            .artifact_filename
            .to_ascii_lowercase()
            .ends_with(".gguf")
            || self.artifact_filename.contains('/')
            || self.artifact_filename.contains('\\')
            || self.artifact_filename == ".gguf"
            || self.artifact_filename.len() > 255
        {
            return Err(RegistryError::InvalidArtifactFilename);
        }

        if self.size_bytes == 0 {
            return Err(RegistryError::InvalidArtifactSize);
        }

        if self.sha256.len() != 64 || !self.sha256.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(RegistryError::InvalidChecksum);
        }

        if self
            .license_uri
            .as_deref()
            .is_some_and(|uri| !is_basic_https_uri(uri))
        {
            return Err(RegistryError::InvalidLicenseUri);
        }

        if self.review_state == ModelReviewState::Approved {
            self.validate_approval_evidence()?;
        }

        Ok(())
    }

    fn validate_approval_evidence(&self) -> Result<(), RegistryError> {
        if self.license_id.as_deref().map_or(true, str::is_empty)
            || self.license_uri.as_deref().map_or(true, str::is_empty)
            || self.provenance_evidence.is_empty()
            || self
                .provenance_evidence
                .iter()
                .any(|item| !is_basic_https_uri(item))
            || self.redistribution == RedistributionStatus::Unknown
        {
            return Err(RegistryError::InsufficientApprovalEvidence);
        }
        Ok(())
    }
}

/// Errors from the model release registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    MissingRequiredField,
    InvalidModelId,
    InvalidSourceUri,
    InvalidArtifactFilename,
    InvalidArtifactSize,
    InvalidChecksum,
    InvalidLicenseUri,
    InsufficientApprovalEvidence,
    DuplicateRelease,
    UnknownRelease,
    InvalidReviewTransition,
    InvalidReviewerId,
}

/// In-memory index of immutable model releases.
#[derive(Debug, Default)]
pub struct ModelRegistry {
    releases: BTreeMap<(String, String), ModelReleaseRecord>,
    audit_log: Vec<ReviewAuditEvent>,
}

impl ModelRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a release as discovered metadata. Existing release records cannot
    /// be overwritten; changed bytes or metadata require a new version.
    pub fn register_discovered(
        &mut self,
        mut record: ModelReleaseRecord,
    ) -> Result<(), RegistryError> {
        record.review_state = ModelReviewState::Discovered;
        record.validate()?;
        let key = (record.model_id.clone(), record.release_version.clone());
        if self.releases.contains_key(&key) {
            return Err(RegistryError::DuplicateRelease);
        }
        self.releases.insert(key, record);
        Ok(())
    }

    pub fn get(&self, model_id: &str, release_version: &str) -> Option<&ModelReleaseRecord> {
        self.releases
            .get(&(model_id.to_owned(), release_version.to_owned()))
    }

    /// Changes review state as an internal/system action.
    pub fn set_review_state(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
    ) -> Result<(), RegistryError> {
        self.transition_review_state(model_id, release_version, next, ReviewActor::System)
    }

    /// Changes review state and records the caller-supplied reviewer ID.
    ///
    /// Authentication and authorization of this ID belong to the service
    /// boundary; this in-memory core method does not authenticate identities.
    pub fn set_review_state_by(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
        reviewer_id: &str,
    ) -> Result<(), RegistryError> {
        if reviewer_id.trim().is_empty()
            || reviewer_id.len() > 128
            || reviewer_id.chars().any(char::is_control)
        {
            return Err(RegistryError::InvalidReviewerId);
        }
        self.transition_review_state(
            model_id,
            release_version,
            next,
            ReviewActor::Reviewer(reviewer_id.to_owned()),
        )
    }

    fn transition_review_state(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
        actor: ReviewActor,
    ) -> Result<(), RegistryError> {
        let record = self
            .releases
            .get_mut(&(model_id.to_owned(), release_version.to_owned()))
            .ok_or(RegistryError::UnknownRelease)?;

        let previous = record.review_state;
        let allowed = match previous {
            ModelReviewState::Discovered => matches!(
                next,
                ModelReviewState::MetadataIncomplete
                    | ModelReviewState::UnderReview
                    | ModelReviewState::Rejected
                    | ModelReviewState::Withdrawn
            ),
            ModelReviewState::MetadataIncomplete => matches!(
                next,
                ModelReviewState::UnderReview
                    | ModelReviewState::Rejected
                    | ModelReviewState::Withdrawn
            ),
            ModelReviewState::UnderReview => matches!(
                next,
                ModelReviewState::Approved
                    | ModelReviewState::Restricted
                    | ModelReviewState::Rejected
                    | ModelReviewState::Withdrawn
            ),
            ModelReviewState::Approved | ModelReviewState::Restricted => matches!(
                next,
                ModelReviewState::UnderReview
                    | ModelReviewState::Rejected
                    | ModelReviewState::Withdrawn
            ),
            ModelReviewState::Rejected | ModelReviewState::Withdrawn => {
                next == ModelReviewState::UnderReview
            }
        };

        if !allowed {
            return Err(RegistryError::InvalidReviewTransition);
        }

        if next == ModelReviewState::Approved {
            let mut candidate = record.clone();
            candidate.review_state = next;
            candidate.validate_approval_evidence()?;
        }

        record.review_state = next;
        let event = ReviewAuditEvent {
            model_id: model_id.to_owned(),
            release_version: release_version.to_owned(),
            previous_state: previous,
            next_state: next,
            actor,
        };
        self.audit_log.push(event);
        Ok(())
    }

    /// Returns the in-memory review audit history in insertion order.
    pub fn audit_log(&self) -> &[ReviewAuditEvent] {
        &self.audit_log
    }

    /// Iterates immutable release records in stable model/version order.
    pub fn iter(&self) -> impl Iterator<Item = &ModelReleaseRecord> {
        self.releases.values()
    }

    /// Iterates releases currently in the requested review state.
    pub fn iter_by_state(
        &self,
        state: ModelReviewState,
    ) -> impl Iterator<Item = &ModelReleaseRecord> {
        self.releases
            .values()
            .filter(move |record| record.review_state == state)
    }

    pub fn len(&self) -> usize {
        self.releases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.releases.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> ModelReleaseRecord {
        ModelReleaseRecord {
            model_id: "publisher-tiny-model".to_owned(),
            display_name: "Tiny Model".to_owned(),
            publisher: "Example Publisher".to_owned(),
            source_uri: "https://example.org/models/tiny".to_owned(),
            release_version: "1.0.0".to_owned(),
            artifact_filename: "tiny-q4.gguf".to_owned(),
            size_bytes: 4096,
            sha256: "a".repeat(64),
            license_id: Some("Apache-2.0".to_owned()),
            license_uri: Some("https://example.org/license".to_owned()),
            redistribution: RedistributionStatus::Allowed,
            intended_use: "inference".to_owned(),
            provenance_evidence: vec!["https://example.org/releases/1.0.0".to_owned()],
            review_state: ModelReviewState::Discovered,
        }
    }

    #[test]
    fn registers_immutable_discovered_release() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry
                .get("publisher-tiny-model", "1.0.0")
                .unwrap()
                .review_state,
            ModelReviewState::Discovered
        );
        assert_eq!(
            registry.register_discovered(record()),
            Err(RegistryError::DuplicateRelease)
        );
    }

    #[test]
    fn rejects_invalid_checksum_and_non_https_source() {
        let mut invalid = record();
        invalid.sha256 = "not-a-hash".to_owned();
        assert_eq!(invalid.validate(), Err(RegistryError::InvalidChecksum));

        let mut invalid = record();
        invalid.source_uri = "http://example.org/model".to_owned();
        assert_eq!(invalid.validate(), Err(RegistryError::InvalidSourceUri));
    }

    #[test]
    fn cannot_approve_without_review_and_evidence() {
        let mut registry = ModelRegistry::new();
        let mut incomplete = record();
        incomplete.license_id = None;
        registry
            .register_discovered(incomplete)
            .expect("metadata shape");
        registry
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        assert_eq!(
            registry.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(RegistryError::InsufficientApprovalEvidence)
        );
    }

    #[test]
    fn approves_only_after_review_with_required_evidence() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");
        registry
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        registry
            .set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved)
            .expect("evidence-backed approval");
        assert_eq!(
            registry
                .get("publisher-tiny-model", "1.0.0")
                .unwrap()
                .review_state,
            ModelReviewState::Approved
        );
    }

    #[test]
    fn unknown_redistribution_cannot_be_approved() {
        let mut registry = ModelRegistry::new();
        let mut item = record();
        item.redistribution = RedistributionStatus::Unknown;
        registry.register_discovered(item).expect("valid record");
        registry
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        assert_eq!(
            registry.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(RegistryError::InsufficientApprovalEvidence)
        );
    }

    #[test]
    fn rejects_https_uris_without_a_host_or_with_userinfo() {
        let mut invalid = record();
        invalid.source_uri = "https:///missing-host".to_owned();
        assert_eq!(invalid.validate(), Err(RegistryError::InvalidSourceUri));

        let mut invalid = record();
        invalid.source_uri = "https://user@example.org/model".to_owned();
        assert_eq!(invalid.validate(), Err(RegistryError::InvalidSourceUri));
    }

    #[test]
    fn approval_requires_https_provenance_evidence() {
        let mut registry = ModelRegistry::new();
        let mut item = record();
        item.provenance_evidence = vec!["unverified-note".to_owned()];
        registry.register_discovered(item).expect("record shape");
        registry
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        assert_eq!(
            registry.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(RegistryError::InsufficientApprovalEvidence)
        );
    }

    #[test]
    fn iterates_releases_in_stable_order_and_filters_review_state() {
        let mut registry = ModelRegistry::new();
        let mut second = record();
        second.model_id = "publisher-zeta-model".to_owned();
        registry
            .register_discovered(second)
            .expect("register second");
        registry
            .register_discovered(record())
            .expect("register first");

        let ids = registry
            .iter()
            .map(|item| item.model_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["publisher-tiny-model", "publisher-zeta-model"]);
        assert_eq!(
            registry.iter_by_state(ModelReviewState::Discovered).count(),
            2
        );
    }

    #[test]
    fn records_reviewer_identity_for_successful_transitions() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");
        registry
            .set_review_state_by(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
                "reviewer-17",
            )
            .expect("reviewer transition");

        let events = registry.audit_log();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].previous_state, ModelReviewState::Discovered);
        assert_eq!(events[0].next_state, ModelReviewState::UnderReview);
        assert_eq!(
            events[0].actor,
            ReviewActor::Reviewer("reviewer-17".to_owned())
        );
    }

    #[test]
    fn rejects_invalid_reviewer_ids_without_mutating_state_or_audit() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");

        assert_eq!(
            registry.set_review_state_by(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
                "reviewer\\n17",
            ),
            Err(RegistryError::InvalidReviewerId)
        );
        assert!(registry.audit_log().is_empty());
        assert_eq!(
            registry
                .get("publisher-tiny-model", "1.0.0")
                .expect("record exists")
                .review_state,
            ModelReviewState::Discovered
        );
    }

    #[test]
    fn failed_transition_does_not_append_audit_event() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");
        assert_eq!(
            registry.set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::Approved
            ),
            Err(RegistryError::InvalidReviewTransition)
        );
        assert!(registry.audit_log().is_empty());
    }

    #[test]
    fn rejects_invalid_review_transition() {
        let mut registry = ModelRegistry::new();
        registry
            .register_discovered(record())
            .expect("valid record");
        assert_eq!(
            registry.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(RegistryError::InvalidReviewTransition)
        );
    }
}
