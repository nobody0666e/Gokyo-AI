import 'package:material_ui/material_ui.dart';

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

class GokyoHomePage extends StatelessWidget {
  const GokyoHomePage({super.key});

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
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                const Icon(Icons.auto_awesome, size: 56, color: GokyoApp.gokyoRed),
                const SizedBox(height: 20),
                Text(
                  'Gokyo AI Core Alpha',
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.headlineSmall,
                ),
                const SizedBox(height: 10),
                Text(
                  'The application shell is ready for the Core and model adapter integration.',
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                const SizedBox(height: 28),
                const Card(
                  child: ListTile(
                    leading: Icon(Icons.memory, color: GokyoApp.gokyoBlue),
                    title: Text('Model runtime'),
                    subtitle: Text('Not connected yet'),
                    trailing: Icon(Icons.circle_outlined, size: 12),
                  ),
                ),
                const Card(
                  child: ListTile(
                    leading: Icon(Icons.folder_outlined),
                    title: Text('Projects'),
                    subtitle: Text('Project workspace is under development'),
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
