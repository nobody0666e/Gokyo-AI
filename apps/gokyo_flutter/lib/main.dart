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

class GokyoHomePage extends StatefulWidget {
  const GokyoHomePage({super.key});

  @override
  State<GokyoHomePage> createState() => _GokyoHomePageState();
}

class _GokyoHomePageState extends State<GokyoHomePage> {
  final List<String> _projects = [];

  Future<void> _createProject() async {
    var projectName = '';
    final name = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Create project'),
        content: TextField(
          autofocus: true,
          textCapitalization: TextCapitalization.sentences,
          decoration: const InputDecoration(
            labelText: 'Project name',
            hintText: 'My first project',
          ),
          onChanged: (value) => projectName = value,
          onSubmitted: (value) => Navigator.of(context).pop(value),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(projectName),
            child: const Text('Create'),
          ),
        ],
      ),
    );

    final normalizedName = name?.trim();
    if (normalizedName == null ||
        normalizedName.isEmpty ||
        !mounted ||
        _projects.any(
          (project) => project.toLowerCase() == normalizedName.toLowerCase(),
        )) {
      return;
    }

    setState(() {
      _projects.add(normalizedName);
    });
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
      floatingActionButton: FloatingActionButton.extended(
        onPressed: _createProject,
        icon: const Icon(Icons.add),
        label: const Text('New project'),
      ),
      body: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 720),
          child: ListView(
            padding: const EdgeInsets.all(24),
            children: [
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
                'Your workspace for AI-powered projects.',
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
              const SizedBox(height: 24),
              Row(
                children: [
                  Expanded(
                    child: Text(
                      'Projects',
                      style: Theme.of(context).textTheme.titleLarge,
                    ),
                  ),
                  Text(
                    '${_projects.length}',
                    key: const ValueKey('project-count'),
                    style: Theme.of(context).textTheme.labelLarge,
                  ),
                ],
              ),
              const SizedBox(height: 12),
              if (_projects.isEmpty)
                const Card(
                  child: Padding(
                    padding: EdgeInsets.all(24),
                    child: Column(
                      children: [
                        Icon(Icons.folder_open_outlined, size: 36),
                        SizedBox(height: 12),
                        Text('No projects yet'),
                        SizedBox(height: 4),
                        Text('Create a project to start your workspace.'),
                      ],
                    ),
                  ),
                )
              else
                ..._projects.map(
                  (project) => Card(
                    child: ListTile(
                      leading: const Icon(Icons.folder_outlined),
                      title: Text(project),
                      subtitle: const Text('Created in this session'),
                    ),
                  ),
                ),
              const SizedBox(height: 88),
            ],
          ),
        ),
      ),
    );
  }
}
