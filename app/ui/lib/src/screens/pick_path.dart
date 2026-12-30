import 'package:caney/window_files.dart';
import 'package:caney/shell.dart';
import 'package:flutter/foundation.dart';
import 'package:guatiao_flutter/guatiao_flutter.dart';
import 'package:material_ui/material_ui.dart';

/// Whether the system has a dialog that answers with the path of a file or a folder. Android's and iOS' give their contents alone.
bool get choosesPaths => switch (defaultTargetPlatform) {
  TargetPlatform.android ||
  TargetPlatform.iOS ||
  TargetPlatform.fuchsia => false,
  _ => true,
};

/// How the person points at a place on this machine; each answers null when they chose none.
class PathChoosers {
  const PathChoosers();

  Future<String?> file(BuildContext context) async =>
      switch (await pickFiles(context, multiple: false)) {
        PickedFiles(:final files) => files.firstOrNull?.path,
        _ => null,
      };

  Future<String?> folder(BuildContext context) async =>
      switch (await pickFolder(context)) {
        PickedFolder(:final path) => path,
        _ => null,
      };

  Future<String?> newFile(BuildContext context, String name) async =>
      switch (await pickNewFile(context, name: name)) {
        PickedNewFile(:final path) => path,
        _ => null,
      };
}

/// Asks for the path a setting of [kind] holds; null when the person chose none. [name] is what a new file is called at first.
///
/// The system's dialog for a new file offers to replace one that is there, which is not what happens to it: so the person says first
/// whether it is there.
Future<String?> pickPath(
  BuildContext context,
  PathKind kind, {
  required String name,
  PathChoosers choosers = const PathChoosers(),
}) async {
  switch (kind) {
    case PathKind.file:
      return choosers.file(context);
    case PathKind.folder:
      return choosers.folder(context);
    case PathKind.newFile:
      final isThere = await showShellDialog<bool>(
        context,
        builder: (context) => ShellDialog(
          title: 'Is the file there already?',
          body: const Text(
            'Choose the file, or the place for a new one. Nothing is written yet.',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('Cancel'),
            ),
            TextButton(
              onPressed: () => Navigator.of(context).pop(false),
              child: const Text('A new file'),
            ),
            FilledButton(
              onPressed: () => Navigator.of(context).pop(true),
              child: const Text('It is there'),
            ),
          ],
        ),
      );
      if (isThere == null || !context.mounted) return null;
      return isThere ? choosers.file(context) : choosers.newFile(context, name);
  }
}
