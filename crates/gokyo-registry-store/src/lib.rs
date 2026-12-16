//! Durable SQLite storage for the Gokyo model registry.
//!
//! The store persists release metadata, provenance evidence, review state,
//! and review audit events. Reviewer IDs remain caller-supplied metadata;
//! authentication and authorization belong to the service boundary.

use std::path::Path;

use gokyo_core::{
    model_manager::{
        open_verified_artifact, ModelFormat, ModelManagerError, ModelSpec, VerifiedArtifact,
    },
    model_registry::{
        ModelReleaseRecord, ModelReviewState, RedistributionStatus, RegistryError, ReviewActor,
        ReviewAuditEvent,
    },
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

const SCHEMA_VERSION: i64 = 1;

/// Errors returned by the persistent model registry.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Registry(RegistryError),
    UnsupportedSchemaVersion(i64),
    CorruptStoredValue(&'static str),
    ArtifactSizeOutOfRange,
    ModelNotApproved,
    ArtifactFilenameMismatch,
    ModelVerification(ModelManagerError),
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<RegistryError> for StoreError {
    fn from(error: RegistryError) -> Self {
        Self::Registry(error)
    }
}


/// A registry-derived model specification paired with its verified open file.
pub struct VerifiedModelRelease {
    pub spec: ModelSpec,
    pub artifact: VerifiedArtifact,
}

/// SQLite-backed model release catalog and review audit store.
pub struct SqliteModelRegistry {
    connection: Connection,
}

impl SqliteModelRegistry {
    /// Opens or creates a registry database at the supplied path.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let connection = Connection::open(path)?;
        Self::from_connection(connection)
    }

    /// Creates an isolated in-memory registry, useful for tests.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> Result<Self, StoreError> {
        connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        let mut store = Self { connection };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<(), StoreError> {
        let version: i64 = self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchemaVersion(version));
        }
        if version == 0 {
            let transaction = self.connection.transaction()?;
            transaction.execute_batch(
                "CREATE TABLE model_releases (
                    model_id TEXT NOT NULL,
                    release_version TEXT NOT NULL,
                    display_name TEXT NOT NULL,
                    publisher TEXT NOT NULL,
                    source_uri TEXT NOT NULL,
                    artifact_filename TEXT NOT NULL,
                    size_bytes INTEGER NOT NULL CHECK(size_bytes > 0),
                    sha256 TEXT NOT NULL,
                    license_id TEXT,
                    license_uri TEXT,
                    redistribution TEXT NOT NULL,
                    intended_use TEXT NOT NULL,
                    review_state TEXT NOT NULL,
                    PRIMARY KEY(model_id, release_version)
                );
                CREATE TABLE provenance_evidence (
                    model_id TEXT NOT NULL,
                    release_version TEXT NOT NULL,
                    position INTEGER NOT NULL,
                    evidence_uri TEXT NOT NULL,
                    PRIMARY KEY(model_id, release_version, position),
                    FOREIGN KEY(model_id, release_version)
                        REFERENCES model_releases(model_id, release_version)
                        ON DELETE CASCADE
                );
                CREATE TABLE review_audit_events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    model_id TEXT NOT NULL,
                    release_version TEXT NOT NULL,
                    previous_state TEXT NOT NULL,
                    next_state TEXT NOT NULL,
                    actor_kind TEXT NOT NULL,
                    actor_id TEXT,
                    FOREIGN KEY(model_id, release_version)
                        REFERENCES model_releases(model_id, release_version)
                );
                CREATE INDEX review_audit_release_idx
                    ON review_audit_events(model_id, release_version, id);
                CREATE TRIGGER review_audit_no_update
                BEFORE UPDATE ON review_audit_events
                BEGIN
                    SELECT RAISE(ABORT, 'review audit is append-only');
                END;
                CREATE TRIGGER review_audit_no_delete
                BEFORE DELETE ON review_audit_events
                BEGIN
                    SELECT RAISE(ABORT, 'review audit is append-only');
                END;",
            )?;
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            transaction.commit()?;
        }
        Ok(())
    }

    /// Inserts a new immutable release in the DISCOVERED state.
    pub fn register_discovered(
        &mut self,
        mut record: ModelReleaseRecord,
    ) -> Result<(), StoreError> {
        record.review_state = ModelReviewState::Discovered;
        record.validate()?;
        let size_bytes =
            i64::try_from(record.size_bytes).map_err(|_| StoreError::ArtifactSizeOutOfRange)?;
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO model_releases (
                model_id, release_version, display_name, publisher, source_uri,
                artifact_filename, size_bytes, sha256, license_id, license_uri,
                redistribution, intended_use, review_state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                record.model_id,
                record.release_version,
                record.display_name,
                record.publisher,
                record.source_uri,
                record.artifact_filename,
                size_bytes,
                record.sha256,
                record.license_id,
                record.license_uri,
                redistribution_to_db(record.redistribution),
                record.intended_use,
                state_to_db(record.review_state),
            ],
        )?;
        for (position, evidence) in record.provenance_evidence.iter().enumerate() {
            transaction.execute(
                "INSERT INTO provenance_evidence
                    (model_id, release_version, position, evidence_uri)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    record.model_id,
                    record.release_version,
                    i64::try_from(position).map_err(|_| StoreError::ArtifactSizeOutOfRange)?,
                    evidence
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Builds a runtime specification and opens the exact approved artifact.
    ///
    /// The release record is read once so the spec and verification metadata
    /// come from the same immutable release snapshot.
    pub fn open_verified_release(
        &self,
        model_id: &str,
        release_version: &str,
        artifact_path: impl AsRef<Path>,
        context_window: u32,
    ) -> Result<VerifiedModelRelease, StoreError> {
        let record = self
            .get(model_id, release_version)?
            .ok_or(StoreError::Registry(RegistryError::UnknownRelease))?;

        if record.review_state != ModelReviewState::Approved {
            return Err(StoreError::ModelNotApproved);
        }

        let artifact_path = artifact_path.as_ref();
        if artifact_path.file_name().and_then(|name| name.to_str())
            != Some(record.artifact_filename.as_str())
        {
            return Err(StoreError::ArtifactFilenameMismatch);
        }

        let spec = ModelSpec {
            id: record.model_id,
            display_name: record.display_name,
            artifact_path: artifact_path.to_path_buf(),
            format: ModelFormat::Gguf,
            size_bytes: record.size_bytes,
            context_window,
            license: record.license_id.unwrap_or_default(),
            checksum_sha256: Some(record.sha256),
        };
        let artifact = open_verified_artifact(&spec).map_err(StoreError::ModelVerification)?;
        Ok(VerifiedModelRelease { spec, artifact })
    }

    /// Opens only the verified file handle from an approved release.
    ///
    /// Prefer `open_verified_release` when the runtime also needs its
    /// registry-derived `ModelSpec`.
    pub fn open_verified_release_artifact(
        &self,
        model_id: &str,
        release_version: &str,
        artifact_path: impl AsRef<Path>,
        context_window: u32,
    ) -> Result<VerifiedArtifact, StoreError> {
        self.open_verified_release(model_id, release_version, artifact_path, context_window)
            .map(|release| release.artifact)
    }

    /// Loads one immutable release and its ordered provenance evidence.
    pub fn get(
        &self,
        model_id: &str,
        release_version: &str,
    ) -> Result<Option<ModelReleaseRecord>, StoreError> {
        load_record(&self.connection, model_id, release_version)
    }

    /// Returns all releases in stable model/version order.
    pub fn list(&self) -> Result<Vec<ModelReleaseRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT model_id, release_version
             FROM model_releases ORDER BY model_id, release_version",
        )?;
        let keys = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        keys.into_iter()
            .map(|(model_id, version)| {
                load_record(&self.connection, &model_id, &version)?.ok_or(
                    StoreError::CorruptStoredValue("release disappeared during list"),
                )
            })
            .collect()
    }

    /// Changes review state as a system action and persists its audit event.
    pub fn set_review_state(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
    ) -> Result<(), StoreError> {
        self.transition(model_id, release_version, next, ReviewActor::System)
    }

    /// Changes review state with caller-supplied reviewer metadata.
    ///
    /// This method does not authenticate reviewer_id.
    pub fn set_review_state_by(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
        reviewer_id: &str,
    ) -> Result<(), StoreError> {
        if reviewer_id.trim().is_empty()
            || reviewer_id.len() > 128
            || reviewer_id.chars().any(char::is_control)
        {
            return Err(StoreError::Registry(RegistryError::InvalidReviewerId));
        }
        self.transition(
            model_id,
            release_version,
            next,
            ReviewActor::Reviewer(reviewer_id.to_owned()),
        )
    }

    fn transition(
        &mut self,
        model_id: &str,
        release_version: &str,
        next: ModelReviewState,
        actor: ReviewActor,
    ) -> Result<(), StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut record = load_record(&transaction, model_id, release_version)?
            .ok_or(StoreError::Registry(RegistryError::UnknownRelease))?;
        let previous = record.review_state;
        if !transition_allowed(previous, next) {
            return Err(StoreError::Registry(RegistryError::InvalidReviewTransition));
        }
        record.review_state = next;
        record.validate()?;

        transaction.execute(
            "UPDATE model_releases SET review_state = ?3
             WHERE model_id = ?1 AND release_version = ?2",
            params![model_id, release_version, state_to_db(next)],
        )?;
        let (actor_kind, actor_id) = match actor {
            ReviewActor::System => ("SYSTEM", None),
            ReviewActor::Reviewer(id) => ("REVIEWER", Some(id)),
        };
        transaction.execute(
            "INSERT INTO review_audit_events (
                model_id, release_version, previous_state, next_state, actor_kind, actor_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                model_id,
                release_version,
                state_to_db(previous),
                state_to_db(next),
                actor_kind,
                actor_id
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Returns persisted audit events in insertion order.
    pub fn audit_log(&self) -> Result<Vec<ReviewAuditEvent>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT model_id, release_version, previous_state, next_state, actor_kind, actor_id
             FROM review_audit_events ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (model_id, release_version, previous, next, actor_kind, actor_id) = row?;
            let actor = match actor_kind.as_str() {
                "SYSTEM" if actor_id.is_none() => ReviewActor::System,
                "REVIEWER" => ReviewActor::Reviewer(
                    actor_id.ok_or(StoreError::CorruptStoredValue("missing reviewer ID"))?,
                ),
                _ => return Err(StoreError::CorruptStoredValue("unknown audit actor")),
            };
            Ok(ReviewAuditEvent {
                model_id,
                release_version,
                previous_state: state_from_db(&previous)?,
                next_state: state_from_db(&next)?,
                actor,
            })
        })
        .collect()
    }
}

