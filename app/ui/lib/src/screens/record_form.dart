import 'dart:async';

import 'package:caney_forms/caney_forms.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import 'sign_in_row.dart';
import 'record_actions.dart';
import 'words.dart';
import 'vault_words.dart';

/// Lets a person fill in [record], a kept one or a new one, and keeps it. Completes with what was kept, or null.
///
/// With [once] it is a connection to open and not to keep, and nothing is kept. Its password is asked when it is needed.
Future<Record?> fillIn(
  BuildContext context,
  Shelf shelf,
  Vaults vaults,
  Record record, {
  bool once = false,
}) async {
  final draft = RecordDraft(shelf, shelf.forms(), record);
  Record? kept;
  await showCaneyFormDialog(
    context,
    title: once
        ? 'Open once'
        : draft.isNew
        ? 'New ${record.kind}'
        : record.name,
    leading: Icon(iconOf(record)),
    maxWidth: 640,
    builder: (_) => _RecordForm(
      draft: draft,
      vaults: once ? null : vaults,
      once: once,
      onKept: (it) => kept = it,
    ),
  );
  draft.dispose();
  return kept;
}

/// A record while it is filled in. It tells when what is inherited is known anew.
class RecordDraft extends ChangeNotifier {
  RecordDraft(this.shelf, this._forms, this.record)
    : _revision = shelf.revisionOf(record.id) {
    final drawn = _forms.records[record.kind]!;
    final schema = drawn.schema! as Map<String, Object?>;
    _fields = {...(schema['properties']! as Map<String, Object?>).keys};
    final held = record.toDart();
    model = FormModel(
      schema: schema,
      form: drawn.form! as Map<String, Object?>,
      value: {for (final field in _fields) field: ?held[field]},
      words: _Words(this),
      partFor: _partFor,
    );
    model.addListener(_read);
    _read();
  }

  final Shelf shelf;
  final Forms _forms;

  /// As it was when the form opened.
  final Record record;
  final int? _revision;
  late final Set<String> _fields;
  late final FormModel model;

  /// What each field gets when it is left empty, and from whom.
  Map<String, ({String text, String from})> inherited = const {};

  bool get isNew => _revision == null;

  /// The record as it stands. What the form does not draw stays as it was.
  Record get filled {
    final value = model.value();
    return record.changed({
      for (final field in _fields) field: value[field],
      if (passwordChanged) 'secrets': _secretsWith(password),
    });
  }

  /// The reference to the password it uses; null for none of its own.
  late String? password = secretsOf(record)['password'] as String?;

  bool get passwordChanged => password != secretsOf(record)['password'];

  /// Whether nothing else uses the password there is.
  bool get passwordIsItsOwn => !shelf.all.any(
    (each) => each.id != record.id && secretsOf(each).values.contains(password),
  );

  Map<String, Object?> _secretsWith(String? password) => {
    ...secretsOf(record)..remove('password'),
    'password': ?password,
  };

  /// Takes [reference] as its password, and the user name of [login] with it.
  void usePassword(String? reference, VaultLogin? login) {
    password = reference;
    if (login?.account case final account?) {
      model.setValue('username', account);
    }
    notifyListeners();
  }

  /// Says neither a user name nor a password, so that both are inherited.
  void inheritLogin() {
    password = null;
    model.remove('username');
    notifyListeners();
  }

  Future<void> keep(Record filled) => shelf.save(filled, over: _revision);

  // What was asked last, whose answer alone says something.
  int _asked = 0;
  bool _over = false;

  @override
  void dispose() {
    _over = true;
    model
      ..removeListener(_read)
      ..dispose();
    super.dispose();
  }

  /// The settings of a connection are those of its protocol, the settings of a source those of its provider.
  FormPart? _partFor(FormFieldSlot field) {
    if (field.path != 'options') return null;
    FormPart part(String of, Object? schema, Object? form) => FormPartReady(
      of,
      schema: schema! as Map<String, Object?>,
      form: form! as Map<String, Object?>,
    );
    if (record is Source) {
      final provider = field.model.read('provider');
      final settings = _forms.seekers?[provider];
      return settings == null
          ? null
          : part('$provider', settings.schema, settings.form);
    }
    final scheme = field.model.read('scheme');
    final settings = _forms.settings[scheme];
    return settings == null
        ? null
        : part('$scheme', settings.schema, settings.form);
  }

