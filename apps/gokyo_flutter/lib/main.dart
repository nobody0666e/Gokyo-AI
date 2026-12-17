import 'package:flutter/material.dart';
import 'package:gokyo_flutter/src/rust/api.dart';
import 'package:gokyo_flutter/src/rust/frb_generated.dart';
import 'package:gokyo_flutter/src/rust/lib.dart';

Future<BridgeStatus> loadNativeBridge() async {
  await RustLib.init();
  return getBridgeStatus();
}

Future<ValidatedRequest> validateNativeRequest({
  required String requestId,
  required String input,
}) {
  return validateRequest(requestId: requestId, input: input);
}

void main() {
  runApp(const GokyoApp());
}

class GokyoApp extends StatelessWidget {
  const GokyoApp({super.key});

  static const Color gokyoRed = Color(0xFFE53945);
  static const Color gokyoBlue = Color(0xFF2878D0);
  static const Color gokyoBlack = Color(0xFF101114);

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Gokyo AI',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        brightness: Brightness.dark,
        scaffoldBackgroundColor: gokyoBlack,
        colorScheme: const ColorScheme.dark(
          primary: gokyoRed,
          secondary: gokyoBlue,
          surface: Color(0xFF1A1C22),
        ),
        useMaterial3: true,
      ),
      home: const GokyoHomePage(),
    );
  }
}

class GokyoHomePage extends StatefulWidget {
  const GokyoHomePage({
    super.key,
    this.loadBridge = loadNativeBridge,
    this.validateRequest = validateNativeRequest,
  });

  final Future<BridgeStatus> Function() loadBridge;
  final Future<ValidatedRequest> Function({
    required String requestId,
    required String input,
  }) validateRequest;

  @override
  State<GokyoHomePage> createState() => _GokyoHomePageState();
}

class _GokyoHomePageState extends State<GokyoHomePage> {
  late Future<BridgeStatus> _bridgeStatus;
  final TextEditingController _requestController = TextEditingController();
  bool _isValidating = false;
  String? _validationMessage;

  @override
  void initState() {
    super.initState();
    _bridgeStatus = widget.loadBridge();
  }

  @override
  void dispose() {
    _requestController.dispose();
    super.dispose();
  }

  void _retryBridgeInitialization() {
    setState(() {
      _bridgeStatus = widget.loadBridge();
      _validationMessage = null;
    });
  }

  Future<void> _validateInput() async {
    final input = _requestController.text.trim();
    if (input.isEmpty || _isValidating) return;

    setState(() {
      _isValidating = true;
      _validationMessage = null;
    });

    try {
      final result = await widget.validateRequest(
        requestId: 'ui-${DateTime.now().microsecondsSinceEpoch}',
        input: input,
      );
      if (!mounted) return;
      setState(() {
        _validationMessage = 'Validated by Rust Core: ${result.requestId}';
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _validationMessage = 'Validation failed: $error';
      });
    } finally {
      if (mounted) {
        setState(() {
          _isValidating = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Gokyo AI'),
        actions: const [
          Padding(
            padding: EdgeInsets.symmetric(horizontal: 16),
            child: Icon(Icons.hub_outlined),
          ),
        ],
      ),
      body: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 640),
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                const SizedBox(height: 24),
                const Icon(
                  Icons.auto_awesome,
                  size: 56,
                  color: GokyoApp.gokyoRed,
                ),
                const SizedBox(height: 20),
                Text(
                  'Gokyo AI Core Alpha',
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.headlineSmall,
                ),
                const SizedBox(height: 10),
                Text(
                  'Flutter is connected to the typed Rust bridge API.',
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                const SizedBox(height: 28),
                FutureBuilder<BridgeStatus>(
                  future: _bridgeStatus,
                  builder: (context, snapshot) {
                    if (snapshot.connectionState != ConnectionState.done) {
                      return const Card(
                        child: ListTile(
                          leading: SizedBox(
                            width: 22,
                            height: 22,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          ),
                          title: Text('Rust bridge'),
                          subtitle: Text('Initializing native bridge...'),
                        ),
                      );
                    }

                    if (snapshot.hasError || !snapshot.hasData) {
                      return Card(
                        child: ListTile(
                          leading: const Icon(
                            Icons.link_off,
                            color: GokyoApp.gokyoRed,
                          ),
                          title: const Text('Rust bridge unavailable'),
                          subtitle: const Text(
                            'Build the gokyo_bridge native library, then retry.',
                          ),
                          trailing: IconButton(
                            tooltip: 'Retry bridge initialization',
                            onPressed: _retryBridgeInitialization,
                            icon: const Icon(Icons.refresh),
                          ),
                        ),
                      );
                    }

                    final status = snapshot.requireData;
                    return Card(
                      child: ListTile(
                        leading: Icon(
                          status.initialized ? Icons.link : Icons.link_off,
                          color: status.initialized
                              ? GokyoApp.gokyoBlue
                              : GokyoApp.gokyoRed,
                        ),
                        title: const Text('Rust bridge'),
                        subtitle: Text(
                          'Initialized • bridge v${status.bridgeVersion}',
                        ),
                        trailing: const Icon(
                          Icons.circle,
                          size: 10,
                          color: GokyoApp.gokyoBlue,
                        ),
                      ),
                    );
                  },
                ),
                FutureBuilder<BridgeStatus>(
                  future: _bridgeStatus,
                  builder: (context, snapshot) {
                    final connected =
                        snapshot.hasData && snapshot.data!.runtimeConnected;
                    return Card(
                      child: ListTile(
                        leading: const Icon(
                          Icons.memory,
                          color: GokyoApp.gokyoBlue,
                        ),
                        title: const Text('Model runtime'),
                        subtitle: Text(
                          connected ? 'Connected' : 'Not connected yet',
                        ),
                        trailing: Icon(
                          connected ? Icons.check_circle : Icons.circle_outlined,
                          size: 16,
                        ),
                      ),
                    );
                  },
                ),
                const SizedBox(height: 20),
                Text(
                  'Test a request through Rust Core',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
                const SizedBox(height: 10),
                TextField(
                  controller: _requestController,
                  minLines: 2,
                  maxLines: 4,
                  decoration: const InputDecoration(
                    border: OutlineInputBorder(),
                    hintText: 'Enter a short request...',
                  ),
                ),
                const SizedBox(height: 12),
                FutureBuilder<BridgeStatus>(
                  future: _bridgeStatus,
                  builder: (context, snapshot) {
                    final ready = snapshot.hasData &&
                        snapshot.data!.initialized &&
                        !snapshot.hasError;
                    return FilledButton.icon(
                      onPressed: ready && !_isValidating ? _validateInput : null,
                      icon: _isValidating
                          ? const SizedBox(
                              width: 18,
                              height: 18,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            )
                          : const Icon(Icons.verified_outlined),
                      label: Text(
                        _isValidating ? 'Validating...' : 'Validate with Core',
                      ),
                    );
                  },
                ),
                if (_validationMessage != null) ...[
                  const SizedBox(height: 12),
                  Semantics(
                    liveRegion: true,
                    child: Text(
                      _validationMessage!,
                      key: const ValueKey('validation-result'),
                    ),
                  ),
                ],
                const SizedBox(height: 20),
                const Card(
                  child: ListTile(
                    leading: Icon(Icons.folder_outlined),
                    title: Text('Projects'),
                    subtitle: Text(
                      'Project workspace is under development',
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