fn load_record(
    connection: &Connection,
    model_id: &str,
    release_version: &str,
) -> Result<Option<ModelReleaseRecord>, StoreError> {
    let base = connection
        .query_row(
            "SELECT display_name, publisher, source_uri, artifact_filename, size_bytes,
                    sha256, license_id, license_uri, redistribution, intended_use, review_state
             FROM model_releases WHERE model_id = ?1 AND release_version = ?2",
            params![model_id, release_version],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                ))
            },
        )
        .optional()?;
    let Some((
        display_name,
        publisher,
        source_uri,
        filename,
        size,
        sha,
        license_id,
        license_uri,
        redistribution,
        intended_use,
        state,
    )) = base
    else {
        return Ok(None);
    };
    let mut evidence_statement = connection.prepare(
        "SELECT evidence_uri FROM provenance_evidence
         WHERE model_id = ?1 AND release_version = ?2 ORDER BY position",
    )?;
    let provenance_evidence = evidence_statement
        .query_map(params![model_id, release_version], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(Some(ModelReleaseRecord {
        model_id: model_id.to_owned(),
        display_name,
        publisher,
        source_uri,
        release_version: release_version.to_owned(),
        artifact_filename: filename,
        size_bytes: u64::try_from(size)
            .map_err(|_| StoreError::CorruptStoredValue("invalid artifact size"))?,
        sha256: sha,
        license_id,
        license_uri,
        redistribution: redistribution_from_db(&redistribution)?,
        intended_use,
        provenance_evidence,
        review_state: state_from_db(&state)?,
    }))
}

