//! Opt-in acceptance test for a real, locally supplied GGUF artifact.
//!
//! Required environment:
//! - GOKYO_TEST_GGUF_PATH
//! - GOKYO_TEST_GGUF_SIZE_BYTES
//! - GOKYO_TEST_GGUF_SHA256
//!
//! Run explicitly with:
//! cargo test -p gokyo-runtime-llama --features llama-cpp --test real_model_smoke -- --ignored --nocapture

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gokyo_core::model::{CancellationToken, ModelEvent};
use gokyo_core::model_manager::{open_verified_artifact, ModelFormat, ModelSpec};
use gokyo_core::runtime::{LocalModelRuntime, RuntimeCapabilities, RuntimeLoadOptions};
use gokyo_core::{CoreRequest, RequestId};
use gokyo_runtime_llama::{NativeLlamaEngine, RuntimeActor};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gokyo-real-model-smoke-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create private smoke-test staging root");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing required environment variable {name}"))
}

#[test]
#[ignore = "requires a real GGUF artifact and independently recorded size/SHA-256"]
fn real_model_load_generate_unload_and_reload() {
    let artifact_path = PathBuf::from(required_env("GOKYO_TEST_GGUF_PATH"));
    let size_bytes = required_env("GOKYO_TEST_GGUF_SIZE_BYTES")
        .parse::<u64>()
        .expect("GOKYO_TEST_GGUF_SIZE_BYTES must be an integer");
    let checksum_sha256 = required_env("GOKYO_TEST_GGUF_SHA256");

    let spec = ModelSpec {
        id: "gokyo-real-smoke-model".to_owned(),
        display_name: "Gokyo real-model smoke fixture".to_owned(),
        artifact_path,
        format: ModelFormat::Gguf,
        size_bytes,
        context_window: 1024,
        license: "Externally reviewed test artifact".to_owned(),
        checksum_sha256: Some(checksum_sha256),
    };

    let staging = TestDirectory::new();
    let runtime = RuntimeActor::new(
        NativeLlamaEngine::new(staging.path()),
        RuntimeCapabilities {
            supported_formats: vec![ModelFormat::Gguf],
            streaming: true,
            cooperative_cancellation: true,
            gpu_acceleration: false,
        },
    )
    .expect("start native runtime actor");

    let options = RuntimeLoadOptions {
        context_window: 512,
        memory_budget_bytes: 2 * 1024 * 1024 * 1024,
        allow_gpu: false,
    };

    let artifact = open_verified_artifact(&spec).expect("verify exact GGUF artifact");
    runtime
        .load(&spec, artifact, &options)
        .expect("load real GGUF model");

    let request = CoreRequest {
        id: RequestId::new("real-model-smoke").expect("valid request id"),
        input: "Reply with a short greeting.".to_owned(),
    };
    let cancellation = CancellationToken::new();
    let mut output = String::new();
    let mut completed = false;

    runtime
        .generate_stream(
            &spec.id,
            &request,
            &cancellation,
            &mut |event| {
                match event {
                    ModelEvent::TextDelta { text, .. } => output.push_str(&text),
                    ModelEvent::Completed { .. } => completed = true,
                }
                Ok(())
            },
        )
        .expect("generate response from real model");

    assert!(completed, "runtime must emit a completion event");
    assert!(
        !output.trim().is_empty(),
        "real model must produce non-empty text"
    );

    runtime
        .unload(&spec.id)
        .expect("unload first model instance");
    assert_eq!(
        fs::read_dir(staging.path())
            .expect("read staging root after unload")
            .count(),
        0,
        "staged artifact must be removed after unload"
    );

    let reloaded_artifact =
        open_verified_artifact(&spec).expect("re-verify artifact before reload");
    runtime
        .load(&spec, reloaded_artifact, &options)
        .expect("reload real GGUF model");
    runtime
        .unload(&spec.id)
        .expect("unload reloaded model");
}
