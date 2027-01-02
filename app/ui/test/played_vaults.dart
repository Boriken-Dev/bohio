import 'dart:async';

import 'package:bohio_app/src/core/core.dart';

const held = '\u{1}held\u{1}';

/// The settings of a provider that keeps a file, with one secret among them.
const fileSettings = <String, Object?>{
  'type': 'object',
  'properties': {
    'path': {'type': 'string', 'title': 'File', 'format': 'new-file-path'},
    'create': {'type': 'boolean', 'title': 'Offer to make the file'},
    'key': {'type': 'string', 'title': 'Key', 'x-sensitive': true},
  },
  'required': ['path'],
};

const _passwordForm = <String, Object?>{
  'type': 'object',
  'properties': {
    'password': {'type': 'string', 'title': 'Password', 'x-sensitive': true},
  },
  'required': ['password'],
};

/// A vault as the test plays it.
class Played {
  Played({
    this.provider = 'file',
    this.state = VaultState.locked,
    this.why,
    this.takesSecret = true,
    this.canLock = true,
    this.locksIn,
    this.actions = const [],
    this.fixed,
    Map<String, Object?>? settings,
    this.unlockWith,
    this.places,
  }) : settings = settings ?? {'path': '/vault'};

  String provider;
  VaultState state;
  String? why;
  bool takesSecret, canLock;
  int? locksIn;
  List<VaultAction> actions;
  String? fixed, unlockWith;
  List<String>? places;
  Map<String, Object?> settings;
}

/// A vault whose store is not made yet.
Played notMade() => Played(
  takesSecret: false,
  why: 'the file is not made yet',
  actions: const [
    VaultAction(name: 'set_up', title: 'Make the file', form: _passwordForm),
  ],
);

/// Vaults the test plays: they keep what they were asked, and answer as the test set them.
class PlayedVaults implements Vaults {
  final table = <String, Played>{};
  final asked = <String>[];
  final saved = <VaultSaving>[];
  var revision = 1;
  var toml = true;

  /// Whether the keys of the system can be used.
  var system = false;

  /// Why nothing can be listed.
  String? failure;

  /// Why the next save is refused.
  String? refusal;

  /// Whether the file changed behind the page's back: the next change is refused as busy.
  var changed = false;

  /// A vault that answers once this is done.
  final slow = <String, Completer<void>>{};

  /// What an unlock asks for after the password, once.
  Map<String, Object?>? second;

  String get password => 'open sesame';

  String get _now => 'r$revision';

  VaultRow row(String name) {
    final vault = table[name]!;
    return VaultRow(
      name: name,
      provider: vault.provider,
      providerName: vault.provider == 'file' ? 'File' : 'Keys of the system',
      state: vault.state,
      why: vault.why,
      takesSecret: vault.takesSecret,
      canLock: vault.canLock,
      canWrite: true,
      places: vault.places,
      locksIn: vault.locksIn,
      actions: vault.actions,
      fixed: vault.fixed,
    );
  }

  @override
  Future<VaultProviders> providers() async => VaultProviders(
    providers: [
      const VaultProvider(
        id: 'file',
        name: 'File',
        available: true,
        settings: fileSettings,
      ),
      VaultProvider(
        id: 'system',
        name: 'Keys of the system',
        available: system,
        why: system ? null : 'no key store runs here',
      ),
    ],
  );

  @override
  Future<VaultList> outline() async {
    if (failure case final words?) throw VaultRefusal(words);
    asked.add('list');
    return VaultList(
      file: '/home/ana/bohio-app.cfg',
      revision: _now,
      toml: toml,
      vaults: [
        for (final name in table.keys)
          VaultRow.fromDart({
            ...row(name).toDart(),
            'state': table[name]!.state == VaultState.broken
                ? 'broken'
                : 'unknown',
          }),
      ],
    );
  }

  @override
  Future<VaultRow> vault(String name) async {
    asked.add('ask $name');
    await slow[name]?.future;
    return row(name);
  }

  /// What [logins] finds, by the vault it is in.
  final holds = <String, List<VaultLogin>>{};

  /// What the vaults it leads to did not say, by the vault.
  final shut = <String, List<VaultShut>>{};

  @override
  Future<VaultLogins> logins(String name) async {
    asked.add('logins $name');
    return VaultLogins(logins: holds[name] ?? const [], shut: shut[name]);
  }

  @override
  Future<String> keep(String name, VaultKeeping keeping) async {
    if (table[name.split('/').first]!.state != VaultState.unlocked) {
      throw const VaultRefusal('it is locked');
    }
    if (name.contains('/')) asked.add('in $name');
    asked.add('keep ${keeping.title} ${keeping.account} ${keeping.secret}');
    return keeping.replaces ?? 'secret:$name/${++revision}#password';
  }

  @override
  Future<VaultForm> settings(String name) async {
    final vault = table[name]!;
    return VaultForm(
      name: name,
      provider: vault.provider,
      settings: vault.settings,
      placeholder: held,
      unlockWith: vault.unlockWith,
      revision: _now,
      toml: toml,
      fixed: vault.fixed,
    );
  }

  void _guard(String at) {
    if (changed) {
      changed = false;
      revision++;
    }
    if (at != _now) {
      throw const VaultRefusal('the file changed', changed: true);
    }
  }

  @override
  Future<void> save(VaultSaving saving) async {
    saved.add(saving);
    _guard(saving.revision);
    if (refusal case final words?) throw VaultRefusal(words);
    final before = saving.was == null ? null : table.remove(saving.was);
    final given = {...?(saving.settings as Map<String, Object?>?)};
    // What was left as the placeholder stays as it was.
    for (final key in [...given.keys]) {
      if (given[key] == held) given[key] = before?.settings[key];
    }
    final vault = before ?? notMade();
    table[saving.name] = vault
      ..provider = saving.provider
      ..settings = given
      ..unlockWith = saving.unlockWith;
    revision++;
  }

  @override
  Future<void> remove(
    String name, {
    required String revision,
    bool writeWhole = false,
  }) async {
    _guard(revision);
    asked.add('remove $name${writeWhole ? ', written whole' : ''}');
    table.remove(name);
    this.revision++;
  }

  VaultAnswer _answer(
    String name,
    VaultOutcome outcome, {
    String? why,
    Object? form,
  }) => VaultAnswer(outcome: outcome, why: why, form: form, vault: row(name));

  @override
  Future<VaultAnswer> unlock(String name, VaultUnlocking unlocking) async {
    asked.add('unlock $name ${unlocking.toDart()}');
    await slow[name]?.future;
    if (unlocking.input == null) {
      if (unlocking.secret != password) {
        return _answer(
          name,
          VaultOutcome.refused,
          why: 'the password does not open the file',
        );
      }
      if (second case final form?) {
        return _answer(
          name,
          VaultOutcome.needsInput,
          why: 'a code was sent to you',
          form: form,
        );
      }
    }
    table[name]!.state = VaultState.unlocked;
    return _answer(name, VaultOutcome.done);
  }

  @override
  Future<VaultAnswer> act(String name, VaultActing acting) async {
    asked.add('act $name ${acting.action} ${acting.input ?? ''}'.trim());
    final vault = table[name]!;
    vault
      ..state = VaultState.unlocked
      ..why = null
      ..takesSecret = true
      ..actions = const [];
    return _answer(name, VaultOutcome.done);
  }

  @override
  Future<VaultRow> lock(String name) async {
    asked.add('lock $name');
    table[name]!.state = VaultState.locked;
    return row(name);
  }
}
