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
  });
}
