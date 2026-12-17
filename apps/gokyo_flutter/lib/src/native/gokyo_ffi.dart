import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

final class GokyoServiceHandle extends Opaque {}

final class GokyoNativeEvent extends Struct {
  @Uint32()
  external int kind;
  @Uint64()
  external int sequence;
  external Pointer<Uint8> data;
  @UintPtr()
  external int dataLen;
  @Int32()
  external int errorCode;
}

final class GokyoTaskEvent {
  const GokyoTaskEvent({
    required this.kind,
    required this.sequence,
    required this.text,
    required this.errorCode,
  });

  final int kind;
  final int sequence;
  final String text;
  final int errorCode;

  bool get isDelta => kind == GokyoFfi.eventDelta;
  bool get isFinished => kind == GokyoFfi.eventFinished;
}

final class GokyoNativeException implements Exception {
  const GokyoNativeException(this.operation, this.status);

  final String operation;
  final int status;

  @override
  String toString() =>
      'Gokyo native operation "$operation" failed with status $status.';
}

typedef _ServiceCreateNative = Int32 Function(
  Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<GokyoServiceHandle>>,
);
typedef _ServiceCreateDart = int Function(
  Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<GokyoServiceHandle>>,
);
typedef _ModelLoadNative = Int32 Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>,
  Uint32, Uint64,
);
typedef _ModelLoadDart = int Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>,
  int, int,
);
typedef _TaskStartNative = Int32 Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>,
  Pointer<Uint64>,
);
typedef _TaskStartDart = int Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>,
  Pointer<Uint64>,
);
typedef _TaskPollNative = Int32 Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Uint64, Pointer<GokyoNativeEvent>,
);
typedef _TaskPollDart = int Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, int, Pointer<GokyoNativeEvent>,
);
typedef _TaskActionNative = Int32 Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, Uint64,
);
typedef _TaskActionDart = int Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>, int,
);
typedef _ModelUnloadNative = Int32 Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>,
);
typedef _ModelUnloadDart = int Function(
  Pointer<GokyoServiceHandle>, Pointer<Utf8>,
);
typedef _EventDisposeNative = Void Function(Pointer<GokyoNativeEvent>);
typedef _EventDisposeDart = void Function(Pointer<GokyoNativeEvent>);
typedef _ServiceDestroyNative = Void Function(Pointer<GokyoServiceHandle>);
typedef _ServiceDestroyDart = void Function(Pointer<GokyoServiceHandle>);

/// Typed Dart wrapper for the C ABI in crates/gokyo-ffi/include/gokyo.h.
/// The library must use the native-llama feature. Calls are synchronous, so
/// run model loading outside the Flutter UI isolate.
final class GokyoFfi {
  GokyoFfi._(DynamicLibrary library)
      : _serviceCreate = library.lookupFunction<
            _ServiceCreateNative, _ServiceCreateDart>('gokyo_service_create'),
        _modelLoad = library.lookupFunction<
            _ModelLoadNative, _ModelLoadDart>('gokyo_model_load'),
        _taskStart = library.lookupFunction<
            _TaskStartNative, _TaskStartDart>('gokyo_task_start'),
        _taskPoll = library.lookupFunction<
            _TaskPollNative, _TaskPollDart>('gokyo_task_poll'),
        _taskCancel = library.lookupFunction<
            _TaskActionNative, _TaskActionDart>('gokyo_task_cancel'),
        _taskRemove = library.lookupFunction<
            _TaskActionNative, _TaskActionDart>('gokyo_task_remove'),
        _modelUnload = library.lookupFunction<
            _ModelUnloadNative, _ModelUnloadDart>('gokyo_model_unload'),
        _eventDispose = library.lookupFunction<
            _EventDisposeNative, _EventDisposeDart>('gokyo_event_dispose'),
        _serviceDestroy = library.lookupFunction<
            _ServiceDestroyNative,
            _ServiceDestroyDart>('gokyo_service_destroy');

  static const int ok = 0;
  static const int pollEmpty = 1;
  static const int eventDelta = 1;
  static const int eventFinished = 2;
  static const int _maxUint32 = 0xffffffff;
  static const int _maxInt64 = 0x7fffffffffffffff;

  final _ServiceCreateDart _serviceCreate;
  final _ModelLoadDart _modelLoad;
  final _TaskStartDart _taskStart;
  final _TaskPollDart _taskPoll;
  final _TaskActionDart _taskCancel;
  final _TaskActionDart _taskRemove;
  final _ModelUnloadDart _modelUnload;
  final _EventDisposeDart _eventDispose;
  final _ServiceDestroyDart _serviceDestroy;

  Pointer<GokyoServiceHandle>? _handle;

  factory GokyoFfi.open({DynamicLibrary? library}) =>
      GokyoFfi._(library ?? _openPlatformLibrary());

  static DynamicLibrary _openPlatformLibrary() {
    if (Platform.isAndroid || Platform.isLinux) {
      return DynamicLibrary.open('libgokyo_ffi.so');
    }
    if (Platform.isWindows) return DynamicLibrary.open('gokyo_ffi.dll');
    if (Platform.isMacOS) {
      return DynamicLibrary.open('libgokyo_ffi.dylib');
    }
    if (Platform.isIOS) return DynamicLibrary.process();
    throw UnsupportedError(
      'Gokyo native runtime is not supported on this platform.',
    );
  }

  bool get isCreated => _handle != null;

