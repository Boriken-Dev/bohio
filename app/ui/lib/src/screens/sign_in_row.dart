import 'dart:async';

import 'package:caney/look.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'choose_login.dart';
import 'keep_password.dart';

/// Which password a record uses: a login that a vault holds, one that is typed now and kept, or what it inherits.
class PasswordRow extends StatefulWidget {
  const PasswordRow({
    super.key,
    required this.vaults,
    required this.reference,
    required this.onChanged,
    required this.name,
    required this.usual,
    this.near,
    this.account,
    this.inherited,
    this.replaceable = true,
  });

  final Vaults vaults;

  /// Where the password is kept; null for none of its own.
  final String? reference;

  /// Told the reference, and the login that was chosen; null for none.
  final void Function(String? reference, VaultLogin? login) onChanged;

  /// What the record is called, the address it is at and the account it signs in to.
  final String name;
  final String? near, account;

  /// The place a new password is kept in, unless the person picks another.
  final String usual;

  /// Who gives it one when it has none of its own.
  final String? inherited;

  /// Whether a new password may take the place of the one there is: nothing else uses it.
  final bool replaceable;

  @override
  State<PasswordRow> createState() => _PasswordRowState();
}

class _PasswordRowState extends State<PasswordRow> {
  /// What the logins that were seen are called, by their references.
  final _titles = <String, String>{};

  @override
  void initState() {
    super.initState();
    if (widget.reference case final reference?) unawaited(_look(reference));
  }

  static String _said(VaultLogin login) =>
      [login.title, ?login.account].join(' \u00b7 ');

  /// The vault a reference names, and the one within it.
  static String? _placeOf(String reference) {
    final parts = reference.split('#').first.split('/');
    if (parts.length < 2 || !parts.first.startsWith('secret:')) return null;
    final vault = parts.first.substring('secret:'.length);
    final item = parts.sublist(1).join('/').split('%2F');
    return item.length > 1 ? '$vault/${item.first}' : vault;
  }

  /// Finds what the login is called, in a vault that is open. Nobody is asked to open one for it.
  Future<void> _look(String reference) async {
    final vault = _placeOf(reference)?.split('/').first;
    if (vault == null) return;
    try {
      final row = await widget.vaults.vault(vault);
      if (row.state != VaultState.unlocked) return;
      final found = await widget.vaults.logins(vault);
      for (final login in found.logins) {
        if (login.reference != reference) continue;
        if (mounted) setState(() => _titles[reference] = _said(login));
        return;
      }
    } on VaultRefusal {
      // Where it is kept is still said.
    }
  }

  Future<void> _choose() async {
    final chosen = await chooseLogin(context, widget.vaults, near: widget.near);
    if (chosen == null || !mounted) return;
    _titles[chosen.reference] = _said(chosen);
    widget.onChanged(chosen.reference, chosen);
  }

  Future<void> _type() async {
    final kept = await keepPassword(
      context,
      widget.vaults,
      name: widget.name,
      usual: widget.usual,
      account: widget.account,
      replaces: widget.replaceable ? widget.reference : null,
    );
    if (kept != null && mounted) widget.onChanged(kept, null);
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final reference = widget.reference;
    final place = reference == null ? null : _placeOf(reference);
    final said = switch (reference) {
      null when widget.inherited != null =>
        'A kept one, from ${widget.inherited}',
      null => 'None: you are asked when you connect',
      _ => [?_titles[reference], 'in ${place ?? 'a file'}'].join(', '),
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        InputDecorator(
          decoration: const InputDecoration(
            labelText: 'Password',
            border: OutlineInputBorder(),
          ),
          child: Text(
            '${said[0].toUpperCase()}${said.substring(1)}',
            style: reference == null ? TextStyle(color: look.muted) : null,
          ),
        ),
        Wrap(
          children: [
            TextButton(
              onPressed: () => unawaited(_choose()),
              child: const Text('Choose a login'),
            ),
            TextButton(
              onPressed: () => unawaited(_type()),
              child: const Text('Type a password'),
            ),
            if (reference != null)
              TextButton(
                onPressed: () => widget.onChanged(null, null),
                child: const Text('Stop using it'),
              ),
          ],
        ),
      ],
    );
  }
}