  /// What is said under the address after one was taken apart.
  String? get said => _said;
  String? _said;

  static final _withPort = RegExp(r'^[^:/@\s]+:\d+$');

  /// Puts the parts of a whole address, typed or pasted in the place of the host's name, where they belong. Throws a
  /// [GuatiaoException] that says why when it does not read.
  Future<void> takeApart() async {
    final text = model.read('address');
    if (record is! Connection || text is! String) return;
    final whole = text.contains('://');
    if (!whole &&
        !text.startsWith('[') &&
        !text.contains('@') &&
        !_withPort.hasMatch(text.trim())) {
      return;
    }
    final Typed(
      :scheme,
      :address,
      :port,
      :path,
      :username,
      :options,
      :leftOut,
      :notTaken,
    ) = await shelf.typed(
      text,
    );
    // Typed over meanwhile, or the form is gone.
    if (_over || model.read('address') != text) return;
    void put(String field, Object? value) =>
        value == null ? model.remove(field) : model.setValue(field, value);
    if (scheme != null) {
      // Settings of another protocol mean nothing to this one.
      if (scheme != model.read('scheme')) model.remove('options');
      model.setValue('scheme', scheme);
    }
    put('address', address);
    // A whole address says it all: without a port it is the protocol's own.
    if (whole || port != null) put('port', port);
    if (whole || path != null) put('path', path);
    if (username != null) put('username', username);
    for (final MapEntry(:key, :value) in (options ?? const {}).entries) {
      model.setValue('options.$key', value);
    }
    final left = leftOut ?? const [];
    final said = [
      if (left.isNotEmpty)
        'Left out, since a password is kept in a vault when it is typed to sign in: ${left.join(', ')}',
      if (notTaken case final lost? when lost.isNotEmpty)
        'Not taken over: ${lost.join('; ')}',
    ];
    _said = said.isEmpty ? null : said.join('\n');
  }

  bool opens(Object? scheme) => _forms.settings.containsKey(scheme);
  Iterable<String> get schemes => _forms.settings.keys;
  Iterable<String> get providers => _forms.seekers?.keys ?? const [];

  static const _inheritable = {
    'address',
    'port',
    'path',
    'username',
    'via',
    'driver',
  };

  /// Works out what is inherited where the record says nothing itself.
  void _read() {
    final bare = filled.changed({
      for (final field in _inheritable)
        if (_fields.contains(field)) field: null,
      'secrets': _secretsWith(null),
    });
    final asked = ++_asked;
    switch (bare) {
      case Connection():
        unawaited(_resolve(bare, asked));
      case Folder() || Host():
        inherited = _above(bare);
      case Profile() || Source():
        inherited = const {};
    }
  }

  Future<void> _resolve(Connection bare, int asked) async {
    final Resolved resolved;
    try {
      resolved = await shelf.resolve(bare);
    } on GuatiaoException {
      return;
    }
    if (_over || asked != _asked) return;
    inherited = _from(resolved);
    notifyListeners();
  }

  Map<String, ({String text, String from})> _from(Resolved resolved) {
    final Resolved(:address, :port, :path, :username, :via, :driver) = resolved;
    ({String text, String from}) by(Object value, String kind, String id) => (
      text: '$value',
      from: 'the $kind ${shelf[id]?.name ?? ''}'.trimRight(),
    );
    return {
      if (address != null)
        'address': by(address.value, address.by.kind.wire, address.by.id),
      if (port != null) 'port': by(port.value, port.by.kind.wire, port.by.id),
      if (path != null) 'path': by(path.value, path.by.kind.wire, path.by.id),
      if (username != null)
        'username': by(username.value, username.by.kind.wire, username.by.id),
      if (via != null)
        'via': by(_nameOf(via.value), via.by.kind.wire, via.by.id),
      if (driver != null)
        'driver': by(driver.value, driver.by.kind.wire, driver.by.id),
      if (resolved.secrets['password'] case final kept?)
        'password': by('', kept.by.kind.wire, kept.by.id),
    };
  }

