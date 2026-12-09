import 'package:flutter_test/flutter_test.dart';
import 'package:gokyo_flutter/main.dart';

void main() {
  testWidgets('shows the Gokyo Alpha home screen', (tester) async {
    await tester.pumpWidget(const GokyoApp());

    expect(find.text('Gokyo AI Core Alpha'), findsOneWidget);
    expect(find.text('Model runtime'), findsOneWidget);
    expect(find.text('Not connected yet'), findsOneWidget);
  });
}
