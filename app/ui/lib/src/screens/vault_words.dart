import '../collection/shelf.dart';
import '../collection/vault_uses.dart';
import '../core/core.dart';

/// How [row] stands, in a few plain words.
String standsIn(VaultRow row) => switch (row.state) {
  VaultState.unlocked => switch (row.locksIn) {
    null => 'Open',
    final seconds => 'Open. It locks itself in ${_span(seconds)}',
  },
  VaultState.locked when row.takesSecret => 'Locked. A password opens it',
  // No password opens it, but something can be done: its store is still to be made, for one. Why is said below.
  VaultState.locked when row.actions.isNotEmpty => 'Not ready yet',
  VaultState.locked => 'Locked',
  VaultState.unavailable => 'Not available',
  VaultState.unknown => 'How it stands is not known',
  VaultState.broken => 'Cannot be used',
};

/// The vault a new password goes in when the person chose none.
const localVault = 'local';

/// The place of [choices] that a new password is kept in.
String usualPlace(Choices choices) => choices.keepIn ?? localVault;

String _span(int seconds) => switch (seconds) {
  1 => '1 second',
  < 120 => '$seconds seconds',
  < 7200 => '${seconds ~/ 60} minutes',
  _ => '${seconds ~/ 3600} hours',
};

/// The words of a provider as a sentence of the app's: they begin with a small letter.
String sentence(String words) =>
    words.isEmpty ? words : words[0].toUpperCase() + words.substring(1);

/// Why [answer], which is not done, was not.
String whyNot(VaultAnswer answer) => sentence(
  answer.why ??
      switch (answer.outcome) {
        VaultOutcome.refused => 'it was refused',
        VaultOutcome.needsInput => 'it asks for more',
        VaultOutcome.waiting => 'somebody else has to act first',
        VaultOutcome.locked => 'it is still locked',
        VaultOutcome.unavailable => 'that cannot be done here',
        VaultOutcome.unreachable => 'the vault cannot be reached just now',
        VaultOutcome.conflict => 'it is done already, or cannot be done now',
        VaultOutcome.done || VaultOutcome.other => 'it was not done',
      },
);

/// `a`, `a and b`, `a, b and c`.
String listed(List<String> names) => switch (names) {
  [] => '',
  [final only] => only,
  [...final first, final last] => '${first.join(', ')} and $last',
};

/// What names a vault, a line for the records and one for the other vaults.
List<String> usedBy(VaultUses uses, Shelf shelf) => [
  if (uses.records case final records when records.isNotEmpty)
    'A password is kept in it for ${listed([for (final record in records) shelf.pathOf(record)])}.',
  if (uses.vaults case final vaults when vaults.isNotEmpty)
    '${vaults.length == 1 ? 'The vault' : 'The vaults'} ${listed([for (final row in vaults) row.name])} ${vaults.length == 1 ? 'is' : 'are'} opened with what it keeps.',
];
