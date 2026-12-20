import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

/// Owns the native service inside a dedicated isolate.
///
/// All native pointers stay inside the worker isolate. The UI isolate only
/// receives copied Dart strings and status messages.
class GokyoNativeClient {
  GokyoNativeClient({
    required this.libraryPath,
    required this.registryPath,
    required this.stagingRoot,
  });

  final String libraryPath;
  final String registryPath;
  final String stagingRoot;

  final ReceivePort _messages = ReceivePort();
  final Map<String, Completer<void>> _pending = {};
  final Map<String, StreamController<String>> _streams = {};

  SendPort? _commands;
  Isolate? _isolate;
  Completer<void>? _ready;
  int _requestCounter = 0;
  bool _closed = false;
  bool _messageListenerAttached = false;

  Future<void> start() {
    if (_closed) {
      return Future<void>.error(
        StateError('GokyoNativeClient is already closed.'),
      );
    }
    if (_commands != null) return Future<void>.value();

    // Multiple callers can request model loading and generation together.
    // Share one startup future so they cannot create competing native workers.
    return _starting ??= _startWorker();
  }

  Future<void>? _starting;

  Future<void> _startWorker() async {
    _ready = Completer<void>();
    // A ReceivePort's stream can only have one subscription. Keep that
    // subscription alive across failed startup attempts so a retry can
    // receive the next worker's ready/startupError message.
    if (!_messageListenerAttached) {
      _messages.listen(_handleWorkerMessage);
      _messageListenerAttached = true;
    }
    try {
      _isolate = await Isolate.spawn<List<Object?>>(
        _nativeWorkerMain,
        <Object?>[_messages.sendPort, libraryPath, registryPath, stagingRoot],
        debugName: 'gokyo-native-worker',
        errorsAreFatal: true,
      );
      await _ready!.future;
    } catch (_) {
      _isolate?.kill(priority: Isolate.immediate);
      _isolate = null;
      _commands = null;
      _ready = null;
      rethrow;
    } finally {
      _starting = null;
    }
  }

  Future<void> loadModel({
    required String modelId,
    required String releaseVersion,
    required String artifactPath,
    required int contextWindow,
    required int memoryBudgetBytes,
  }) async {
    await start();
    await _sendRequest(<String, Object?>{
      'op': 'load',
      'modelId': modelId,
      'releaseVersion': releaseVersion,
      'artifactPath': artifactPath,
      'contextWindow': contextWindow,
      'memoryBudgetBytes': memoryBudgetBytes,
    });
  }

  /// Starts generation when the returned stream is listened to.
  ///
  /// Each delta is copied out of native memory before its event buffer is
  /// disposed by the worker isolate.
  Stream<String> generate({
    required String modelId,
    required String input,
  }) {
    if (_closed) {
      return Stream<String>.error(StateError('Client is closed.'));
    }

    final requestId = _nextRequestId();
    var cancelledBeforeStart = false;
    late final StreamController<String> controller;
    controller = StreamController<String>(
      onListen: () async {
        try {
          await start();
          // Subscription cancellation can happen while the worker isolate and
          // native service are starting. Do not launch work for a dead stream.
          if (cancelledBeforeStart) return;
          _streams[requestId] = controller;
          _commands!.send(<String, Object?>{
            'op': 'generate',
            'requestId': requestId,
            'modelId': modelId,
            'input': input,
          });
        } catch (error, stackTrace) {
          if (!cancelledBeforeStart) {
            controller.addError(error, stackTrace);
            await controller.close();
          }
        }
      },
      onCancel: () {
        cancelledBeforeStart = true;
        _streams.remove(requestId);
        _commands?.send(<String, Object?>{
          'op': 'cancel',
          'requestId': requestId,
        });
      },
    );
    return controller.stream;
  }

  Future<void> unloadModel(String modelId) async {
    await start();
    await _sendRequest(<String, Object?>{
      'op': 'unload',
      'modelId': modelId,
    });
  }

