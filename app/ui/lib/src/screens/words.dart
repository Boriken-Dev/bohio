import 'dart:convert';

import 'package:material_ui/material_ui.dart' show IconData, Icons;

import '../core/core.dart';
import '../sessions/reaches.dart';
import '../sessions/session.dart';

/// What a session's end is called.
String headlineOf(SessionEnd end) => switch (end.ending) {
  NewsEventsItemEndedEnding.closed => 'Closed',
  NewsEventsItemEndedEnding.exited => switch (end.code) {
    null => 'It ended',
    0 => 'The program ended',
    final code => 'The program ended with code $code',
  },
  NewsEventsItemEndedEnding.byNode => 'The other machine ended it',
  NewsEventsItemEndedEnding.lost => 'The link was lost',
  NewsEventsItemEndedEnding.unreachable => 'Not reached',
  NewsEventsItemEndedEnding.notTrusted => 'Not trusted',
  NewsEventsItemEndedEnding.refused => 'Not allowed',
  NewsEventsItemEndedEnding.failed => 'It did not work',
};

/// Whether an end is a fault, and no plain end of what was going on.
bool isFault(SessionEnd end) => switch (end.ending) {
  NewsEventsItemEndedEnding.closed => false,
  NewsEventsItemEndedEnding.exited => (end.code ?? 0) != 0,
  _ => true,
};

/// A key's fingerprint as the machine's own tools print it, for a person who compares: OpenSSH has it in base64.
String shownFingerprint(String algorithm, String fingerprint) {
  const start = 'sha256:';
  if (algorithm.startsWith('bohio') || !fingerprint.startsWith(start)) {
    return fingerprint;
  }
  final hex = fingerprint.substring(start.length);
  final bytes = [
    for (var at = 0; at + 1 < hex.length; at += 2)
      int.parse(hex.substring(at, at + 2), radix: 16),
  ];
  return 'SHA256:${base64.encode(bytes).replaceAll('=', '')}';
}

/// The command that lets this app, whose id is [client], do what [surface] needs, for the node's owner to run there.
String approvalFor(String client, OpenSurface surface) {
  final allowed = switch (surface) {
    OpenSurfaceDesktop() => 'gui.view,gui.input,gui.clipboard',
    _ => 'shell',
  };
  return 'bohio peer approve $client --add --allow $allowed';
}

/// What a look at a machine told, in words that promise no more than that.
String wordsOf(Reached reached) => switch (reached.reach) {
  Reach.answers => 'It answers',
  Reach.refused => 'It is there, but nothing listens on the port',
  Reach.silent => 'No answer',
  Reach.notFound => 'There is no machine of that name',
  Reach.unusable => 'There is no way to it from here',
  Reach.unchecked =>
    reached.words.isEmpty ? 'Not checked' : 'Not checked: ${reached.words}',
};

/// The picture of [reach].
IconData iconOfReach(Reach reach) => switch (reach) {
  Reach.answers => Icons.check_circle_outline,
  Reach.unchecked => Icons.help_outline,
  _ => Icons.error_outline,
};

/// The picture of a kept record.
IconData iconOf(Record record, {bool open = false}) => switch (record) {
  Folder() => open ? Icons.folder_open_outlined : Icons.folder_outlined,
  Host() => Icons.dns_outlined,
  // `vnc+idrac` is a VNC screen reached in a way of its own.
  Connection(:final scheme, :final options) => switch (scheme
      .split('+')
      .first) {
    'bohio' => switch (options?['show']) {
      {'surface': 'desktop'} => Icons.desktop_windows_outlined,
      _ => Icons.terminal,
    },
    'nt' => switch (options?['show']) {
      {'surface': 'terminal'} => Icons.terminal,
      _ => Icons.desktop_windows_outlined,
    },
    'vnc' || 'rdp' => Icons.desktop_windows_outlined,
    _ => Icons.terminal,
  },
  Profile() => Icons.rule,
  Source() => Icons.travel_explore,
};

