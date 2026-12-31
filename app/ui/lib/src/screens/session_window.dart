import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import '../app_frame.dart';

/// The bar over a session that has a window or the whole screen to itself.
class SessionBar extends StatelessWidget {
  const SessionBar({super.key, required this.title, required this.tools});

  final String title;
  final List<Widget> tools;

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    return Material(
      color: look.raised,
      child: Padding(
        padding: EdgeInsets.symmetric(horizontal: look.padding, vertical: 4),
        child: Row(
          children: [
            Expanded(child: Text(title, overflow: TextOverflow.ellipsis)),
            ...tools,
          ],
        ),
      ),
    );
  }
}

/// What a window of its own shows of a session: its view, and its bar with it, which hides while the window fills the screen.
class SessionWindow extends StatelessWidget {
  const SessionWindow({
    super.key,
    required this.appearance,
    required this.changes,
    required this.title,
    required this.tools,
    required this.view,
  });

  final Appearance appearance;

  /// Told when any of the rest is another.
  final Listenable changes;
  final String Function() title;
  final List<Widget> Function(WindowFullscreen? full) tools;

  /// Null while the session is shown elsewhere: it is in one place at a time.
  final Widget? Function() view;

  @override
  Widget build(BuildContext context) => AppFrame(
    appearance: appearance,
    home: Builder(
      builder: (context) {
        final full = WindowFullscreen.of(context);
        return ListenableBuilder(
          listenable: Listenable.merge([changes, ?full]),
          builder: (context, _) {
            final view = this.view();
            if (view == null) return const Scaffold();
            return Scaffold(
              body: EdgeBar(
                hides: full?.value ?? false,
                bar: SessionBar(title: title(), tools: tools(full)),
                child: ColoredBox(
                  color: LookTokens.of(context).bg,
                  child: view,
                ),
              ),
            );
          },
        );
      },
    ),
  );
}
