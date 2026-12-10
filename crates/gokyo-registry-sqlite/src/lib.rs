//! SQLite schema and migration foundation for the local model registry.
//!
//! This crate deliberately stays separate from `gokyo-core` and inference
//! runtimes. The first increment applies the versioned schema; record-level
//! persistence operations are added behind this boundary in a later change.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction};

const SCHEMA_VERSION: i64 = 1;
const MIGRATION_0001: &str = include_str!("../migrations/0001_initial.sql");

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    UnsupportedSchemaVersion(i64),
    ForeignKeysUnavailable,
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(error) => write!(formatter, "SQLite registry error: {error}"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(
                    formatter,
                    "unsupported model registry schema version: {version}"
                )
            }
            Self::ForeignKeysUnavailable => {
                formatter.write_str("SQLite foreign-key enforcement could not be enabled")
            }
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::UnsupportedSchemaVersion(_) | Self::ForeignKeysUnavailable => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// Opens a registry database and applies all known migrations.
pub fn open(path: impl AsRef<Path>) -> Result<Connection, StoreError> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    initialize(&mut connection)?;
    Ok(connection)
}

/// Applies the initial schema to an existing or empty connection.
///
/// Foreign-key enforcement is enabled before the migration transaction starts.
/// Newer schema versions are rejected rather than silently downgraded.
pub fn initialize(connection: &mut Connection) -> Result<(), StoreError> {
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    let foreign_keys_enabled: i64 =
        connection.query_row("PRAGMA foreign_keys;", [], |row| row.get(0))?;
    if foreign_keys_enabled != 1 {
        return Err(StoreError::ForeignKeysUnavailable);
    }

    let current_version = read_schema_version(connection)?;
    if current_version == SCHEMA_VERSION {
        return Ok(());
    }
    if current_version > SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchemaVersion(current_version));
    }

    let transaction = connection.transaction()?;
    apply_initial_migration(&transaction)?;
    transaction.commit()?;
    Ok(())
}

fn read_schema_version(connection: &Connection) -> Result<i64, StoreError> {
    let table_exists: Option<String> = connection
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |row| row.get(0),
        )
        .optional()?;

    match table_exists {
        Some(_) => {
            let version: Option<i64> =
                connection.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })?;
            Ok(version.unwrap_or(0))
        }
        None => Ok(0),
    }
}

fn apply_initial_migration(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    transaction.execute_batch(MIGRATION_0001)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_schema_and_enables_foreign_keys() {
        let mut connection = Connection::open_in_memory().expect("open memory database");
        initialize(&mut connection).expect("apply migration");

        let version: i64 = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("read migration version");
        let foreign_keys: i64 = connection
            .query_row("PRAGMA foreign_keys;", [], |row| row.get(0))
            .expect("read foreign-key setting");

        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(foreign_keys, 1);
    }

    #[test]
    fn migration_is_idempotent_for_current_schema() {
        let mut connection = Connection::open_in_memory().expect("open memory database");
        initialize(&mut connection).expect("first migration");
        initialize(&mut connection).expect("second initialization");

        let migration_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("count migrations");
        assert_eq!(migration_count, 1);
    }

    #[test]
    fn audit_rows_reject_update_and_delete() {
        let mut connection = Connection::open_in_memory().expect("open memory database");
        initialize(&mut connection).expect("apply migration");
        connection
            .execute(
                "INSERT INTO model_releases (
                    model_id, release_version, display_name, publisher, source_uri,
                    artifact_filename, size_bytes, sha256, redistribution,
                    intended_use, review_state
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                (
                    "publisher-model",
                    "1.0.0",
                    "Model",
                    "Publisher",
                    "https://example.org/model",
                    "model.gguf",
                    1024_i64,
                    "a".repeat(64),
                    "unknown",
                    "inference",
                    "discovered",
                ),
            )
            .expect("insert model release");
        connection
            .execute(
                "INSERT INTO model_review_audit (
                    model_id, release_version, previous_state, next_state, actor_kind
                ) VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    "publisher-model",
                    "1.0.0",
                    "discovered",
                    "under_review",
                    "system",
                ),
            )
            .expect("insert audit event");

        assert!(connection
            .execute("DELETE FROM model_review_audit", [])
            .is_err());
        assert!(connection
            .execute("UPDATE model_review_audit SET next_state = 'approved'", [])
            .is_err());
    }

    #[test]
    fn refuses_a_database_from_a_newer_schema_version() {
        let mut connection = Connection::open_in_memory().expect("open memory database");
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations (
                    version INTEGER PRIMARY KEY NOT NULL,
                    name TEXT NOT NULL
                );
                INSERT INTO schema_migrations (version, name) VALUES (99, 'future');",
            )
            .expect("create future schema marker");

        assert!(matches!(
            initialize(&mut connection),
            Err(StoreError::UnsupportedSchemaVersion(99))
        ));
    }
}
