import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import 'look.dart';

/// The app's look and words around what one of its windows shows.
class AppFrame extends StatelessWidget {
  const AppFrame({
    super.key,
    required this.appearance,
    this.television = false,
    this.above,
    required this.home,
  });

  final Appearance appearance;

  /// Seen from across a room and steered with a remote.
  final bool television;
  final Widget home;

  /// What stands over the pages, whichever is shown.
  final Widget? above;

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
      builder: (context, child) {
        final pages = above == null
            ? child
            : Column(
                children: [
                  above!,
                  Expanded(child: child!),
                ],
              );
        return television
            ? ShellReachScope(
                reach: const ShellReach.television(),
                child: look.builder(context, pages),
              )
            : look.builder(context, pages);
      },
      home: home,
    ),
  );
}
