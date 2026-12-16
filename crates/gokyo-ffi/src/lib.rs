//! C ABI boundary for Gokyo's native model service.
//!
//! All exported calls return status codes and contain Rust panics. Callers must
//! pass valid pointers and UTF-8 NUL-terminated strings. A service handle must
//! not be destroyed while another thread is using it.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

#[cfg(feature = "native-llama")]
use std::collections::HashMap;
#[cfg(feature = "native-llama")]
use std::path::PathBuf;
#[cfg(feature = "native-llama")]
use std::sync::Mutex;

#[cfg(feature = "native-llama")]
use gokyo_core::runtime::RuntimeLoadOptions;
#[cfg(feature = "native-llama")]
use gokyo_core::{CoreRequest, RequestId};
#[cfg(feature = "native-llama")]
use gokyo_model_service::session::{GenerationError, GenerationUpdate};
#[cfg(feature = "native-llama")]
use gokyo_model_service::task_manager::{
    GenerationTaskManager, TaskManagerError, TaskManagerStartError, TaskPollError, TaskId,
};
#[cfg(feature = "native-llama")]
use gokyo_model_service::ModelLoadError;
#[cfg(feature = "native-llama")]
use gokyo_registry_store::StoreError;
#[cfg(feature = "native-llama")]
use gokyo_model_service::ModelLoadService;
#[cfg(feature = "native-llama")]
use gokyo_registry_store::SqliteModelRegistry;
#[cfg(feature = "native-llama")]
use gokyo_runtime_llama::RuntimeActor;

pub const GOKYO_OK: i32 = 0;
pub const GOKYO_POLL_EMPTY: i32 = 1;
pub const GOKYO_INVALID_ARGUMENT: i32 = -1;
pub const GOKYO_INVALID_UTF8: i32 = -2;
pub const GOKYO_NOT_INITIALIZED: i32 = -3;
pub const GOKYO_UNKNOWN_MODEL: i32 = -4;
pub const GOKYO_UNKNOWN_TASK: i32 = -5;
pub const GOKYO_BUSY: i32 = -6;
pub const GOKYO_RUNTIME_ERROR: i32 = -7;
pub const GOKYO_MODEL_NOT_APPROVED: i32 = -8;
pub const GOKYO_ARTIFACT_MISMATCH: i32 = -9;
pub const GOKYO_ARTIFACT_INVALID: i32 = -10;
pub const GOKYO_RESOURCE_LIMIT: i32 = -11;
pub const GOKYO_PANIC: i32 = -127;

/// Event kinds returned by gokyo_task_poll.
pub const GOKYO_EVENT_DELTA: u32 = 1;
pub const GOKYO_EVENT_FINISHED: u32 = 2;

/// A caller-owned event record. Dispose data with gokyo_event_dispose.
#[repr(C)]
#[derive(Debug)]
pub struct GokyoEvent {
    pub kind: u32,
    pub sequence: u64,
    pub data: *mut u8,
    pub data_len: usize,
    /// Zero means success for FINISHED; otherwise a GenerationError code.
    pub error_code: i32,
}

impl GokyoEvent {
    fn empty() -> Self {
        Self {
            kind: 0,
            sequence: 0,
            data: ptr::null_mut(),
            data_len: 0,
            error_code: 0,
        }
    }

    fn with_bytes(kind: u32, sequence: u64, bytes: Vec<u8>, error_code: i32) -> Self {
        if bytes.is_empty() {
            return Self {
                kind,
                sequence,
                data: ptr::null_mut(),
                data_len: 0,
                error_code,
            };
        }
        let mut boxed = bytes.into_boxed_slice();
        let data = boxed.as_mut_ptr();
        let data_len = boxed.len();
        std::mem::forget(boxed);
        Self {
            kind,
            sequence,
            data,
            data_len,
            error_code,
        }
    }
}

fn ffi_guard(operation: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(operation)).unwrap_or(GOKYO_PANIC)
}

fn read_utf8(value: *const c_char) -> Result<String, i32> {
    if value.is_null() {
        return Err(GOKYO_INVALID_ARGUMENT);
    }
    // SAFETY: the C caller contract requires a valid NUL-terminated string.
    let bytes = unsafe { CStr::from_ptr(value) };
    bytes
        .to_str()
        .map(str::to_owned)
        .map_err(|_| GOKYO_INVALID_UTF8)
}

#[cfg(feature = "native-llama")]
struct ServiceState {
    service: ModelLoadService<RuntimeActor>,
    managers: HashMap<String, GenerationTaskManager<RuntimeActor>>,
}

