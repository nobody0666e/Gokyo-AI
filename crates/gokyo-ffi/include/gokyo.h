#ifndef GOKYO_H
#define GOKYO_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct GokyoServiceHandle GokyoServiceHandle;

enum GokyoStatus {
    GOKYO_OK = 0,
    GOKYO_POLL_EMPTY = 1,
    GOKYO_INVALID_ARGUMENT = -1,
    GOKYO_INVALID_UTF8 = -2,
    GOKYO_NOT_INITIALIZED = -3,
    GOKYO_UNKNOWN_MODEL = -4,
    GOKYO_UNKNOWN_TASK = -5,
    GOKYO_BUSY = -6,
    GOKYO_RUNTIME_ERROR = -7,
    GOKYO_MODEL_NOT_APPROVED = -8,
    GOKYO_ARTIFACT_MISMATCH = -9,
    GOKYO_ARTIFACT_INVALID = -10,
    GOKYO_RESOURCE_LIMIT = -11,
    GOKYO_PANIC = -127
};

enum GokyoGenerationError {
    GOKYO_GENERATION_RUNTIME = 10,
    GOKYO_GENERATION_PROTOCOL = 11,
    GOKYO_GENERATION_QUEUE_FULL = 12,
    GOKYO_GENERATION_DELTA_TOO_LARGE = 13,
    GOKYO_GENERATION_CONSUMER_DISCONNECTED = 14,
    GOKYO_GENERATION_MISSING_COMPLETION = 15,
    GOKYO_GENERATION_CANCELLED = 16
};

enum GokyoEventKind {
    GOKYO_EVENT_DELTA = 1,
    GOKYO_EVENT_FINISHED = 2
};

typedef struct GokyoEvent {
    uint32_t kind;
    uint64_t sequence;
    uint8_t *data;
    size_t data_len;
    int32_t error_code;
} GokyoEvent;

/*
 * All string arguments are UTF-8 NUL-terminated strings.
 * staging_root must exist and be private to the application user.
 * The current native backend is CPU-only and accepts approved GGUF releases.
 */
int32_t gokyo_service_create(
    const char *registry_path,
    const char *staging_root,
    GokyoServiceHandle **out_handle
);

int32_t gokyo_model_load(
    GokyoServiceHandle *handle,
    const char *model_id,
    const char *release_version,
    const char *artifact_path,
    uint32_t context_window,
    uint64_t memory_budget_bytes
);

int32_t gokyo_task_start(
    GokyoServiceHandle *handle,
    const char *model_id,
    const char *request_id,
    const char *input,
    uint64_t *out_task_id
);

/* Returns GOKYO_POLL_EMPTY when no event is currently ready. */
int32_t gokyo_task_poll(
    GokyoServiceHandle *handle,
    const char *model_id,
    uint64_t task_id,
    GokyoEvent *out_event
);

int32_t gokyo_task_cancel(
    GokyoServiceHandle *handle,
    const char *model_id,
    uint64_t task_id
);

/* Remove only after FINISHED, or after requesting cancellation. */
int32_t gokyo_task_remove(
    GokyoServiceHandle *handle,
    const char *model_id,
    uint64_t task_id
);

/* Fails with GOKYO_BUSY while managed tasks remain. */
int32_t gokyo_model_unload(
    GokyoServiceHandle *handle,
    const char *model_id
);

/* Frees event data returned by gokyo_task_poll. Safe to call on an empty event. */
void gokyo_event_dispose(GokyoEvent *event);

/* No other thread may use the handle during destruction. */
void gokyo_service_destroy(GokyoServiceHandle *handle);

#ifdef __cplusplus
}
#endif

#endif
