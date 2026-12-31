import 'dart:io';

import 'package:bohio_app/src/screens/about.dart';
import 'package:caney/caney.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  test('what is said of the app names no machine and nobody', () {
    TestWidgetsFlutterBinding.ensureInitialized();
    final about = aboutText();
    expect(about, startsWith('Bohío'));
    expect(about, contains('debug build'));
    expect(about, isNot(contains(Platform.localHostname)));
  });

  test('what the native file holds has its licences', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    addLicenses('assets/native_notices.txt', bundle: rootBundle);
    addTearDown(LicenseRegistry.reset);
    final all = await LicenseRegistry.licenses.toList();
    final names = {for (final each in all) ...each.packages};
    expect(names, containsAll(['russh', 'rustls', 'coqui-vnc', 'guatiao']));
    for (final each in all) {
      expect(
        each.paragraphs.map((said) => said.text).join().trim(),
        isNotEmpty,
        reason: each.packages.join(', '),
      );
    }
  });

  testWidgets('the licences are a page of their own', (tester) async {
    await tester.pumpWidget(
      WindowsHost.wrap(
        const MaterialApp(home: Material(child: AboutSettings())),
        windows: InlineWindows(),
      ),
    );
    await tester.tap(find.text('Show'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    expect(find.byType(LicensePage), findsOne);
  });
}