#[cfg(feature = "native-llama")]
impl Drop for ServiceState {
    fn drop(&mut self) {
        // Cancel task workers before RuntimeActor is dropped and joined.
        self.managers.clear();
    }
}

/// Opaque owner of the model service and its per-model task managers.
#[cfg(feature = "native-llama")]
pub struct GokyoServiceHandle {
    state: Mutex<ServiceState>,
}

#[cfg(feature = "native-llama")]
fn generation_error_code(error: &GenerationError) -> i32 {
    match error {
        GenerationError::Runtime(_) => 10,
        GenerationError::Protocol(_) => 11,
        GenerationError::EventQueueFull => 12,
        GenerationError::DeltaTooLarge => 13,
        GenerationError::ConsumerDisconnected => 14,
        GenerationError::MissingCompletion => 15,
        GenerationError::Cancelled => 16,
    }
}

#[cfg(feature = "native-llama")]
fn model_load_error_code(error: &ModelLoadError) -> i32 {
    match error {
        ModelLoadError::Registry(StoreError::ModelNotApproved) => GOKYO_MODEL_NOT_APPROVED,
        ModelLoadError::Registry(StoreError::ArtifactFilenameMismatch) => {
            GOKYO_ARTIFACT_MISMATCH
        }
        ModelLoadError::Registry(StoreError::ModelVerification(_)) => {
            GOKYO_ARTIFACT_INVALID
        }
        ModelLoadError::Runtime(gokyo_core::runtime::RuntimeError::ResourceLimitExceeded) => {
            GOKYO_RESOURCE_LIMIT
        }
        _ => GOKYO_RUNTIME_ERROR,
    }
}

#[cfg(feature = "native-llama")]
fn task_start_error_code(error: &TaskManagerStartError) -> i32 {
    match error {
        TaskManagerStartError::TaskLimitReached => GOKYO_BUSY,
        TaskManagerStartError::Session(
            gokyo_model_service::session::SessionStartError::InvalidRequest(_),
        ) => GOKYO_INVALID_ARGUMENT,
        _ => GOKYO_RUNTIME_ERROR,
    }
}

#[cfg(feature = "native-llama")]
fn task_manager_error_code(error: &TaskManagerError) -> i32 {
    match error {
        TaskManagerError::UnknownTask => GOKYO_UNKNOWN_TASK,
        TaskManagerError::LockPoisoned
        | TaskManagerError::WorkerDisconnected
        | TaskManagerError::WorkerPanicked => GOKYO_RUNTIME_ERROR,
    }
}

#[cfg(feature = "native-llama")]
fn task_id(raw: u64) -> Result<TaskId, i32> {
    TaskId::from_raw(raw).ok_or(GOKYO_UNKNOWN_TASK)
}

/// Creates a CPU llama.cpp service. The registry database is created if absent.
/// The staging directory must already exist and be private to the application.
///
/// # Safety
/// All pointers must be valid for reads/writes as documented; out_handle
/// must point to writable storage for one opaque pointer.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_service_create(
    registry_path: *const c_char,
    staging_root: *const c_char,
    out_handle: *mut *mut GokyoServiceHandle,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        // SAFETY: validated non-null; caller promises writable output storage.
        unsafe { *out_handle = ptr::null_mut() };

        let registry_path = match read_utf8(registry_path) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let staging_root = match read_utf8(staging_root) {
            Ok(value) => value,
            Err(error) => return error,
        };

        let registry = match SqliteModelRegistry::open(&registry_path) {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        let service = match ModelLoadService::with_native_llama(
            registry,
            PathBuf::from(staging_root),
        ) {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };

        let handle = Box::new(GokyoServiceHandle {
            state: Mutex::new(ServiceState {
                service,
                managers: HashMap::new(),
            }),
        });
        // SAFETY: out_handle was checked and points to caller-owned output.
        unsafe { *out_handle = Box::into_raw(handle) };
        GOKYO_OK
    })
}