  Future<void> close() async {
    if (_closed) return;
    _closed = true;

    // If shutdown races with startup, wait until the worker has either
    // published its command port or failed before closing the message port.
    // Otherwise a late "ready" message can be lost and start() can hang.
    final startup = _starting;
    if (startup != null) {
      try {
        await startup;
      } catch (_) {
        // Startup failure already belongs to the caller of start().
      }
    }

    if (_commands != null) {
      try {
        await _sendRequest(<String, Object?>{'op': 'close'});
      } finally {
        _commands = null;
      }
    }

    for (final controller in _streams.values) {
      if (!controller.isClosed) {
        await controller.close();
      }
    }
    _streams.clear();
    _messages.close();
    _isolate?.kill(priority: Isolate.immediate);
    _isolate = null;
  }

  String _nextRequestId() {
    _requestCounter += 1;
    return 'gokyo-${DateTime.now().microsecondsSinceEpoch}-$_requestCounter';
  }

  Future<void> _sendRequest(Map<String, Object?> message) {
    final requestId = _nextRequestId();
    final completer = Completer<void>();
    _pending[requestId] = completer;
    _commands!.send(<String, Object?>{...message, 'requestId': requestId});
    return completer.future;
  }

  void _handleWorkerMessage(dynamic message) {
    if (message is! Map) return;
    final type = message['type'];

    if (type == 'ready') {
      _commands = message['port'] as SendPort;
      if (!(_ready?.isCompleted ?? true)) _ready!.complete();
      return;
    }
    if (type == 'startupError') {
      final error = StateError(message['message'] as String);
      if (!(_ready?.isCompleted ?? true)) {
        _ready!.completeError(error);
      }
      return;
    }

    final requestId = message['requestId'] as String?;
    if (type == 'reply' && requestId != null) {
      final completer = _pending.remove(requestId);
      if (completer != null && !completer.isCompleted) {
        final status = message['status'] as int;
        if (status == 0) {
          completer.complete();
        } else {
          completer.completeError(
            StateError('Gokyo native call failed with status $status.'),
          );
        }
      }

      final stream = _streams[requestId];
      if (stream != null && message['status'] != 0) {
        stream.addError(
          StateError(
            'Gokyo generation could not start (status ${message['status']}).',
          ),
        );
        stream.close();
        _streams.remove(requestId);
      }
      return;
    }

    if (type == 'delta' && requestId != null) {
      _streams[requestId]?.add(message['text'] as String);
      return;
    }

    if (type == 'finished' && requestId != null) {
      final stream = _streams.remove(requestId);
      if (stream != null) {
        final errorCode = message['errorCode'] as int;
        if (errorCode != 0) {
          stream.addError(
            StateError('Gokyo generation finished with error $errorCode.'),
          );
        }
        stream.close();
      }
    }
  }
}

final class _GokyoEvent extends Struct {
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

typedef _ServiceCreateNative = Int32 Function(
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Pointer<Void>>,
);
typedef _ServiceCreateDart = int Function(
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Pointer<Void>>,
);
typedef _ModelLoadNative = Int32 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Uint32,
  Uint64,
);
typedef _ModelLoadDart = int Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  int,
  int,
);
typedef _TaskStartNative = Int32 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Uint64>,
);
typedef _TaskStartDart = int Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Uint64>,
);
typedef _TaskPollNative = Int32 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Uint64,
  Pointer<_GokyoEvent>,
);
typedef _TaskPollDart = int Function(
  Pointer<Void>,
  Pointer<Utf8>,
  int,
  Pointer<_GokyoEvent>,
);
typedef _TaskCancelNative = Int32 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Uint64,
);
typedef _TaskCancelDart = int Function(
  Pointer<Void>,
  Pointer<Utf8>,
  int,
);
typedef _TaskRemoveNative = Int32 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Uint64,
);
typedef _TaskRemoveDart = int Function(
  Pointer<Void>,
  Pointer<Utf8>,
  int,
);
typedef _ModelUnloadNative = Int32 Function(Pointer<Void>, Pointer<Utf8>);
typedef _ModelUnloadDart = int Function(Pointer<Void>, Pointer<Utf8>);
typedef _EventDisposeNative = Void Function(Pointer<_GokyoEvent>);
typedef _EventDisposeDart = void Function(Pointer<_GokyoEvent>);
typedef _ServiceDestroyNative = Void Function(Pointer<Void>);
typedef _ServiceDestroyDart = void Function(Pointer<Void>);