  void create({required String registryPath, required String stagingRoot}) {
    if (_handle != null) {
      throw StateError('The Gokyo service has already been created.');
    }
    _validateNativeString(registryPath);
    _validateNativeString(stagingRoot);
    final registry = _toNativeString(registryPath);
    final staging = _toNativeString(stagingRoot);
    final output = calloc<Pointer<GokyoServiceHandle>>();
    try {
      _check('service_create', _serviceCreate(registry, staging, output));
      if (output.value == nullptr) {
        throw StateError('Native service_create succeeded without a handle.');
      }
      _handle = output.value;
    } finally {
      malloc.free(registry);
      malloc.free(staging);
      calloc.free(output);
    }
  }

  void loadModel({
    required String modelId,
    required String releaseVersion,
    required String artifactPath,
    required int contextWindow,
    required int memoryBudgetBytes,
  }) {
    final handle = _requireHandle();
    _validateNativeString(modelId);
    _validateNativeString(releaseVersion);
    _validateNativeString(artifactPath);
    _validatePositiveInt(contextWindow, 'contextWindow', _maxUint32);
    _validatePositiveInt(memoryBudgetBytes, 'memoryBudgetBytes', _maxInt64);
    final model = _toNativeString(modelId);
    final version = _toNativeString(releaseVersion);
    final artifact = _toNativeString(artifactPath);
    try {
      _check('model_load', _modelLoad(
        handle, model, version, artifact, contextWindow, memoryBudgetBytes,
      ));
    } finally {
      malloc.free(model);
      malloc.free(version);
      malloc.free(artifact);
    }
  }

  int startTask({
    required String modelId,
    required String requestId,
    required String input,
  }) {
    final handle = _requireHandle();
    _validateNativeString(modelId);
    _validateNativeString(requestId);
    _validateNativeString(input);
    final model = _toNativeString(modelId);
    final request = _toNativeString(requestId);
    final prompt = _toNativeString(input);
    final output = calloc<Uint64>();
    try {
      _check('task_start', _taskStart(handle, model, request, prompt, output));
      if (output.value == 0) {
        throw StateError('Native task_start returned an empty task ID.');
      }
      return output.value;
    } finally {
      malloc.free(model);
      malloc.free(request);
      malloc.free(prompt);
      calloc.free(output);
    }
  }

  /// Polls once and returns null when no event is ready. It never busy-waits.
  GokyoTaskEvent? pollTask({required String modelId, required int taskId}) {
    final handle = _requireHandle();
    _validateTaskId(taskId);
    final model = _toNativeString(modelId);
    final event = calloc<GokyoNativeEvent>();
    try {
      final status = _taskPoll(handle, model, taskId, event);
      if (status == pollEmpty) return null;
      _check('task_poll', status);
      final value = event.ref;
      final text = value.data == nullptr
          ? ''
          : utf8.decode(value.data.asTypedList(value.dataLen));
      final eventKind = value.kind;
      if (eventKind != eventDelta && eventKind != eventFinished) {
        throw StateError(
          'Native task_poll returned unknown event kind: $eventKind',
        );
      }
      return GokyoTaskEvent(
        kind: value.kind,
        sequence: value.sequence,
        text: text,
        errorCode: value.errorCode,
      );
    } finally {
      _eventDispose(event);
      malloc.free(model);
      calloc.free(event);
    }
  }

  void cancelTask({required String modelId, required int taskId}) =>
      _runTaskAction('task_cancel', _taskCancel, modelId, taskId);

  void removeTask({required String modelId, required int taskId}) =>
      _runTaskAction('task_remove', _taskRemove, modelId, taskId);

  void _runTaskAction(
    String operation,
    _TaskActionDart action,
    String modelId,
    int taskId,
  ) {
    final handle = _requireHandle();
    _validateTaskId(taskId);
    final model = _toNativeString(modelId);
    try {
      _check(operation, action(handle, model, taskId));
    } finally {
      malloc.free(model);
    }
  }

  void unloadModel({required String modelId}) {
    final handle = _requireHandle();
    final model = _toNativeString(modelId);
    try {
      _check('model_unload', _modelUnload(handle, model));
    } finally {
      malloc.free(model);
    }
  }

  /// Destroys the native service. Safe to call more than once.
  void dispose() {
    final handle = _handle;
    if (handle == null) return;
    _handle = null;
    _serviceDestroy(handle);
  }

  Pointer<GokyoServiceHandle> _requireHandle() {
    final handle = _handle;
    if (handle == null || handle == nullptr) {
      throw StateError('Create the Gokyo service before using it.');
    }
    return handle;
  }

  static Pointer<Utf8> _toNativeString(String value) {
    _validateNativeString(value);
    return value.toNativeUtf8();
  }

  static void _validateTaskId(int taskId) {
    _validatePositiveInt(taskId, 'taskId', _maxInt64);
  }

  static void _validatePositiveInt(int value, String name, int maximum) {
    if (value <= 0 || value > maximum) {
      throw RangeError.range(value, 1, maximum, name);
    }
  }

  static void _validateNativeString(String value) {
    if (value.contains('\u0000')) {
      throw ArgumentError.value(
        value,
        'value',
        'Must not contain a NUL character.',
      );
    }
  }

  static void _check(String operation, int status) {
    if (status != ok) throw GokyoNativeException(operation, status);
  }
}
