import 'dart:ffi' show Abi;
import 'dart:io' show Platform;

/// The system the app runs on, and its version.
String systemName() =>
    '${Platform.operatingSystem}: ${Platform.operatingSystemVersion}';

/// What the app was built for.
String builtFor() => '${Abi.current()}';