class _GokyoBindings {
  _GokyoBindings(DynamicLibrary library)
      : serviceCreate = library.lookupFunction<
            _ServiceCreateNative, _ServiceCreateDart>('gokyo_service_create'),
        modelLoad = library.lookupFunction<_ModelLoadNative, _ModelLoadDart>(
            'gokyo_model_load'),
        taskStart = library.lookupFunction<_TaskStartNative, _TaskStartDart>(
            'gokyo_task_start'),
        taskPoll = library.lookupFunction<_TaskPollNative, _TaskPollDart>(
            'gokyo_task_poll'),
        taskCancel = library.lookupFunction<
            _TaskCancelNative, _TaskCancelDart>('gokyo_task_cancel'),
        taskRemove = library.lookupFunction<
            _TaskRemoveNative, _TaskRemoveDart>('gokyo_task_remove'),
        modelUnload = library.lookupFunction<
            _ModelUnloadNative, _ModelUnloadDart>('gokyo_model_unload'),
        eventDispose = library.lookupFunction<
            _EventDisposeNative, _EventDisposeDart>('gokyo_event_dispose'),
        serviceDestroy = library.lookupFunction<
            _ServiceDestroyNative, _ServiceDestroyDart>('gokyo_service_destroy');

  final _ServiceCreateDart serviceCreate;
  final _ModelLoadDart modelLoad;
  final _TaskStartDart taskStart;
  final _TaskPollDart taskPoll;
  final _TaskCancelDart taskCancel;
  final _TaskRemoveDart taskRemove;
  final _ModelUnloadDart modelUnload;
  final _EventDisposeDart eventDispose;
  final _ServiceDestroyDart serviceDestroy;
}

class _WorkerTask {
  const _WorkerTask(this.modelId, this.taskId);

  final String modelId;
  final int taskId;
}