fn transition_allowed(previous: ModelReviewState, next: ModelReviewState) -> bool {
    match previous {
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
    }
}

fn state_to_db(state: ModelReviewState) -> &'static str {
    match state {
        ModelReviewState::Discovered => "DISCOVERED",
        ModelReviewState::MetadataIncomplete => "METADATA_INCOMPLETE",
        ModelReviewState::UnderReview => "UNDER_REVIEW",
        ModelReviewState::Approved => "APPROVED",
        ModelReviewState::Restricted => "RESTRICTED",
        ModelReviewState::Rejected => "REJECTED",
        ModelReviewState::Withdrawn => "WITHDRAWN",
    }
}

fn state_from_db(value: &str) -> Result<ModelReviewState, StoreError> {
    match value {
        "DISCOVERED" => Ok(ModelReviewState::Discovered),
        "METADATA_INCOMPLETE" => Ok(ModelReviewState::MetadataIncomplete),
        "UNDER_REVIEW" => Ok(ModelReviewState::UnderReview),
        "APPROVED" => Ok(ModelReviewState::Approved),
        "RESTRICTED" => Ok(ModelReviewState::Restricted),
        "REJECTED" => Ok(ModelReviewState::Rejected),
        "WITHDRAWN" => Ok(ModelReviewState::Withdrawn),
        _ => Err(StoreError::CorruptStoredValue("unknown review state")),
    }
}

