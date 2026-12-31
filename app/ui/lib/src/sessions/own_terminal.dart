import 'dart:io';

/// Starts a program and leaves it running. Throws a [ProcessException] where there is none.
typedef Starts = Future<void> Function(String program, List<String> arguments);

/// Opens a kept connection in the terminal program of this computer, where `bohio-app-cli` connects.
///
/// Each word goes to the terminal as an argument of its own, never through a shell, and a connection goes by its id.
class OwnTerminal {
  OwnTerminal({
    this.config,
    String? system,
    Map<String, String>? environment,
    String? beside,
    this.starts = _start,
  }) : _system = system ?? Platform.operatingSystem,
       _environment = environment ?? Platform.environment,
       _beside = beside ?? File(Platform.resolvedExecutable).parent.path;

  /// The `bohio-app.cfg` the app itself was told to read.
  final String? config;

  final Starts starts;
  final String _system;
  final Map<String, String> _environment;
  final String _beside;

  /// The terminals of a Unix desktop, and what stands before a command for each. Only what takes the command as separate
  /// words is here: `-e` of GNOME's and Xfce's takes one text and splits it again.
  static const _terminals = {
    'x-terminal-emulator': ['-e'],
    'gnome-terminal': ['--'],
    'ptyxis': ['--'],
    'konsole': ['-e'],
    'xfce4-terminal': ['-x'],
    'mate-terminal': ['-x'],
    'terminator': ['-x'],
    'wezterm': ['start', '--'],
    'kitty': <String>[],
    'alacritty': ['-e'],
    'foot': <String>[],
    'st': ['-e'],
    'urxvt': ['-e'],
    'rxvt': ['-e'],
    'xterm': ['-e'],
  };

  /// Opens the kept connection [id]. Answers why it could not, for a person.
  Future<String?> open(String id) async {
    final windows = _system == 'windows';
    final file = windows ? 'bohio-app-cli.exe' : 'bohio-app-cli';
    final search = _environment[windows ? 'Path' : 'PATH'] ?? '';
    final program = [_beside, ...search.split(windows ? ';' : ':')]
        // An empty entry would be wherever the app was started.
        .where((folder) => folder.isNotEmpty)
        .map((folder) => '$folder${windows ? r'\' : '/'}$file')
        .where((path) => File(path).existsSync())
        .firstOrNull;
    if (program == null) {
      return 'The command line of the app is not installed: there is no $file in $_beside or on the search path (PATH)';
    }
    final command = [
      program,
      if (config case final config?) ...['--config', config],
      'connect',
      '--terminal',
      '--id',
      id,
    ];
    final ways = switch (_system) {
      // A console of its own where Windows Terminal is not installed.
      'windows' => [('wt.exe', command), ('conhost.exe', command)],
      'macos' => [
        ('/usr/bin/open', [_script(command)]),
      ],
      _ => [
        if (_environment['TERMINAL'] case final chosen? when chosen.isNotEmpty)
          (
            chosen,
            [
              ...(_terminals[chosen.split('/').last] ?? const ['-e']),
              ...command,
            ],
          ),
        for (final MapEntry(key: name, value: before) in _terminals.entries)
          (name, [...before, ...command]),
      ],
    };
    for (final (terminal, arguments) in ways) {
      try {
        await starts(terminal, arguments);
        return null;
      } on ProcessException {
        continue;
      }
    }
    return windows || _system == 'macos'
        ? 'The terminal of this computer could not be started'
        : 'No terminal program was found. TERMINAL names the one to use';
  }

  /// A file that runs [command] and takes itself away: the terminals of macOS are given a file, not a command.
  static String _script(List<String> command) {
    final words = [
      for (final word in command) "'${word.replaceAll("'", r"'\''")}'",
    ];
    final folder = Directory.systemTemp.createTempSync('bohio-app-');
    final file = File('${folder.path}/bohio.command')
      ..writeAsStringSync(
        '#!/bin/sh\nrm -rf "\${0%/*}"\nexec ${words.join(' ')}\n',
      );
    Process.runSync('/bin/chmod', ['700', file.path]);
    return file.path;
  }

  static Future<void> _start(String program, List<String> arguments) =>
      Process.start(program, arguments, mode: ProcessStartMode.detached);
}
