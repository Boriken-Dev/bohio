import 'src/launch_native.dart'
    if (dart.library.js_interop) 'src/launch_web.dart';

export 'src/bohio_ui.dart';

Future<void> main(List<String> arguments) => launch(arguments);