/// Loads an approved GGUF release and creates its task manager.
///
/// # Safety
/// handle must be a live service handle. String pointers must be valid UTF-8
/// NUL-terminated strings.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_model_load(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
    release_version: *const c_char,
    artifact_path: *const c_char,
    context_window: u32,
    memory_budget_bytes: u64,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() || context_window == 0 || memory_budget_bytes == 0 {
            return GOKYO_INVALID_ARGUMENT;
        }
        let model_id = match read_utf8(model_id) {
            Ok(value) if !value.trim().is_empty() => value,
            Ok(_) => return GOKYO_INVALID_ARGUMENT,
            Err(error) => return error,
        };
        let release_version = match read_utf8(release_version) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let artifact_path = match read_utf8(artifact_path) {
            Ok(value) => value,
            Err(error) => return error,
        };

        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let mut state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        if state.managers.contains_key(&model_id) {
            return GOKYO_BUSY;
        }

        let options = RuntimeLoadOptions {
            context_window,
            memory_budget_bytes,
            allow_gpu: false,
        };
        if let Err(error) = state
            .service
            .load_release(&model_id, &release_version, artifact_path, options)
        {
            return model_load_error_code(&error);
        }

        let manager = match state.service.task_manager(model_id.clone(), 32) {
            Ok(value) => value,
            Err(_) => {
                let _ = state.service.unload(&model_id);
                return GOKYO_RUNTIME_ERROR;
            }
        };
        state.managers.insert(model_id, manager);
        GOKYO_OK
    })
}

/// Starts generation and writes a nonzero task ID to out_task_id.
///
/// # Safety
/// handle must be live; strings must be valid UTF-8 C strings; output must be writable.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_task_start(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
    request_id: *const c_char,
    input: *const c_char,
    out_task_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() || out_task_id.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        // SAFETY: validated non-null; caller promises writable output storage.
        unsafe { *out_task_id = 0 };
        let model_id = match read_utf8(model_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let request_id = match read_utf8(request_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let input = match read_utf8(input) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let request_id = match RequestId::new(request_id) {
            Ok(value) => value,
            Err(_) => return GOKYO_INVALID_ARGUMENT,
        };
        let request = CoreRequest {
            id: request_id,
            input,
        };

        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        let manager = match state.managers.get(&model_id) {
            Some(value) => value,
            None => return GOKYO_UNKNOWN_MODEL,
        };
        match manager.start(request) {
            Ok(id) => {
                // SAFETY: validated non-null; caller promises writable output storage.
                unsafe { *out_task_id = id.get() };
                GOKYO_OK
            }
            Err(error) => task_start_error_code(&error),
        }
    })
}

/// Polls one task. Returns GOKYO_POLL_EMPTY when no event is currently ready.
///
/// # Safety
/// handle must be live and out_event must point to writable event storage.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_task_poll(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
    raw_task_id: u64,
    out_event: *mut GokyoEvent,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() || out_event.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        // SAFETY: validated non-null; caller promises writable output storage.
        unsafe { ptr::write(out_event, GokyoEvent::empty()) };
        let model_id = match read_utf8(model_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let id = match task_id(raw_task_id) {
            Ok(value) => value,
            Err(error) => return error,
        };

        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        let manager = match state.managers.get(&model_id) {
            Some(value) => value,
            None => return GOKYO_UNKNOWN_MODEL,
        };

        match manager.try_next_update(id) {
            Ok(GenerationUpdate::Delta { sequence, text, .. }) => {
                // SAFETY: validated non-null; ownership of allocated bytes transfers to caller.
                unsafe {
                    ptr::write(
                        out_event,
                        GokyoEvent::with_bytes(
                            GOKYO_EVENT_DELTA,
                            sequence,
                            text.into_bytes(),
                            0,
                        ),
                    )
                };
                GOKYO_OK
            }
            Ok(GenerationUpdate::Finished { result, .. }) => {
                let error_code = result.as_ref().err().map(generation_error_code).unwrap_or(0);
                // SAFETY: validated non-null; caller owns the event record.
                unsafe {
                    ptr::write(
                        out_event,
                        GokyoEvent::with_bytes(
                            GOKYO_EVENT_FINISHED,
                            0,
                            Vec::new(),
                            error_code,
                        ),
                    )
                };
                GOKYO_OK
            }
            Err(TaskPollError::Empty) => GOKYO_POLL_EMPTY,
            Err(TaskPollError::UnknownTask) => GOKYO_UNKNOWN_TASK,
            Err(TaskPollError::LockPoisoned | TaskPollError::Disconnected) => {
                GOKYO_RUNTIME_ERROR
            }
        }
    })
}

/// Requests cooperative cancellation for one generation task.
///
/// # Safety
/// handle must be live and model_id a valid UTF-8 C string.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_task_cancel(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
    raw_task_id: u64,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        let model_id = match read_utf8(model_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let id = match task_id(raw_task_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        match state.managers.get(&model_id) {
            Some(manager) => manager
                .cancel(id)
                .map(|_| GOKYO_OK)
                .unwrap_or_else(|error| task_manager_error_code(&error)),
            None => GOKYO_UNKNOWN_MODEL,
        }
    })
}

