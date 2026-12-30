import 'package:caney/shell.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/shelf.dart';
import '../core/core.dart';
import 'record_actions.dart';
import 'words.dart';

/// Lets a person fill in [record], a kept one or a new one, and keeps it. Completes with what was kept, or null.
///
/// With [once] it is a connection to open and not to keep, and nothing is kept.
Future<Record?> fillIn(
  BuildContext context,
  Shelf shelf,
  Record record, {
  bool once = false,
}) async {
  final Forms forms;
  try {
    forms = shelf.forms();
  } on GuatiaoException catch (refusal) {
    ShellNotices.maybeOf(context)
        ?.show(refusal.message, kind: NoticeKind.error);
    return null;
  }
  final draft = RecordDraft(shelf, forms, record);
  return showShellDialog<Record>(
    context,
    maxWidth: 640,
    // What was typed is not lost to a press beside the dialog.
    dismissible: (_) {
      if (!draft.touched) return true;
      confirmRemoval(
        context,
        title: once ? 'Leave without opening it?' : 'Leave without keeping it?',
        body: 'What you changed is lost.',
        action: 'Leave',
        keep: 'Stay',
      ).then((sure) {
        if (sure && context.mounted) {
          Navigator.of(context, rootNavigator: true).pop();
        }
      });
      return false;
    },
    builder: (_) => _RecordForm(draft: draft, once: once),
  );
}

/// A record while it is filled in.
class RecordDraft {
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
    _before = '${model.value()}';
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
  late final String _before;

  /// What each field gets when it is left empty, and from whom.
  Map<String, ({String text, String from})> inherited = const {};

  bool get isNew => _revision == null;
  bool get touched => '${model.value()}' != _before;

  /// The record as it stands. What the form does not draw stays as it was.
  Record get filled {
    final value = model.value();
    return record.changed({for (final field in _fields) field: value[field]});
  }

  void keep(Record filled) => shelf.save(filled, over: _revision);

  void dispose() => model
    ..removeListener(_read)
    ..dispose();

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
  void takeApart() {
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
    ) = shelf.typed(
      text,
    );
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
    _said = left.isEmpty
        ? null
        : 'Left out, since a password is kept in a vault when it is typed to sign in: ${left.join(', ')}';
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
    });
    inherited = switch (bare) {
      Connection() => _resolved(bare),
      Folder() || Host() => _above(bare),
      Profile() || Source() => const {},
    };
  }

  Map<String, ({String text, String from})> _resolved(Connection bare) {
    final Resolved resolved;
    try {
      resolved = shelf.resolve(bare);
    } on GuatiaoException {
      return inherited;
    }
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
      if (via != null) 'via': by(via.value, via.by.kind.wire, via.by.id),
      if (driver != null)
        'driver': by(driver.value, driver.by.kind.wire, driver.by.id),
    };
  }

  Map<String, ({String text, String from})> _above(Record bare) => {
    // The nearest comes last, and is the one that counts.
    for (final each in shelf.above(bare))
      for (final field in const ['username', 'via', 'driver'])
        if (each.toDart()[field] case final String value)
          field: (text: value, from: 'the ${each.kind} ${each.name}'),
  };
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
      'via' => const FieldText(help: 'The relay to go through, if any'),
      'driver' => const FieldText(
        help: 'What opens it, when several can. Left empty: the usual one',
      ),
      'options.show' => const FieldText(help: '', unset: 'A terminal'),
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

/// The dialog of [draft], which ends with it.
class _RecordForm extends StatefulWidget {
  const _RecordForm({required this.draft, required this.once});

  final RecordDraft draft;
  final bool once;

  @override
  State<_RecordForm> createState() => _RecordFormState();
}

class _RecordFormState extends State<_RecordForm> {
  var _problems = const <String, String>{};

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

  @override
  void dispose() {
    // Here and not when the answer is there: the dialog is still drawn then.
    _draft.dispose();
    super.dispose();
  }

  /// Takes a whole address apart, and says at its box why one does not read.
  bool _takeApart() {
    try {
      _draft.takeApart();
      if (_problems.containsKey('address')) {
        setState(() => _problems = const {});
      }
      return true;
    } on GuatiaoException catch (refusal) {
      setState(() => _problems = {'address': refusal.message});
      return false;
    }
  }

  void _keep() {
    if (!_takeApart()) return;
    final problems = _draft.model.check();
    setState(() => _problems = problems);
    if (problems.isNotEmpty) return;
    final filled = _draft.filled;
    if (widget.once) return Navigator.of(context).pop(filled);
    if (tryIt(context, () => _draft.keep(filled))) {
      Navigator.of(context).pop(filled);
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _draft.model,
    builder: (context, _) {
      final model = _draft.model;
      final scheme = model.read('scheme');
      final kind = _draft.record.kind;
      return ShellDialog(
        title: widget.once
            ? 'Open once'
            : _draft.isNew
            ? 'New $kind'
            : _draft.record.name,
        leading: Icon(iconOf(_draft.record)),
        body: IntakeFormView(
          model: model,
          problems: _problems,
          // One that is not given is inherited, or the protocol's own.
          unsetChoice: true,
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
          onSubmitted: (_) => _keep(),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: _draft.touched || _draft.isNew ? _keep : null,
            child: Text(widget.once ? 'Open' : 'Keep'),
          ),
        ],
      );
    },
  );

  FieldChoices? _choicesFor(FormFieldSlot slot) {
    final shelf = _draft.shelf;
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
  Widget _field(BuildContext context, FormFieldSlot slot, Widget standard) {
    if (slot.path == 'address') {
      // Once the person is done with it: a half typed one is no address yet.
      return Focus(
        canRequestFocus: false,
        skipTraversal: true,
        onFocusChange: (has) {
          if (!has && mounted) _takeApart();
        },
        child: standard,
      );
    }
    if (slot.path != 'username' && slot.path != 'via') return standard;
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
