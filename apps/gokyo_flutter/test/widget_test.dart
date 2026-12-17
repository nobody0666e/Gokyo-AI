import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gokyo_flutter/main.dart';
import 'package:gokyo_flutter/src/rust/lib.dart';

void main() {
  testWidgets('shows a connected Rust bridge status', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: GokyoHomePage(
          loadBridge: () async => const BridgeStatus(
            initialized: true,
            runtimeConnected: false,
            bridgeVersion: '0.1.0',
          ),
        ),
      ),
    );

    await tester.pumpAndSettle();

    expect(find.text('Gokyo AI Core Alpha'), findsOneWidget);
    expect(find.text('Rust bridge'), findsOneWidget);
    expect(find.text('Initialized • bridge v0.1.0'), findsOneWidget);
    expect(find.text('Not connected yet'), findsOneWidget);
    expect(find.text('Test a request through Rust Core'), findsOneWidget);
  });

  testWidgets('validates a request through the injected Core API',
      (tester) async {
    String? receivedInput;
    String? receivedRequestId;

    await tester.pumpWidget(
      MaterialApp(
        home: GokyoHomePage(
          loadBridge: () async => const BridgeStatus(
            initialized: true,
            runtimeConnected: false,
            bridgeVersion: '0.1.0',
          ),
          validateRequest: ({
            required requestId,
            required input,
          }) async {
            receivedRequestId = requestId;
            receivedInput = input;
            return ValidatedRequest(requestId: requestId, input: input);
          },
        ),
      ),
    );

    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'Hello from Flutter');
    await tester.tap(find.text('Validate with Core'));
    await tester.pumpAndSettle();

    expect(receivedInput, 'Hello from Flutter');
    expect(receivedRequestId, startsWith('ui-'));
    expect(find.textContaining('Validated by Rust Core:'), findsOneWidget);
  });

  testWidgets('shows a recoverable state when native bridge is missing',
      (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: GokyoHomePage(
          loadBridge: () => Future<BridgeStatus>.error(
            StateError('native library unavailable'),
          ),
        ),
      ),
    );

    await tester.pumpAndSettle();

    expect(find.text('Rust bridge unavailable'), findsOneWidget);
    expect(find.text('Build the gokyo_bridge native library, then retry.'),
        findsOneWidget);
    expect(find.byTooltip('Retry bridge initialization'), findsOneWidget);
    expect(tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Validate with Core'),
    ).onPressed, isNull);
  });
}
