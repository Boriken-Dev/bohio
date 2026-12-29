// Writes lib/src/core/*.g.dart from the documents the core describes itself with (crates/bohio-app/describes).
// `dart run tool/generate.dart`, from the app's folder; with --check it writes nothing and fails when one is stale.
import 'dart:io';

const _from = '../crates/bohio-app/describes';
const _to = 'lib/src/core';

Future<void> main(List<String> arguments) async {
  final check = [if (arguments.contains('--check')) '--check'];
  final runs = [
    ['$_from/bohio_app.kinds.json', '-o', '$_to/kinds.g.dart'],
    for (final (name, type) in [
      ('settings', 'Settings'),
      ('open', 'Open'),
      ('news', 'News'),
      ('contents', 'Contents'),
      ('resolved', 'Resolved'),
      ('typed', 'Typed'),
      ('forms', 'Forms'),
      ('protocols', 'Protocols'),
      ('history', 'History'),
      ('imported', 'Imported'),
      ('found', 'Found'),
      ('choices', 'Choices'),
      ('node_options', 'NodeOptions'),
      ('reply', 'Reply'),
      ('trusted', 'TrustedMachines'),
      ('shared', 'Shared'),
      ('serving', 'Serving'),
      ('served', 'Served'),
      ('vault_providers', 'VaultProviders'),
      ('vault_list', 'VaultList'),
      ('vault_row', 'VaultRow'),
      ('vault_form', 'VaultForm'),
      ('vault_saving', 'VaultSaving'),
      ('vault_unlocking', 'VaultUnlocking'),
      ('vault_acting', 'VaultActing'),
      ('vault_answer', 'VaultAnswer'),
    ])
      [
        'types',
        '$_from/$name.schema.json',
        '-o',
        '$_to/$name.g.dart',
        '--name',
        type,
      ],
  ];
  for (final run in runs) {
    final done = await Process.run(Platform.resolvedExecutable, [
      'run',
      'guatiao:kind',
      ...run,
      ...check,
    ]);
    stdout.write(done.stdout);
    stderr.write(done.stderr);
    if (done.exitCode != 0) exit(done.exitCode);
  }
}
