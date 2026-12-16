# Gokyo FFI

This crate exposes a C ABI for the native Gokyo model service. The bridge is
currently behind the `native-llama` Cargo feature because it constructs the
CPU llama.cpp runtime.

## Build

From the repository root:

```sh
cargo build -p gokyo-ffi --release --features native-llama
```

The build produces a C-compatible library and the public header is
`crates/gokyo-ffi/include/gokyo.h`.

## Lifecycle

1. Call `gokyo_service_create` with a persistent registry database path and an
   existing private staging directory.
2. Call `gokyo_model_load` for a release already approved in the registry.
3. Call `gokyo_task_start` with a unique request ID and UTF-8 prompt.
4. Poll with `gokyo_task_poll`. A return value of `GOKYO_POLL_EMPTY` means no
   event is ready yet. Delta events contain UTF-8 bytes and a monotonically
   increasing sequence number.
5. Call `gokyo_event_dispose` after processing each event, including an empty
   event record.
6. After receiving a FINISHED event, call `gokyo_task_remove`. To stop earlier,
   call `gokyo_task_cancel`, continue polling until FINISHED, then remove it.
7. Call `gokyo_model_unload` after every task for that model has been removed.
8. Call `gokyo_service_destroy` once no other thread is using the handle.

## ABI guarantees and limits

- Exported operations return integer status codes; Rust panics are caught at
  the ABI boundary and mapped to `GOKYO_PANIC`.
- Handles are opaque. Task IDs are nonzero 64-bit values scoped to a model
  manager and service lifetime.
- Task queues are bounded in the Rust session layer. The manager allows at
  most four retained tasks per loaded model.
- The current native runtime is CPU-only, GGUF-only, and uses cooperative
  cancellation. It is not a GPU backend.
- String inputs must be valid UTF-8 NUL-terminated strings.
- The caller must not free event data directly. Use `gokyo_event_dispose`.
- Do not destroy a service handle while another thread is using it.
- The caller must serialize lifecycle operations for a given service handle.
- Registry approval and a matching digest are integrity gates, not proof that
  a model publisher is authentic or that a model file is harmless.

This is the first native ABI slice. It has not yet been connected to Dart FFI
or a Flutter worker isolate, and it has not yet passed a real licensed GGUF
end-to-end smoke test.