/// Removes a task and joins its worker. Call after receiving FINISHED or cancelling.
///
/// # Safety
/// handle must be live and model_id a valid UTF-8 C string.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_task_remove(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
    raw_task_id: u64,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        let model_id = match read_utf8(model_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let id = match task_id(raw_task_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        match state.managers.get(&model_id) {
            Some(manager) => manager
                .remove(id)
                .map(|_| GOKYO_OK)
                .unwrap_or_else(|error| task_manager_error_code(&error)),
            None => GOKYO_UNKNOWN_MODEL,
        }
    })
}

/// Unloads a model only after all managed tasks have been removed.
///
/// # Safety
/// handle must be live and model_id a valid UTF-8 C string.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_model_unload(
    handle: *mut GokyoServiceHandle,
    model_id: *const c_char,
) -> i32 {
    ffi_guard(|| {
        if handle.is_null() {
            return GOKYO_INVALID_ARGUMENT;
        }
        let model_id = match read_utf8(model_id) {
            Ok(value) => value,
            Err(error) => return error,
        };
        // SAFETY: the caller promises a live handle; concurrent destruction is forbidden.
        let handle = unsafe { &*handle };
        let mut state = match handle.state.lock() {
            Ok(value) => value,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        };
        let manager = match state.managers.get(&model_id) {
            Some(value) => value,
            None => return GOKYO_UNKNOWN_MODEL,
        };
        match manager.task_count() {
            Ok(0) => {}
            Ok(_) => return GOKYO_BUSY,
            Err(_) => return GOKYO_RUNTIME_ERROR,
        }
        if state.service.unload(&model_id).is_err() {
            return GOKYO_RUNTIME_ERROR;
        }
        state.managers.remove(&model_id);
        GOKYO_OK
    })
}

/// Frees an event's byte buffer and resets the event to its empty state.
///
/// # Safety
/// event must be null or point to a live event previously returned by poll.
#[no_mangle]
pub unsafe extern "C" fn gokyo_event_dispose(event: *mut GokyoEvent) {
    if event.is_null() {
        return;
    }
    // SAFETY: the caller promises a live event record.
    let value = unsafe { &mut *event };
    if !value.data.is_null() {
        // SAFETY: this pointer/length pair was allocated by with_bytes as a boxed slice.
        let slice = ptr::slice_from_raw_parts_mut(value.data, value.data_len);
        unsafe { drop(Box::from_raw(slice)) };
    }
    *value = GokyoEvent::empty();
}

/// Destroys the service and all remaining task managers.
///
/// # Safety
/// handle must be null or a live handle returned by gokyo_service_create.
/// No other thread may be using the handle during destruction.
#[cfg(feature = "native-llama")]
#[no_mangle]
pub unsafe extern "C" fn gokyo_service_destroy(handle: *mut GokyoServiceHandle) {
    if handle.is_null() {
        return;
    }
    // SAFETY: caller transfers ownership of the Box exactly once.
    unsafe { drop(Box::from_raw(handle)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn event_buffer_dispose_resets_the_record() {
        let mut event = GokyoEvent::with_bytes(GOKYO_EVENT_DELTA, 7, b"hello".to_vec(), 0);
        assert_eq!(event.data_len, 5);
        assert!(!event.data.is_null());

        // SAFETY: event owns a buffer created by with_bytes in this test.
        unsafe { gokyo_event_dispose(&mut event) };

        assert_eq!(event.kind, 0);
        assert_eq!(event.sequence, 0);
        assert!(event.data.is_null());
        assert_eq!(event.data_len, 0);
        assert_eq!(event.error_code, 0);
    }

    #[test]
    fn event_dispose_accepts_an_empty_record() {
        let mut event = GokyoEvent::empty();
        // SAFETY: event is a valid initialized record with no owned buffer.
        unsafe { gokyo_event_dispose(&mut event) };
        assert_eq!(event.kind, 0);
    }

    #[test]
    fn utf8_reader_rejects_null_and_accepts_valid_strings() {
        assert_eq!(read_utf8(ptr::null()), Err(GOKYO_INVALID_ARGUMENT));
        let value = CString::new("gokyo").expect("CString");
        assert_eq!(read_utf8(value.as_ptr()), Ok("gokyo".to_owned()));
    }

    #[test]
    fn ffi_guard_contains_panics() {
        assert_eq!(ffi_guard(|| panic!("simulated panic")), GOKYO_PANIC);
        assert_eq!(ffi_guard(|| GOKYO_OK), GOKYO_OK);
    }
}
