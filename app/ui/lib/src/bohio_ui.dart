import 'dart:async';

import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import 'app_frame.dart';
import 'collection/shelf.dart';
import 'look.dart';
import 'screens/home.dart';
import 'screens/record_actions.dart';
import 'sessions/sessions.dart';
import 'start.dart';

class BohioUi extends StatefulWidget {
  const BohioUi({
    super.key,
    required this.sessions,
    this.layout,
    this.television = false,
    this.notifier,
    this.starts,
    this.links,
    this.above,
  });

  final Sessions sessions;

  /// Where the arrangement of the window is kept; for as long as the app runs when absent.
  final LayoutStore? layout;

  /// Seen from across a room and steered with a remote. It is dark there until the person says otherwise: a television
  /// says that it is light whatever its person likes.
  final bool television;

  /// What tells the person of something while they do not look at the window.
  final AppNotifier? notifier;

  /// The later starts of the app.
  final Stream<SecondStart>? starts;

  /// The addresses that other apps ask to open.
  final SystemLinks? links;

  /// What stands over every page of the window; see [AppFrame.above].
  final Widget? above;

  @override
  State<BohioUi> createState() => _BohioUiState();
}

class _BohioUiState extends State<BohioUi> {
  late final _layout = ShellLayout(store: widget.layout ?? MemoryLayoutStore());
  final _notices = ShellNotices();
  late final _appearance = Appearance(
    looks: looks,
    brand: brand,
    words: pack,
    choice: appearanceIn(_shelf.choices),
    onChanged: _keep,
    defaultMode: widget.television ? ThemeMode.dark : ThemeMode.system,
  );

  Shelf get _shelf => widget.sessions.shelf;

  @override
  void initState() {
    super.initState();
    _shelf.addListener(_follow);
    // What the app was started to open is shown, whatever page was left open the last time.
    if (widget.sessions.shown != null) _layout.select('sessions');
    unawaited(_layout.load());
  }

  /// Another program may have chosen something else.
  void _follow() {
    final kept = appearanceIn(_shelf.choices);
    if (_appearance.choice != kept) _appearance.choice = kept;
  }

  void _keep(AppearanceChoice choice) {
    // With nowhere to keep it, it holds for as long as the app runs.
    if (_shelf.why != null) return;
    final chosen = {
      for (final MapEntry(:key, :value) in choice.toMap().entries)
        key: value.isEmpty ? null : value,
    };
    unawaited(_write(chosen));
  }

  Future<void> _write(Map<String, Object?> chosen) async {
    if (!await tryFor(_notices, () => _shelf.chooseAll(chosen)) && mounted) {
      _follow();
    }
  }

  @override
  void dispose() {
    _shelf.removeListener(_follow);
    _appearance.dispose();
    _notices.dispose();
    _layout.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AppFrame(
    appearance: _appearance,
    television: widget.television,
    above: widget.above,
    home: Home(
      sessions: widget.sessions,
      layout: _layout,
      appearance: _appearance,
      notices: _notices,
      notifier: widget.notifier,
      starts: widget.starts,
      links: widget.links,
    ),
  );
}
