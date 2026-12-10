-- Gokyo model registry schema, migration 0001.
-- The migration runner must execute this file inside one transaction.
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE model_releases (
    model_id TEXT NOT NULL CHECK (length(model_id) BETWEEN 1 AND 128),
    release_version TEXT NOT NULL CHECK (length(release_version) BETWEEN 1 AND 128),
    display_name TEXT NOT NULL CHECK (length(trim(display_name)) > 0),
    publisher TEXT NOT NULL CHECK (length(trim(publisher)) > 0),
    source_uri TEXT NOT NULL CHECK (length(source_uri) > 0),
    artifact_filename TEXT NOT NULL CHECK (length(artifact_filename) BETWEEN 1 AND 255),
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    license_id TEXT,
    license_uri TEXT,
    redistribution TEXT NOT NULL CHECK (redistribution IN ('allowed', 'prohibited', 'unknown')),
    intended_use TEXT NOT NULL CHECK (length(trim(intended_use)) > 0),
    review_state TEXT NOT NULL CHECK (
        review_state IN (
            'discovered',
            'metadata_incomplete',
            'under_review',
            'approved',
            'restricted',
            'rejected',
            'withdrawn'
        )
    ),
    PRIMARY KEY (model_id, release_version)
);

CREATE TABLE model_provenance_evidence (
    model_id TEXT NOT NULL,
    release_version TEXT NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    evidence_uri TEXT NOT NULL CHECK (length(evidence_uri) > 0),
    PRIMARY KEY (model_id, release_version, position),
    FOREIGN KEY (model_id, release_version)
        REFERENCES model_releases (model_id, release_version)
        ON DELETE RESTRICT
);

CREATE TABLE model_review_audit (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    model_id TEXT NOT NULL,
    release_version TEXT NOT NULL,
    previous_state TEXT NOT NULL CHECK (
        previous_state IN (
            'discovered',
            'metadata_incomplete',
            'under_review',
            'approved',
            'restricted',
            'rejected',
            'withdrawn'
        )
    ),
    next_state TEXT NOT NULL CHECK (
        next_state IN (
            'discovered',
            'metadata_incomplete',
            'under_review',
            'approved',
            'restricted',
            'rejected',
            'withdrawn'
        )
    ),
    actor_kind TEXT NOT NULL CHECK (actor_kind IN ('system', 'reviewer')),
    actor_id TEXT,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    CHECK (
        (actor_kind = 'system' AND actor_id IS NULL)
        OR
        (actor_kind = 'reviewer' AND actor_id IS NOT NULL AND length(trim(actor_id)) > 0)
    ),
    FOREIGN KEY (model_id, release_version)
        REFERENCES model_releases (model_id, release_version)
        ON DELETE RESTRICT
);

CREATE INDEX model_releases_review_state_idx
    ON model_releases (review_state, model_id, release_version);

CREATE INDEX model_review_audit_release_idx
    ON model_review_audit (model_id, release_version, event_id);

CREATE TRIGGER model_review_audit_no_update
BEFORE UPDATE ON model_review_audit
BEGIN
    SELECT RAISE(ABORT, 'model review audit is append-only');
END;

CREATE TRIGGER model_review_audit_no_delete
BEFORE DELETE ON model_review_audit
BEGIN
    SELECT RAISE(ABORT, 'model review audit is append-only');
END;

INSERT INTO schema_migrations (version, name)
VALUES (1, 'model_registry_initial');
