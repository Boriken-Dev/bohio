import 'dart:async';

import 'package:caney/look.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'choose_login.dart';
import 'keep_password.dart';

/// Where a record has its user name and password from.
enum SignInBy { inherited, login, typed }

/// How a record signs in: with a login that a vault holds, with what is typed here, or with what it inherits.
class SignInRow extends StatefulWidget {
  const SignInRow({
    super.key,
    required this.vaults,
    required this.reference,
    required this.account,
    required this.userName,
    required this.onPassword,
    required this.onInherit,
    required this.name,
    required this.usual,
    this.near,
    this.inheritedAccount,
    this.accountFrom,
    this.passwordFrom,
    this.replaceable = true,
  });

  final Vaults vaults;

  /// Where the password is kept; null for none of its own.
  final String? reference;

  /// The user name the record itself says; empty for none whatever is inherited.
  final String? account;

  /// The field for it.
  final Widget userName;

  /// Told the reference, and the login that was chosen, whose user name is then the record's; null for none.
  final void Function(String? reference, VaultLogin? login) onPassword;

  /// Told that the record is to say nothing of its own.
  final VoidCallback onInherit;

  /// What the record is called, and the address it is at.
  final String name;
  final String? near;

  /// The place a new password is kept in, unless the person picks another.
  final String usual;

  /// The user name it has when it says none, and who gives it one and a password.
  final String? inheritedAccount, accountFrom, passwordFrom;

  /// Whether a new password may take the place of the one there is: nothing else uses it.
  final bool replaceable;

  @override
  State<SignInRow> createState() => _SignInRowState();
}

class _SignInRowState extends State<SignInRow> {
  /// The logins that were seen, by their references.
  final _seen = <String, VaultLogin>{};

  /// What the person chose here; null while what the record says tells it.
  SignInBy? _chosen;

  /// How often a login was chosen or thought better of.
  var _turns = 0;

  /// Whether the login that is used says no user name, so that it is asked beside it.
  late bool _asksName = widget.reference != null && widget.account == null;

  @override
  void initState() {
    super.initState();
    if (widget.reference case final reference?) unawaited(_look(reference));
  }

  String? get _from => widget.accountFrom ?? widget.passwordFrom;

  SignInBy get _by => switch (_chosen) {
    SignInBy.inherited when _from == null => SignInBy.typed,
    final chosen? => chosen,
    null when widget.reference != null => SignInBy.login,
    null when widget.account == null && _from != null => SignInBy.inherited,
    null => SignInBy.typed,
  };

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
        if (mounted) setState(() => _seen[reference] = login);
        return;
      }
    } on VaultRefusal {
      // Where it is kept is still said.
    }
  }

  Future<void> _choose() async {
    final login = await chooseLogin(context, widget.vaults, near: widget.near);
    if (!mounted) return;
    setState(() {
      _turns++;
      if (login == null) return;
      _seen[login.reference] = login;
      _chosen = SignInBy.login;
      _asksName = login.account == null;
    });
    if (login != null) widget.onPassword(login.reference, login);
  }

  Future<void> _type() async {
    final account = widget.account ?? widget.inheritedAccount;
    final kept = await keepPassword(
      context,
      widget.vaults,
      name: widget.name,
      usual: widget.usual,
      account: account == null || account.isEmpty ? null : account,
      replaces: widget.replaceable ? widget.reference : null,
    );
    if (kept != null && mounted) widget.onPassword(kept, null);
  }

  void _turnTo(SignInBy? by) {
    if (by == null || by == _by) return;
    switch (by) {
      case SignInBy.login:
        unawaited(_choose());
      case SignInBy.inherited:
        setState(() => _chosen = by);
        widget.onInherit();
      case SignInBy.typed:
        setState(() => _chosen = by);
        // The login of a vault is not what is typed here.
        if (widget.reference != null) widget.onPassword(null, null);
    }
  }

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final by = _by;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: look.gap,
      children: [
        DropdownButtonFormField<SignInBy>(
          // It keeps what was pressed. Made anew it shows what is the case, as when choosing a login was thought better of.
          key: ValueKey(('sign-in', by, _from, _turns)),
          isExpanded: true,
          initialValue: by,
          decoration: const InputDecoration(
            labelText: 'Sign in with',
            border: OutlineInputBorder(),
          ),
          items: [
            if (_from case final from?)
              DropdownMenuItem(
                value: SignInBy.inherited,
                child: Text(
                  'The same as $from',
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            const DropdownMenuItem(
              value: SignInBy.login,
              child: Text('A saved login'),
            ),
            const DropdownMenuItem(
              value: SignInBy.typed,
              child: Text('A user name and password typed here'),
            ),
          ],
          onChanged: _turnTo,
        ),
        ...switch (by) {
          SignInBy.inherited => [_inherited(look)],
          SignInBy.login => [_login(), if (_asksName) widget.userName],
          SignInBy.typed => [widget.userName, _password(look)],
        },
      ],
    );
  }

  Widget _inherited(LookTokens look) {
    final name = widget.inheritedAccount ?? '';
    return Text(
      [
        name.isEmpty ? 'No user name' : 'User name $name',
        widget.passwordFrom == null
            ? 'you are asked for the password when you connect'
            : 'with its kept password',
      ].join(', '),
      style: TextStyle(color: look.muted),
    );
  }

  Widget _login() {
    final reference = widget.reference;
    final place = reference == null ? null : _placeOf(reference);
    final login = _seen[reference];
    final title = login?.title;
    final account = login?.account ?? widget.account ?? '';
    return _Shown(
      label: 'Login',
      text: [
        [?title, if (account.isNotEmpty) account].join(' \u00b7 '),
        'in ${place ?? 'a file'}',
      ].where((each) => each.isNotEmpty).join(', '),
      actions: [
        TextButton(
          onPressed: () => unawaited(_choose()),
          child: const Text('Choose another'),
        ),
      ],
    );
  }

  Widget _password(LookTokens look) {
    final reference = widget.reference;
    return _Shown(
      label: 'Password',
      text: reference == null
          ? 'None: you are asked when you connect'
          : 'Kept in ${_placeOf(reference) ?? 'a file'}',
      muted: reference == null ? look.muted : null,
      actions: [
        TextButton(
          onPressed: () => unawaited(_type()),
          child: const Text('Type a password'),
        ),
        if (reference != null)
          TextButton(
            onPressed: () => widget.onPassword(null, null),
            child: const Text('Stop using it'),
          ),
      ],
    );
  }
}

/// What is used, and what can be done about it.
class _Shown extends StatelessWidget {
  const _Shown({
    required this.label,
    required this.text,
    required this.actions,
    this.muted,
  });

  final String label, text;
  final List<Widget> actions;
  final Color? muted;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      InputDecorator(
        decoration: InputDecoration(
          labelText: label,
          border: const OutlineInputBorder(),
        ),
        child: Text(
          '${text[0].toUpperCase()}${text.substring(1)}',
          style: muted == null ? null : TextStyle(color: muted),
        ),
      ),
      Wrap(children: actions),
    ],
  );
}
