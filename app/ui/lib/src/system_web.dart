import 'package:flutter/foundation.dart';

/// The system the app runs on, as far as a browser says it.
String systemName() => 'a browser on ${defaultTargetPlatform.name}';

/// What the app was built for.
String builtFor() => kIsWasm ? 'WebAssembly' : 'JavaScript';
