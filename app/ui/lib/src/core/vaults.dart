import 'vaults.g.dart';

export 'vaults.g.dart';

/// The vaults of `bohio-app.cfg`. A vault may be far away, so each call answers later and none holds up another. No
/// answer holds a secret, and every call may be refused with a [VaultRefusal].
abstract interface class Vaults {
  /// The providers there are, each with the schema of its settings.
  Future<VaultProviders> providers();

  /// The vaults as the files name them, with no vault asked how it stands.
  Future<VaultList> outline();

  /// How the vault [name] stands now.
  Future<VaultRow> vault(String name);

  /// The settings of the vault [name] for a form, with a placeholder where one may be a secret.
  Future<VaultForm> settings(String name);

  /// Keeps a new vault, or a change to one.
  Future<void> save(VaultSaving saving);

  /// Takes the vault [name] out of the file that was read at [revision]. Its store stays.
  Future<void> remove(
    String name, {
    required String revision,
    bool writeWhole = false,
  });

  Future<VaultAnswer> unlock(String name, VaultUnlocking unlocking);

  /// Does one of the actions a vault's row lists.
  Future<VaultAnswer> act(String name, VaultActing acting);

  /// The logins of the vault [name], which is open.
  Future<VaultLogins> logins(String name);

  /// Keeps a password in [name]: a vault that is open, or one of its [VaultRow.places]. Answers the reference to it.
  Future<String> keep(String name, VaultKeeping keeping);

  Future<VaultRow> lock(String name);
}

/// Why a call to the vaults did not do what it was asked.
class VaultRefusal implements Exception {
  const VaultRefusal(this.words, {this.changed = false});

  final String words;

  /// The file is not the one the call was made from: read it again, and the call can be made once more.
  final bool changed;

  @override
  String toString() => words;
}
