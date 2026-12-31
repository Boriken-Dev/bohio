import 'dart:async';

import 'package:caney/caney.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;
import 'package:material_ui/material_ui.dart';

import 'app_frame.dart';
import 'bohio_ui.dart';
import 'core/remote_core.dart';
import 'core/sound_out.dart';
import 'look.dart';
import 'sessions/sessions.dart';

/// The core of the page at [page]: its link is at `/link` of the page's own host and port, its key behind `#`. Null
/// without a key, as after a reload, where only the window's own `#/` is there.
RemoteCore? coreAt(Uri page, {SoundOut? sound}) {
  final key = page.fragment;
  if (key.isEmpty || key.startsWith('/')) return null;
  return RemoteCore(
    Uri(
      scheme: page.isScheme('https') ? 'wss' : 'ws',
      host: page.host,
      port: page.port,
      path: '/link',
    ),
    key,
    sound: sound,
  );
}

/// The app in a page: it links to the core, says so while it has no link, and lets the person connect again.
class PageApp extends StatefulWidget {
  const PageApp({super.key, required this.core, this.prepare, this.layout});

  /// The core to link to; null where the page's address holds no key.
  final RemoteCore? core;

  /// What has to be loaded before the first link is made.
  final Future<void> Function()? prepare;

  /// Where the arrangement of the window is kept.
  final LayoutStore? layout;

  @override
  State<PageApp> createState() => _PageAppState();
}

class _PageAppState extends State<PageApp> {
  final _appearance = Appearance(looks: looks, brand: brand, words: pack);

  /// Made with the first link, and kept: a tab whose session ended with a link is opened again over the next one.
  Sessions? _sessions;
  bool _prepared = false;
  bool _connecting = false;

  /// Why the last try to connect did not work.
  String? _why;

  @override
  void initState() {
    super.initState();
    if (widget.core != null) unawaited(_connect());
  }

  Future<void> _connect() async {
    if (_connecting) return;
    setState(() {
      _connecting = true;
      _why = null;
    });
    final core = widget.core!;
    try {
      if (!_prepared) {
        await widget.prepare?.call();
        _prepared = true;
      }
      await core.connect();
      if (!mounted) return unawaited(core.close());
      if (_sessions case final sessions?) {
        unawaited(sessions.shelf.reopen());
      } else {
        _sessions = Sessions(core);
      }
    } on GuatiaoException catch (refusal) {
      _why = refusal.message;
    } on Object catch (error) {
      debugPrint('$error');
      _why = _prepared
          ? 'The address of the link is not one.'
          : "The page's files could not all be loaded.";
    }
    if (mounted) setState(() => _connecting = false);
  }

  @override
  void dispose() {
    _sessions?.dispose();
    unawaited(widget.core?.close());
    _appearance.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (_sessions case final sessions?) {
      return BohioUi(sessions: sessions, layout: widget.layout, above: _lost());
    }
    return AppFrame(
      appearance: _appearance,
      home: Scaffold(body: _linking()),
    );
  }

  /// What is said while there was never a link.
  Widget _linking() {
    if (widget.core == null) {
      return const EmptyState(
        problem: true,
        icon: Icons.key_off_outlined,
        title: 'This page has no key',
        body: 'Open the whole address that Bohío gave when it started.',
      );
    }
    if (_why case final why?) {
      return EmptyState(
        problem: true,
        icon: Icons.link_off,
        title: 'Bohío could not be reached',
        body: why,
        actions: [
          FilledButton(onPressed: _connect, child: const Text('Try again')),
        ],
      );
    }
    return const EmptyState(icon: Icons.link, title: 'Connecting to Bohío…');
  }

  /// What stands over the app while its link is lost.
  Widget _lost() => ValueListenableBuilder(
    valueListenable: widget.core!.lost,
    builder: (context, lost, _) => lost == null
        ? const SizedBox.shrink()
        : MaterialBanner(
            content: Text(
              _why == null
                  ? 'The link to Bohío was lost, and what was open has ended.'
                  : 'The link to Bohío could not be made again: $_why',
            ),
            actions: [
              TextButton(
                onPressed: _connecting ? null : _connect,
                child: Text(_connecting ? 'Connecting…' : 'Connect again'),
              ),
            ],
          ),
  );
}
