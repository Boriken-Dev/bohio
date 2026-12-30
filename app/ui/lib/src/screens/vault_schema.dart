import 'package:guatiao_flutter/guatiao_flutter.dart';

/// The key of the vault's table that names where its password is kept. No setting of a provider can have it.
const unlockSetting = 'unlock_with';

/// The form of a vault: the [settings] its provider describes and [unlockSetting]. An optional secret is folded away
/// as what a provider marks as advanced is.
Map<String, Object?> formOfVault(Object? settings) {
  final schema = settings is Map
      ? settings.cast<String, Object?>()
      : const <String, Object?>{};
  final required = schema['required'] is List
      ? schema['required']! as List<Object?>
      : const <Object?>[];
  Object? folded(Object? name, Object? property) =>
      property is Map &&
          (property['x-sensitive'] == true || property['writeOnly'] == true) &&
          !required.contains(name)
      ? {...property.cast<String, Object?>(), 'x-advanced': true}
      : property;
  return {
    ...schema,
    'type': 'object',
    'properties': {
      if (schema['properties'] case final Map<Object?, Object?> properties)
        for (final MapEntry(:key, :value) in properties.entries)
          '$key': folded(key, value),
      unlockSetting: const {
        'type': 'string',
        'title': 'Password kept in another vault',
        'description': 'This vault is then opened with it.',
        'x-advanced': true,
      },
    },
  };
}

/// What a new vault starts with: one that offers to make its store does, where it is not there. [files] are
/// the paths its [storesOf] start with.
Map<String, Object?> offeredToNew(
  Object? settings, {
  Map<String, String> files = const {},
}) => {
  if (settings case {'properties': {'create': {'type': 'boolean'}}})
    'create': true,
  ...files,
};

/// The settings without which there is no vault and that name a file it makes: what it is kept in.
List<String> storesOf(Object? settings) => [
  if (settings case {
    'properties': final Map<Object?, Object?> properties,
    'required': final List<Object?> required,
  })
    for (final MapEntry(:key, :value) in properties.entries)
      if (required.contains(key))
        if (value case {'format': 'new-file-path'}) '$key',
];

/// The form's words, where the app has its own.
class VaultWords extends FormWords {
  const VaultWords();

  @override
  String get moreSettings => 'More';
}
