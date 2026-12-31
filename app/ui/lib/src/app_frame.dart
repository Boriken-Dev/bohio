import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import 'look.dart';

/// The app's look and words around what one of its windows shows.
class AppFrame extends StatelessWidget {
  const AppFrame({
    super.key,
    required this.appearance,
    this.television = false,
    required this.home,
  });

  final Appearance appearance;

  /// Seen from across a room and steered with a remote.
  final bool television;
  final Widget home;

  @override
  Widget build(BuildContext context) => AppearanceBuilder(
    appearance: appearance,
    builder: (context, look) => MaterialApp(
      title: brand.name,
      debugShowCheckedModeBanner: false,
      theme: look.theme,
      darkTheme: look.darkTheme,
      highContrastTheme: look.highContrastTheme,
      highContrastDarkTheme: look.highContrastDarkTheme,
      themeMode: look.themeMode,
      locale: look.locale,
      supportedLocales: look.supportedLocales,
      localizationsDelegates: look.localizationsDelegates,
      builder: (context, child) => television
          ? ShellReachScope(
              reach: const ShellReach.television(),
              child: look.builder(context, child),
            )
          : look.builder(context, child),
      home: home,
    ),
  );
}
