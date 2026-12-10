//! Private staging for path-based native inference APIs.
//!
//! The caller must provide an application-owned staging root whose access
//! policy is private to the current user. This module creates a unique child
//! directory and never reopens the original artifact path.

use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gokyo_core::model_manager::VerifiedArtifact;

static NEXT_STAGE_ID: AtomicU64 = AtomicU64::new(0);

/// A verified artifact copied into an exclusively-created staging directory.
///
/// The staged file is removed when this value is dropped. Keep this value
/// alive for as long as a native backend may access its path.
#[derive(Debug)]
pub struct StagedArtifact {
    directory: PathBuf,
    path: PathBuf,
    size_bytes: u64,
    checksum_sha256: String,
}

impl StagedArtifact {
    /// Copies an already-verified handle into a unique directory below
    /// staging_root, rechecking byte count and SHA-256 during the copy.
    ///
    /// The root must already exist and be controlled by the application.
    /// Platform-specific ACLs for the root remain the caller's responsibility.
    pub fn from_verified(
        artifact: VerifiedArtifact,
        staging_root: &Path,
    ) -> Result<Self, StagingError> {
        let root_metadata = fs::symlink_metadata(staging_root)
            .map_err(|error| StagingError::Io(error.to_string()))?;
        if !root_metadata.file_type().is_dir() {
            return Err(StagingError::InvalidRoot);
        }

        let (directory, path) = create_private_child(staging_root)?;
        let mut cleanup = DirectoryCleanup(Some(directory.clone()));

        let expected = artifact.verification.clone();
        let mut source = artifact.into_file();
        let mut destination = create_private_file(&path)?;

        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];

        loop {
            let count = source
                .read(&mut buffer)
                .map_err(|error| StagingError::Io(error.to_string()))?;
            if count == 0 {
                break;
            }
            destination
                .write_all(&buffer[..count])
                .map_err(|error| StagingError::Io(error.to_string()))?;
            hasher.update(&buffer[..count]);
            size_bytes = size_bytes
                .checked_add(count as u64)
                .ok_or(StagingError::SizeOverflow)?;
        }

        destination
            .sync_all()
            .map_err(|error| StagingError::Io(error.to_string()))?;

        let checksum_sha256 = format!("{:x}", hasher.finalize());
        if size_bytes != expected.size_bytes {
            return Err(StagingError::SizeMismatch);
        }
        if checksum_sha256 != expected.checksum_sha256 {
            return Err(StagingError::ChecksumMismatch);
        }

        cleanup.0 = None;
        Ok(Self {
            directory,
            path,
            size_bytes,
            checksum_sha256,
        })
    }

    /// Filesystem path suitable for a path-based native loader.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Number of bytes copied and verified in the staged artifact.
    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    /// SHA-256 of the staged artifact.
    pub fn checksum_sha256(&self) -> &str {
        &self.checksum_sha256
    }
}

impl Drop for StagedArtifact {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

struct DirectoryCleanup(Option<PathBuf>);

impl Drop for DirectoryCleanup {
    fn drop(&mut self) {
        if let Some(directory) = self.0.take() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

fn create_private_file(path: &Path) -> Result<fs::File, StagingError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|error| StagingError::Io(error.to_string()))
}

fn create_private_child(root: &Path) -> Result<(PathBuf, PathBuf), StagingError> {
    for _ in 0..32 {
        let id = NEXT_STAGE_ID.fetch_add(1, Ordering::Relaxed);
        let directory = root.join(format!("gokyo-stage-{}-{id}", std::process::id()));
        match fs::create_dir(&directory) {
            Ok(()) => {
                let mut cleanup = DirectoryCleanup(Some(directory.clone()));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
                        .map_err(|error| StagingError::Io(error.to_string()))?;
                }
                let path = directory.join("model.gguf");
                cleanup.0 = None;
                return Ok((directory, path));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(StagingError::Io(error.to_string())),
        }
    }
    Err(StagingError::CouldNotAllocateDirectory)
}

/// Failures while creating or validating a staged model artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagingError {
    InvalidRoot,
    Io(String),
    SizeOverflow,
    SizeMismatch,
    ChecksumMismatch,
    CouldNotAllocateDirectory,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gokyo_core::model_manager::{open_verified_artifact, ModelFormat, ModelSpec};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("gokyo-staging-test-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).expect("create test root");
        root
    }