void _nativeWorkerMain(List<Object?> arguments) {
  final parent = arguments[0] as SendPort;
  final libraryPath = arguments[1] as String;
  final registryPath = arguments[2] as String;
  final stagingRoot = arguments[3] as String;

  late final _GokyoBindings api;
  late final Pointer<Void> handle;
  final commands = ReceivePort();
  final tasks = <String, _WorkerTask>{};
  final loadedModels = <String>{};

  try {
    api = _GokyoBindings(DynamicLibrary.open(libraryPath));
    final registry = registryPath.toNativeUtf8(allocator: calloc);
    final staging = stagingRoot.toNativeUtf8(allocator: calloc);
    final outHandle = calloc<Pointer<Void>>();
    late final int createStatus;
    try {
      createStatus = api.serviceCreate(registry, staging, outHandle);
      handle = outHandle.value;
    } finally {
      calloc.free(registry);
      calloc.free(staging);
      calloc.free(outHandle);
    }
    if (createStatus != 0 || handle == nullptr) {
      throw StateError('gokyo_service_create failed with status $createStatus.');
    }
  } catch (error) {
    parent.send(<String, Object?>{
      'type': 'startupError',
      'message': error.toString(),
    });
    commands.close();
    return;
  }

  parent.send(<String, Object?>{'type': 'ready', 'port': commands.sendPort});

  final pollTimer = Timer.periodic(const Duration(milliseconds: 8), (_) {
    if (tasks.isEmpty) return;
    final event = calloc<_GokyoEvent>();
    try {
      for (final entry in tasks.entries.toList()) {
        final requestId = entry.key;
        final task = entry.value;
        final model = task.modelId.toNativeUtf8(allocator: calloc);
        try {
          final status = api.taskPoll(handle, model, task.taskId, event);
          if (status == 1) continue;

          if (status == 0 && event.ref.kind == 1) {
            final bytes = event.ref.data.asTypedList(event.ref.dataLen);
            final text = utf8.decode(Uint8List.fromList(bytes));
            parent.send(<String, Object?>{
              'type': 'delta',
              'requestId': requestId,
              'text': text,
              'sequence': event.ref.sequence,
            });
          } else if (status == 0 && event.ref.kind == 2) {
            parent.send(<String, Object?>{
              'type': 'finished',
              'requestId': requestId,
              'errorCode': event.ref.errorCode,
            });
            api.taskRemove(handle, model, task.taskId);
            tasks.remove(requestId);
          } else {
            parent.send(<String, Object?>{
              'type': 'finished',
              'requestId': requestId,
              'errorCode': status,
            });
            api.taskRemove(handle, model, task.taskId);
            tasks.remove(requestId);
          }
        } catch (error) {
          parent.send(<String, Object?>{
            'type': 'finished',
            'requestId': requestId,
            'errorCode': -999,
            'message': error.toString(),
          });
          api.taskRemove(handle, model, task.taskId);
          tasks.remove(requestId);
        } finally {
          api.eventDispose(event);
          calloc.free(model);
        }
      }
    } finally {
      calloc.free(event);
    }
  });

  commands.listen((dynamic raw) {
    if (raw is! Map) return;
    final operation = raw['op'];
    final requestId = raw['requestId'] as String?;

    int status = -1;
    try {
      switch (operation) {
        case 'load':
          final modelId = raw['modelId'] as String;
          final model = modelId.toNativeUtf8(allocator: calloc);
          final version = (raw['releaseVersion'] as String)
              .toNativeUtf8(allocator: calloc);
          final artifact = (raw['artifactPath'] as String)
              .toNativeUtf8(allocator: calloc);
          try {
            status = api.modelLoad(
              handle,
              model,
              version,
              artifact,
              raw['contextWindow'] as int,
              raw['memoryBudgetBytes'] as int,
            );
            if (status == 0) loadedModels.add(modelId);
          } finally {
            calloc.free(model);
            calloc.free(version);
            calloc.free(artifact);
          }
          break;
        case 'generate':
          final modelId = raw['modelId'] as String;
          final model = modelId.toNativeUtf8(allocator: calloc);
          final request = (raw['requestId'] as String)
              .toNativeUtf8(allocator: calloc);
          final input = (raw['input'] as String).toNativeUtf8(allocator: calloc);
          final outTaskId = calloc<Uint64>();
          try {
            status = api.taskStart(handle, model, request, input, outTaskId);
            if (status == 0) {
              tasks[requestId!] = _WorkerTask(modelId, outTaskId.value);
            }
          } finally {
            calloc.free(model);
            calloc.free(request);
            calloc.free(input);
            calloc.free(outTaskId);
          }
          break;
        case 'cancel':
          final task = tasks[raw['requestId'] as String];
          if (task == null) {
            status = -5;
            break;
          }
          final model = task.modelId.toNativeUtf8(allocator: calloc);
          try {
            status = api.taskCancel(handle, model, task.taskId);
          } finally {
            calloc.free(model);
          }
          break;
        case 'unload':
          final modelId = raw['modelId'] as String;
          if (tasks.values.any((task) => task.modelId == modelId)) {
            status = -6;
            break;
          }
          final model = modelId.toNativeUtf8(allocator: calloc);
          try {
            status = api.modelUnload(handle, model);
            if (status == 0) loadedModels.remove(modelId);
          } finally {
            calloc.free(model);
          }
          break;
        case 'close':
          pollTimer.cancel();
          for (final entry in tasks.entries.toList()) {
            final model = entry.value.modelId.toNativeUtf8(allocator: calloc);
            try {
              api.taskCancel(handle, model, entry.value.taskId);
              api.taskRemove(handle, model, entry.value.taskId);
            } finally {
              calloc.free(model);
            }
          }
          tasks.clear();
          for (final modelId in loadedModels.toList()) {
            final model = modelId.toNativeUtf8(allocator: calloc);
            try {
              api.modelUnload(handle, model);
            } finally {
              calloc.free(model);
            }
          }
          loadedModels.clear();
          api.serviceDestroy(handle);
          parent.send(<String, Object?>{
            'type': 'reply',
            'requestId': requestId,
            'status': 0,
          });
          commands.close();
          return;
        default:
          status = -1;
      }
    } catch (error) {
      parent.send(<String, Object?>{
        'type': 'reply',
        'requestId': requestId,
        'status': -999,
        'message': error.toString(),
      });
      return;
    }

    parent.send(<String, Object?>{
      'type': 'reply',
      'requestId': requestId,
      'status': status,
    });
  });
}