/// The picture of what looks for machines.
IconData iconOfSeeker(String provider) => switch (provider) {
  'bohio' => Icons.device_hub_outlined,
  'mdns' => Icons.lan_outlined,
  'ssh-config' => Icons.terminal,
  'adb-phones' => Icons.phone_android,
  'proxmox' => Icons.hub_outlined,
  'redfish' => Icons.dns_outlined,
  _ => Icons.travel_explore,
};

/// A line about a record that is in no folder.
String? aboutOf(Record record) => switch (record) {
  Profile(:final matches) => matchOf(matches),
  Source(:final provider) => provider,
  _ => null,
};

/// What a profile applies to.
String matchOf(ContentsRecordsItemRecordProfileMatches? matches) {
  final said = [
    if (matches?.kind case final kind?) labelOf(kind.wire).toLowerCase(),
    if (matches?.tags case final tags? when tags.isNotEmpty)
      'tagged ${tags.join(' and ')}',
    if (matches?.folder case final folder?) 'in $folder',
    if (matches?.host case final host?) 'on $host',
    if (matches?.scheme case final scheme?) 'by $scheme',
  ];
  return said.isEmpty ? 'Applies to nothing yet' : 'What is ${said.join(', ')}';
}

/// The references to secrets that [record] itself holds, by what each is for.
Map<String, Object?> secretsOf(Record record) =>
    switch (record.toDart()['secrets']) {
      final Map<Object?, Object?> secrets => {...secrets.cast()},
      _ => {},
    };

/// The words a record is found by, which are its own.
List<String> tagsOf(Record record) => switch (record) {
  Host(:final tags) || Connection(:final tags) => tags ?? const [],
  _ => const [],
};

/// What is searched when something is looked for.
String searchedIn(Record record) => [
  record.name,
  ...switch (record) {
    Host(:final address, :final username) => [?address, ?username],
    Connection(:final scheme, :final address, :final username) => [
      scheme,
      ?address,
      ?username,
    ],
    _ => const <String>[],
  },
  ...tagsOf(record),
].join(' ');

/// What a field of a record is called.
String labelOf(String field) => switch (field) {
  'address' => 'Address',
  'tags' => 'Tags',
  'username' => 'User name',
  'password' => 'Password',
  'via' => 'Goes through',
  'driver' => 'Opened by',
  'node' => 'Id of the node',
  'carrier' => 'Carried by',
  'show' => 'Shows',
  'folder' => 'A folder',
  'host' => 'A host',
  'connection' => 'A connection',
  'profile' => 'A profile',
  'source' => 'A source',
  'scheme' => 'Protocol',
  'port' => 'Port',
  'path' => 'Path',
  'provider' => 'Provider',
  'priority' => 'Priority',
  'matches' => 'Applies to',
  _ => field,
};

/// The value of an option as a person reads it.
String textOf(Object? value) => switch (value) {
  null => 'Not set',
  true => 'Yes',
  false => 'No',
  {'surface': 'terminal'} => 'A terminal',
  {'surface': 'desktop', 'display': final String display} =>
    'The screen $display',
  {'surface': 'desktop'} => 'The screen',
  {'surface': 'attached', 'id': final String id} => 'Its session $id',
  final Map<Object?, Object?> map =>
    map.entries.map((each) => '${each.key}: ${textOf(each.value)}').join(', '),
  final List<Object?> list => list.map(textOf).join(', '),
  _ => '$value',
};

/// How an opening went, by what the core calls it.
String outcomeOf(String? outcome) {
  if (outcome == null) return 'Not known';
  if (outcome == 'opened') return 'Opened';
  for (final ending in NewsEventsItemEndedEnding.values) {
    if (ending.wire == outcome) {
      return headlineOf((ending: ending, code: null, words: ''));
    }
  }
  return outcome;
}

/// Where in its file something was that was not taken over.
String placeOf(FoundLeftoversItem left) => [
  left.section,
  if (left.entry > 0) 'entry ${left.entry}',
  if (left.field.isNotEmpty) left.field,
].join(', ');