    fn verified_fixture(root: &Path) -> VerifiedArtifact {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);
        let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let source = root.join(format!("source-{fixture_id}.gguf"));
        let bytes = b"verified-model-fixture";
        fs::write(&source, bytes).expect("write fixture");
        let spec = ModelSpec {
            id: "fixture".to_owned(),
            display_name: "Fixture".to_owned(),
            artifact_path: source,
            format: ModelFormat::Gguf,
            size_bytes: bytes.len() as u64,
            context_window: 128,
            license: "Apache-2.0".to_owned(),
            checksum_sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        };
        open_verified_artifact(&spec).expect("verify fixture")
    }

    #[test]
    fn stages_verified_handle_and_rechecks_contents() {
        let root = test_root();
        let artifact = verified_fixture(&root);
        let staged = StagedArtifact::from_verified(artifact, &root).expect("stage artifact");

        assert_eq!(staged.size_bytes(), 22);
        assert_eq!(
            fs::read(staged.path()).expect("read staged file"),
            b"verified-model-fixture"
        );
        assert_eq!(staged.checksum_sha256().len(), 64);

        let staged_path = staged.path().to_path_buf();
        drop(staged);
        assert!(!staged_path.exists());
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn detects_content_changed_after_initial_verification() {
        let root = test_root();
        let source = root.join("source.gguf");
        let bytes = b"verified-model-fixture";
        fs::write(&source, bytes).expect("write fixture");
        let spec = ModelSpec {
            id: "fixture".to_owned(),
            display_name: "Fixture".to_owned(),
            artifact_path: source.clone(),
            format: ModelFormat::Gguf,
            size_bytes: bytes.len() as u64,
            context_window: 128,
            license: "Apache-2.0".to_owned(),
            checksum_sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        };
        let artifact = open_verified_artifact(&spec).expect("initial verification");
        fs::write(&source, b"xxxxxxxxxxxxxxxxxxxxxx").expect("mutate source");

        assert_eq!(
            StagedArtifact::from_verified(artifact, &root).err(),
            Some(StagingError::ChecksumMismatch)
        );
        let entries = fs::read_dir(&root).expect("read staging root").count();
        assert_eq!(entries, 1, "failed staging directory must be cleaned up");
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn rejects_non_directory_staging_root() {
        let root = test_root();
        let file_root = root.join("not-a-directory");
        fs::write(&file_root, b"not a directory").expect("write root file");

        let artifact = verified_fixture(&root);
        assert_eq!(
            StagedArtifact::from_verified(artifact, &file_root).err(),
            Some(StagingError::InvalidRoot)
        );

        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn rejects_missing_staging_root_without_leaking_a_directory() {
        let root = test_root();
        let missing = root.join("missing");
        let artifact = verified_fixture(&root);

        assert!(matches!(
            StagedArtifact::from_verified(artifact, &missing),
            Err(StagingError::Io(_))
        ));
        assert_eq!(fs::read_dir(&root).expect("read root").count(), 1);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn concurrent_staging_creates_distinct_live_artifacts() {
        let root = test_root();
        let artifacts: Vec<_> = (0..8).map(|_| verified_fixture(&root)).collect();
        let workers: Vec<_> = artifacts
            .into_iter()
            .map(|artifact| {
                let root = root.clone();
                std::thread::spawn(move || {
                    StagedArtifact::from_verified(artifact, &root).expect("stage concurrently")
                })
            })
            .collect();

        let staged: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().expect("staging worker"))
            .collect();
        let paths: std::collections::BTreeSet<_> = staged
            .iter()
            .map(|item| item.path().to_path_buf())
            .collect();

        assert_eq!(
            paths.len(),
            8,
            "every staged artifact must have a unique path"
        );
        for item in &staged {
            assert!(item.path().is_file());
            assert_eq!(item.size_bytes(), 22);
        }
        assert_eq!(fs::read_dir(&root).expect("read root").count(), 16);

        drop(staged);
        assert_eq!(
            fs::read_dir(&root).expect("read root after drop").count(),
            8
        );
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[cfg(unix)]
    #[test]
    fn creates_staging_directories_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_root();
        let artifact = verified_fixture(&root);
        let staged = StagedArtifact::from_verified(artifact, &root).expect("stage artifact");
        let mode = fs::metadata(staged.path().parent().expect("staging directory"))
            .expect("read directory metadata")
            .permissions()
            .mode()
            & 0o777;

        assert_eq!(mode, 0o700);
        drop(staged);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[cfg(unix)]
    #[test]
    fn creates_staged_files_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_root();
        let artifact = verified_fixture(&root);
        let staged = StagedArtifact::from_verified(artifact, &root).expect("stage artifact");
        let mode = fs::metadata(staged.path())
            .expect("read staged file metadata")
            .permissions()
            .mode()
            & 0o777;

        assert_eq!(mode, 0o600);
        drop(staged);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlink_as_staging_root() {
        let root = test_root();
        let target = root.join("target");
        fs::create_dir(&target).expect("create target");
        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");

        let artifact = verified_fixture(&root);
        assert_eq!(
            StagedArtifact::from_verified(artifact, &link).err(),
            Some(StagingError::InvalidRoot)
        );

        fs::remove_dir_all(root).expect("remove test root");
    }
}