fn redistribution_to_db(value: RedistributionStatus) -> &'static str {
    match value {
        RedistributionStatus::Allowed => "ALLOWED",
        RedistributionStatus::Prohibited => "PROHIBITED",
        RedistributionStatus::Unknown => "UNKNOWN",
    }
}

fn redistribution_from_db(value: &str) -> Result<RedistributionStatus, StoreError> {
    match value {
        "ALLOWED" => Ok(RedistributionStatus::Allowed),
        "PROHIBITED" => Ok(RedistributionStatus::Prohibited),
        "UNKNOWN" => Ok(RedistributionStatus::Unknown),
        _ => Err(StoreError::CorruptStoredValue(
            "unknown redistribution status",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn database_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "gokyo-registry-{}-{}.sqlite",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn sample_record() -> ModelReleaseRecord {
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
            provenance_evidence: vec![
                "https://example.org/releases/1.0.0".to_owned(),
                "https://example.org/license".to_owned(),
            ],
            review_state: ModelReviewState::Rejected,
        }
    }

    fn write_registered_artifact(contents: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "gokyo-approved-model-{}-{}.gguf",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, contents).expect("write test artifact");
        path
    }

    fn approve_release(store: &mut SqliteModelRegistry) {
        store
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        store
            .set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved)
            .expect("approve release");
    }

    #[test]
    fn verified_artifact_requires_approved_release_and_matches_registry_digest() {
        use std::io::Read;

        let path = write_registered_artifact(b"registered-model-bytes");
        let mut record = sample_record();
        record.artifact_filename = path
            .file_name()
            .expect("filename")
            .to_string_lossy()
            .into_owned();
        record.size_bytes = b"registered-model-bytes".len() as u64;
        let digest = {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(b"registered-model-bytes"))
        };
        record.sha256 = digest;

        let mut store = SqliteModelRegistry::open_in_memory().expect("open store");
        store.register_discovered(record).expect("register release");
        assert!(matches!(
            store.open_verified_release_artifact("publisher-tiny-model", "1.0.0", &path, 2048),
            Err(StoreError::ModelNotApproved)
        ));

        approve_release(&mut store);
        let verified = store
            .open_verified_release_artifact("publisher-tiny-model", "1.0.0", &path, 2048)
            .expect("approved artifact verifies");
        let mut bytes = Vec::new();
        verified
            .into_file()
            .read_to_end(&mut bytes)
            .expect("read verified handle");
        assert_eq!(bytes, b"registered-model-bytes");
        std::fs::remove_file(path).expect("remove test artifact");
    }

    #[test]
    fn verified_artifact_rejects_filename_that_differs_from_registry() {
        let path = write_registered_artifact(b"registered-model-bytes");
        let mut store = SqliteModelRegistry::open_in_memory().expect("open store");
        let mut record = sample_record();
        record.size_bytes = b"registered-model-bytes".len() as u64;
        record.sha256 = {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(b"registered-model-bytes"))
        };
        store.register_discovered(record).expect("register release");
        approve_release(&mut store);

        assert!(matches!(
            store.open_verified_release_artifact("publisher-tiny-model", "1.0.0", &path, 2048),
            Err(StoreError::ArtifactFilenameMismatch)
        ));
        std::fs::remove_file(path).expect("remove test artifact");
    }

    #[test]
    fn release_and_audit_survive_reopening_database() {
        let path = database_path();
        {
            let mut store = SqliteModelRegistry::open(&path).expect("open store");
            store
                .register_discovered(sample_record())
                .expect("register release");
            store
                .set_review_state_by(
                    "publisher-tiny-model",
                    "1.0.0",
                    ModelReviewState::UnderReview,
                    "reviewer-17",
                )
                .expect("record review");
        }
        {
            let store = SqliteModelRegistry::open(&path).expect("reopen store");
            let record = store
                .get("publisher-tiny-model", "1.0.0")
                .expect("read release")
                .expect("release exists");
            assert_eq!(record.review_state, ModelReviewState::UnderReview);
            assert_eq!(record.provenance_evidence.len(), 2);
            let events = store.audit_log().expect("read audit");
            assert_eq!(events.len(), 1);
            assert_eq!(
                events[0].actor,
                ReviewActor::Reviewer("reviewer-17".to_owned())
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn failed_transition_does_not_write_audit_event() {
        let mut store = SqliteModelRegistry::open_in_memory().expect("open store");
        store
            .register_discovered(sample_record())
            .expect("register release");
        assert!(matches!(
            store.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(StoreError::Registry(RegistryError::InvalidReviewTransition))
        ));
        assert!(store.audit_log().expect("read audit").is_empty());
    }

    #[test]
    fn audit_events_are_append_only() {
        let mut store = SqliteModelRegistry::open_in_memory().expect("open store");
        store
            .register_discovered(sample_record())
            .expect("register release");
        store
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("record review");

        assert!(store
            .connection
            .execute("UPDATE review_audit_events SET next_state = 'APPROVED'", [])
            .is_err());
        assert!(store
            .connection
            .execute("DELETE FROM review_audit_events", [])
            .is_err());
        assert_eq!(store.audit_log().expect("read audit").len(), 1);
    }

    #[test]
    fn approval_requires_complete_evidence() {
        let mut store = SqliteModelRegistry::open_in_memory().expect("open store");
        let mut record = sample_record();
        record.license_id = None;
        store.register_discovered(record).expect("register release");
        store
            .set_review_state(
                "publisher-tiny-model",
                "1.0.0",
                ModelReviewState::UnderReview,
            )
            .expect("begin review");
        assert!(matches!(
            store.set_review_state("publisher-tiny-model", "1.0.0", ModelReviewState::Approved),
            Err(StoreError::Registry(
                RegistryError::InsufficientApprovalEvidence
            ))
        ));
        assert_eq!(
            store
                .get("publisher-tiny-model", "1.0.0")
                .expect("read release")
                .expect("release exists")
                .review_state,
            ModelReviewState::UnderReview
        );
    }
}