  Map<String, ({String text, String from})> _above(Record bare) => {
    // The nearest comes last, and is the one that counts.
    for (final each in shelf.above(bare))
      for (final field in const ['username', 'via', 'driver'])
        if (each.toDart()[field] case final String value)
          field: (
            text: field == 'via' ? _nameOf(value) : value,
            from: 'the ${each.kind} ${each.name}',
          ),
    for (final each in shelf.above(bare))
      if (secretsOf(each).containsKey('password'))
        'password': (text: '', from: 'the ${each.kind} ${each.name}'),
  };

  /// The name of the relay [id]; empty for none.
  String _nameOf(String id) =>
      id.isEmpty ? id : shelf[id]?.name ?? 'one that is not kept any more';
}

/// Explains each field, and says under an empty one what is used in its place.
class _Words extends FormWords {
  const _Words(this.draft);

  final RecordDraft draft;

  @override
  FieldText? textOf(String path, String fieldPath, FieldSchema field) {
    final from = draft.inherited[path];
    if (from != null && !draft.model.holds(path)) {
      final text = from.text.isEmpty ? 'none' : from.text;
      return FieldText(help: 'Left empty: $text, from ${from.from}');
    }
    return switch (path) {
      'name' => const FieldText(help: ''),
      'parent' => const FieldText(help: '', unset: 'At the top'),
      'tags' => const FieldText(
        help: 'Words to find it by, which profiles can ask for',
      ),
      'scheme' => const FieldText(help: 'Such as `ssh`, `vnc` or `bohio`'),
      'address' when draft.record is Connection => FieldText(
        help: draft.said ?? 'A name, an IP address or a whole address like `ssh://root@host:22`',
      ),
      'address' => const FieldText(help: 'A name or an IP address'),
      'port' => const FieldText(help: "Left empty: the protocol's own"),
      'path' => const FieldText(help: 'What follows the address, if anything'),
      'username' => const FieldText(help: ''),
      'via' => const FieldText(
        help: 'A Bohío node or an ssh machine among your connections, which leads there',
        unset: 'Nothing: it connects directly',
      ),
      'driver' => const FieldText(
        help: 'What opens it, when several can. Left empty: the usual one',
      ),
      // What its machines usually show is in the setting's own description.
      'options.show' => const FieldText(unset: 'The usual one'),
      'options.carrier' => const FieldText(
        help: '',
        unset: 'A plain connection',
      ),
      'options.node' => const FieldText(
        help: 'Left empty: you are asked whether to trust the machine',
      ),
      'options' when draft.record is Connection || draft.record is Source =>
        const FieldText(help: ''),
      'options' => FieldText(
        help: switch (draft.record) {
          Profile() => 'Settings that all it applies to gets, by their names',
          _ => 'Settings that what is in it inherits, by their names',
        },
      ),
      'provider' => const FieldText(help: 'What does the finding'),
      'priority' => const FieldText(
        help: 'The higher one wins. A connection counts as 256, its source as 192, its host and folders as 128',
      ),
      _ => null,
    };
  }
}

/// The fields of [draft].
class _RecordForm extends StatefulWidget {
  const _RecordForm({
    required this.draft,
    required this.vaults,
    required this.once,
    required this.onKept,
  });

  final RecordDraft draft;

  /// Where its password can be kept; null where the form says nothing of one.
  final Vaults? vaults;
  final bool once;
  final ValueChanged<Record> onKept;

  @override
  State<_RecordForm> createState() => _RecordFormState();
}

class _RecordFormState extends State<_RecordForm> {
  /// Why the address that was typed does not read, said once the person is done with it.
  String? _unread;

  RecordDraft get _draft => widget.draft;

