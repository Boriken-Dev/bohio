import 'package:bohio_app/src/screens/pick_path.dart';
import 'package:caney/caney.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

class _Played extends PathChoosers {
  const _Played();

  @override
  Future<String?> file(BuildContext context) async => 'a file';
  @override
  Future<String?> folder(BuildContext context) async => 'a folder';
  @override
  Future<String?> newFile(BuildContext context, String name) async =>
      'new $name';
}

void main() {
  testWidgets('a file that may be there is asked for by whether it is', (
    tester,
  ) async {
    late BuildContext at;
    await tester.pumpWidget(
      WindowsHost.wrap(
        MaterialApp(
          home: Builder(
            builder: (context) {
              at = context;
              return const SizedBox();
            },
          ),
        ),
        windows: InlineWindows(),
      ),
    );
    Future<String?> pick(PathKind kind) =>
        pickPath(at, kind, name: 'n.vault', choosers: const _Played());

    expect(await pick(PathKind.file), 'a file');
    expect(await pick(PathKind.folder), 'a folder');
    for (final (press, answer) in [
      ('It is there', 'a file'),
      ('A new file', 'new n.vault'),
      ('Cancel', null),
    ]) {
      final picked = pick(PathKind.newFile);
      await tester.pumpAndSettle();
      await tester.tap(find.text(press));
      await tester.pumpAndSettle();
      expect(await picked, answer);
    }
  });
}
