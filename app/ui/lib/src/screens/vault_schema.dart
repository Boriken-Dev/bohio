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

/// What a new vault starts with: one that offers to make its store does, where it is not there.
Map<String, Object?> offeredToNew(Object? settings) => {
  if (settings case {'properties': {'create': {'type': 'boolean'}}})
    'create': true,
};

/// Whether the setting [key] names a file that the vault makes, and whether that is the store it cannot be without.
({bool made, bool store}) fileOf(Object? settings, String key) {
  if (settings case {'properties': final Map<Object?, Object?> properties}) {
    if (properties[key] case {'format': 'new-file-path'}) {
      final required = settings['required'];
      return (made: true, store: required is List && required.contains(key));
    }
  }
  return (made: false, store: false);
}