  @override
  void initState() {
    super.initState();
    // A new record begins with its name, which is the first box.
    if (_draft.isNew) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) FocusScope.of(context).nextFocus();
      });
    }
  }

  /// Takes a whole address apart. Answers why one does not read.
  Future<String?> _takeApart() async {
    try {
      await _draft.takeApart();
      return null;
    } on GuatiaoException catch (refusal) {
      return refusal.message;
    }
  }

  Future<void> _leftAddress() async {
    final unread = await _takeApart();
    if (mounted && unread != _unread) setState(() => _unread = unread);
  }

  Future<Map<String, String>?> _keep(FormModel _) async {
    final unread = await _takeApart();
    if (!mounted) return null;
    if (unread != null) {
      setState(() => _unread = null);
      return {'address': unread};
    }
    final filled = _draft.filled;
    if (!widget.once && !await tryIt(context, () => _draft.keep(filled))) {
      return null;
    }
    widget.onKept(filled);
    return const {};
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_draft, _draft.model]),
    builder: (context, _) {
      final model = _draft.model;
      final scheme = model.read('scheme');
      return CaneyForm(
        model: model,
        saveLabel: widget.once ? 'Open' : 'Keep',
        onSave: _keep,
        ownChanged: () => _draft.passwordChanged,
        // One that is not given is inherited, or the protocol's own.
        unsetChoice: true,
        problems: {'address': ?_unread},
        notes: {
          if (_draft.record is Connection &&
              scheme is String &&
              scheme.isNotEmpty &&
              !_draft.opens(scheme))
            'scheme':
                'This version of Bohío does not open $scheme. The '
                'connection is kept all the same.',
        },
        choicesFor: _choicesFor,
        unavailable: {
          for (final field in const ['username', 'via'])
            if (model.read(field) == '') field: 'None, whatever is inherited',
        },
        fieldBuilder: _field,
      );
    },
  );

  FieldChoices? _choicesFor(FormFieldSlot slot) {
    final shelf = _draft.shelf;
    if (slot.path == 'via') {
      final relays = relaysFor(shelf, _draft.record);
      return FieldChoices(
        [for (final relay in relays) relay.id],
        labels: {for (final relay in relays) relay.id: shelf.pathOf(relay)},
      );
    }
    switch (slot.format) {
      case 'bohio-app-parent':
        final places = placesFor(shelf, _draft.record);
        return FieldChoices(
          [for (final place in places) place.id],
          labels: {for (final place in places) place.id: shelf.pathOf(place)},
        );
      case 'bohio-app-scheme':
        return FieldChoices(
          {
            ..._draft.schemes,
            for (final each in shelf.all)
              if (each is Connection) each.scheme,
          }.toList(),
          open: true,
        );
      case 'bohio-app-provider':
        return FieldChoices(_draft.providers.toList(), open: true);
      default:
        return null;
    }
  }

  /// A field that inherits has a way to say that there is none: an empty box takes what is inherited.
  Widget? _field(BuildContext context, FormFieldSlot slot, Widget standard) {
    if (slot.path == 'address') {
      // Once the person is done with it: a half typed one is no address yet.
      return Focus(
        canRequestFocus: false,
        skipTraversal: true,
        onFocusChange: (has) {
          if (!has && mounted) unawaited(_leftAddress());
        },
        child: standard,
      );
    }
    if (slot.path == 'username') {
      return _signIn(_orNone(context, slot, standard));
    }
    return slot.path == 'via' ? _orNone(context, slot, standard) : standard;
  }

  Widget _signIn(Widget userName) {
    final vaults = widget.vaults;
    if (vaults == null) return userName;
    final now = _draft.filled.toDart();
    final name = now['name'] as String? ?? '';
    final address = (now['address'] ?? _draft.inherited['address']?.text);
    final account = _draft.inherited['username'];
    return SignInRow(
      key: const ValueKey('sign-in-row'),
      vaults: vaults,
      reference: _draft.password,
      account: now['username'] as String?,
      userName: userName,
      onPassword: _draft.usePassword,
      onInherit: _draft.inheritLogin,
      usual: usualPlace(_draft.shelf.choices),
      name: name.isNotEmpty ? name : '${address ?? 'New ${now['kind']}'}',
      near: address as String?,
      inheritedAccount: account?.text,
      accountFrom: account?.from,
      passwordFrom: _draft.inherited['password']?.from,
      replaceable: _draft.passwordIsItsOwn,
    );
  }

  Widget _orNone(BuildContext context, FormFieldSlot slot, Widget standard) {
    final none = slot.model.read(slot.path) == '';
    final from = _draft.inherited[slot.path];
    if (!none && (from == null || from.text.isEmpty)) return standard;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        standard,
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: TextButton(
            key: ValueKey('none-${slot.path}'),
            onPressed: () => none
                ? slot.model.remove(slot.path)
                : slot.model.setValue(slot.path, ''),
            child: Text(
              none
                  ? 'Use what is inherited'
                  : slot.path == 'via'
                  ? 'Connect directly instead'
                  : 'Use none instead',
              style: Theme.of(context).textTheme.labelMedium,
            ),
          ),
        ),
      ],
    );
  }
}
