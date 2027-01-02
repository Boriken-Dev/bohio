import 'dart:async';

import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:caney/text.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'vault_ask.dart';
import 'vault_board.dart';
import 'vault_words.dart';

/// Lets the person choose a login that one of the [vaults] holds. Those for the machine at [near], an address, come first.
/// Null when they thought better of it. No password is read for it.
Future<VaultLogin?> chooseLogin(
  BuildContext context,
  Vaults vaults, {
  String? near,
}) => showShellDialog<VaultLogin>(
  context,
  maxWidth: 520,
  builder: (_) => _Choose(vaults: vaults, host: _hostOf(near)),
);

/// The host in `HOST`, `HOST:PORT`, `[HOST]:PORT` or an address with a protocol.
String? _hostOf(String? address) {
  if (address == null || address.isEmpty) return null;
  final whole = address.contains('://') ? address : 'x://$address';
  final host = Uri.tryParse(whole)?.host;
  return host == null || host.isEmpty ? address : host;
}

class _Choose extends StatefulWidget {
  const _Choose({required this.vaults, required this.host});

  final Vaults vaults;
  final String? host;

  @override
  State<_Choose> createState() => _ChooseState();
}

class _ChooseState extends State<_Choose> {
  late final _board = VaultBoard(widget.vaults)..addListener(_stands);
  final _query = TextEditingController();

  /// What each vault that was open holds, or why it did not say. It is asked once: a vault may be far away, and what is
  /// typed is looked for in what it said.
  final _found = <String, List<VaultLogin>>{};
  final _said = <String, String>{};

  /// What the vaults that each leads to did not say, a line for each.
  final _shut = <String, List<String>>{};
  final _asked = <String>{};

  @override
  void initState() {
    super.initState();
    unawaited(_board.read());
  }

  @override
  void dispose() {
    _board.dispose();
    _query.dispose();
    super.dispose();
  }

  List<VaultRow> get _rows => _board.rows ?? const [];

  void _stands() {
    for (final row in _rows) {
      if (row.state == VaultState.unlocked && _asked.add(row.name)) {
        unawaited(_list(row.name));
      }
    }
  }

  Future<void> _list(String vault) async {
    VaultLogins? found;
    String? said;
    try {
      found = await widget.vaults.logins(vault);
      said = found.why;
    } on VaultRefusal catch (refusal) {
      said = refusal.words;
    }
    if (!mounted) return;
    setState(() {
      if (found case VaultLogins(:final logins, :final shut)) {
        _found[vault] = logins;
        _shut[vault] = [
          for (final VaultShut(:name, :state) in shut ?? const <VaultShut>[])
            state == VaultState.locked
                ? '$name of $vault is locked. It is opened where it is shared from.'
                : '$name of $vault cannot be read now.',
        ];
      }
      if (said != null) _said[vault] = said;
    });
  }

  /// What holds every word that is typed: what is for this machine first, then by name.
  List<({VaultRow row, VaultLogin login})> _matches() {
    final words = _query.text.toLowerCase().split(' ');
    bool near(VaultLogin login) => switch (widget.host) {
      null => false,
      final host =>
        login.hosts.contains(host) ||
            // All another program's item says of its machine is its name.
            ((login.foreign ?? false) &&
                login.title.toLowerCase().contains(host.toLowerCase())),
    };
    bool holds(VaultLogin login) {
      final text = [
        login.title,
        ?login.account,
        ...login.hosts,
      ].join('\n').toLowerCase();
      return words.every(text.contains);
    }

    return [
      for (final row in _rows)
        for (final login in _found[row.name] ?? const <VaultLogin>[])
          if (holds(login)) (row: row, login: login),
    ]..sort((a, b) {
      final (first, second) = (near(a.login), near(b.login));
      if (first != second) return first ? -1 : 1;
      final (theirs, others) = (
        a.login.foreign ?? false,
        b.login.foreign ?? false,
      );
      if (theirs != others) return theirs ? 1 : -1;
      return a.login.title.toLowerCase().compareTo(b.login.title.toLowerCase());
    });
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_board, _query]),
    builder: (context, _) {
      final look = LookTokens.of(context);
      final rows = _rows;
      final closed = [
        for (final row in rows)
          if (row.state == VaultState.locked) row,
      ];
      final found = _matches();
      final waits =
          _asked.length > {..._found.keys, ..._said.keys}.length ||
          _board.asked.isNotEmpty ||
          _board.rows == null;
      return ShellDialog(
        title: 'Use a login from a vault',
        body: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: look.gap,
          children: [
            SearchField(
              key: const ValueKey('logins'),
              controller: _query,
              autofocus: true,
              hint: 'Name, user or machine',
              border: const OutlineInputBorder(),
            ),
            if (waits && _board.failed == null)
              const LinearProgressIndicator(minHeight: 2),
            if (_board.failed case final why?) _Wrong(why),
            for (final MapEntry(:key, :value) in _said.entries)
              _Wrong('$key: $value'),
            if (_board.rows != null && rows.isEmpty)
              const Text('There is no vault yet. Add one in the settings.')
            else if (!waits && found.isEmpty && _found.isNotEmpty)
              const Text(
                'No login matches. What is in a locked vault is not listed.',
              ),
            if (found.isNotEmpty)
              ConstrainedBox(
                constraints: const BoxConstraints(maxHeight: 360),
                child: Material(
                  type: MaterialType.transparency,
                  child: ListView.builder(
                    shrinkWrap: true,
                    itemCount: found.length,
                    itemBuilder: (context, at) => _tile(found[at]),
                  ),
                ),
              ),
            for (final line in _shut.values.expand((lines) => lines))
              Text(oneLine(line), style: TextStyle(color: look.muted)),
            for (final row in closed)
              Row(
                spacing: look.gap,
                children: [
                  Expanded(child: Text('${row.name} is locked')),
                  if (row.takesSecret)
                    TextButton(
                      onPressed: () => unawaited(leadTo(context, _board, row)),
                      child: const Text('Open'),
                    ),
                ],
              ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
        ],
      );
    },
  );

  Widget _tile(({VaultRow row, VaultLogin login}) each) {
    final (:row, :login) = each;
    final told = [
      ?login.account,
      ...login.hosts.take(2),
      login.vault == null ? row.name : '${row.name}/${login.vault}',
      if (login.foreign ?? false) 'of another program',
    ];
    return ListTile(
      dense: true,
      title: Text(oneLine(login.title), overflow: TextOverflow.ellipsis),
      subtitle: Text(
        oneLine(told.join(' · ')),
        overflow: TextOverflow.ellipsis,
      ),
      onTap: () => Navigator.of(context).pop(login),
    );
  }
}

class _Wrong extends StatelessWidget {
  const _Wrong(this.why);

  final String why;

  @override
  Widget build(BuildContext context) => Text(
    sentence(why),
    style: TextStyle(color: Theme.of(context).colorScheme.error),
  );
}
