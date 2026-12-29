import 'dart:async';
import 'dart:convert';
import 'dart:ffi' show Abi;
import 'dart:io' show Platform;

import 'package:caney/caney.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../look.dart';

/// Which version of the app this is and what it runs on, for a report of a fault: nothing of it names the machine or the person.
String aboutText() {
  // The Flutter tool gives them, from the pubspec.
  const name = String.fromEnvironment('FLUTTER_BUILD_NAME');
  const number = String.fromEnvironment('FLUTTER_BUILD_NUMBER');
  const mode = kReleaseMode
      ? 'release'
      : kProfileMode
      ? 'profile'
      : 'debug';
  return [
    [brand.name, if (name != '') name, if (number != '') '($number)'].join(' '),
    '${Platform.operatingSystem}: ${Platform.operatingSystemVersion}',
    '${Abi.current()}, $mode build',
  ].join('\n');
}

/// The licences of what the native file holds; those of the Dart packages Flutter has.
Stream<LicenseEntry> nativeLicences(AssetBundle bundle) async* {
  final said = await bundle.loadString('assets/notices.json', cache: false);
  for (final entry in jsonDecode(said) as List<Object?>) {
    final {'packages': List<Object?> packages, 'text': String text} =
        entry! as Map;
    yield LicenseEntryWithLineBreaks(packages.cast(), text);
  }
}

bool _added = false;

/// What the app is, and the licences of all it is made of.
class AboutSettings extends StatelessWidget {
  const AboutSettings({super.key});

  void _showLicences(BuildContext context) {
    if (!_added) {
      _added = true;
      LicenseRegistry.addLicense(() => nativeLicences(rootBundle));
    }
    showLicensePage(context: context, applicationName: brand.name);
  }

  @override
  Widget build(BuildContext context) {
    final about = aboutText();
    final [name, ...rest] = about.split('\n');
    return SettingsGroup(
      title: 'About',
      children: [
        SettingsRow(
          title: name,
          description: rest.join('\n'),
          control: ToolButton(
            icon: Icons.copy,
            tooltip: 'Copy this for a report',
            onPressed: () => unawaited(copyText(context, about)),
          ),
        ),
        SettingsRow(
          title: 'Licences',
          description: 'Of what others wrote that the app is made of.',
          control: OutlinedButton(
            onPressed: () => _showLicences(context),
            child: const Text('Show'),
          ),
        ),
      ],
    );
  }
}
