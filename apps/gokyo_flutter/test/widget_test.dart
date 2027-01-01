import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:gokyo_flutter/main.dart';

void main() {
  testWidgets('shows the Gokyo Alpha home screen and runtime status', (
    tester,
  ) async {
    await tester.pumpWidget(const GokyoApp());

    expect(find.text('Gokyo AI Core Alpha'), findsOneWidget);
    expect(find.text('Model runtime'), findsOneWidget);
    expect(find.text('Not connected yet'), findsOneWidget);
    expect(find.text('No projects yet'), findsOneWidget);
  });

  testWidgets('creates a project in the current workspace session', (
    tester,
  ) async {
    await tester.pumpWidget(const GokyoApp());

    await tester.tap(find.text('New project'));
    await tester.pumpAndSettle();

    await tester.enterText(find.byType(TextField), 'Game prototype');
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();

    expect(find.text('Game prototype'), findsOneWidget);
    expect(find.text('Created in this session'), findsOneWidget);
    expect(find.text('No projects yet'), findsNothing);
    expect(find.text('1'), findsOneWidget);
  });

  testWidgets('trims whitespace around project names', (tester) async {
    await tester.pumpWidget(const GokyoApp());

    await tester.tap(find.text('New project'));
    await tester.pumpAndSettle();

    await tester.enterText(find.byType(TextField), '  Game prototype  ');
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();

    expect(find.text('Game prototype'), findsOneWidget);
    expect(find.text('  Game prototype  '), findsNothing);
    expect(find.text('1'), findsOneWidget);
  });

  testWidgets('does not create a project with an empty name', (tester) async {
    await tester.pumpWidget(const GokyoApp());

    await tester.tap(find.text('New project'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();

    expect(find.text('No projects yet'), findsOneWidget);
    expect(find.text('0'), findsOneWidget);
  });

  testWidgets('does not create project names that differ only by case', (tester) async {
    await tester.pumpWidget(const GokyoApp());

    Future<void> createProject(String name) async {
      await tester.tap(find.text('New project'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), name);
      await tester.tap(find.text('Create'));
      await tester.pumpAndSettle();
    }

    await createProject('Game prototype');
    await createProject('game prototype');

    expect(find.text('Game prototype'), findsOneWidget);
    expect(find.text('game prototype'), findsNothing);
    expect(find.text('1'), findsOneWidget);
  });

  testWidgets('does not create duplicate project names', (tester) async {
    await tester.pumpWidget(const GokyoApp());

    Future<void> createProject(String name) async {
      await tester.tap(find.text('New project'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), name);
      await tester.tap(find.text('Create'));
      await tester.pumpAndSettle();
    }

    await createProject('Game prototype');
    await createProject('Game prototype');

    expect(find.text('Game prototype'), findsOneWidget);
    expect(find.text('1'), findsOneWidget);
  });
}
