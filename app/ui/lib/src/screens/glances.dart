import 'dart:async';

import 'package:flutter/widgets.dart';

import '../sessions/sessions.dart';

/// Asks the shelf for what changes with no record changing, as [child] comes into view and as the sessions change.
class Glances extends StatefulWidget {
  const Glances({super.key, required this.sessions, required this.child});

  final Sessions sessions;
  final Widget child;

  @override
  State<Glances> createState() => _GlancesState();
}

class _GlancesState extends State<Glances> {
  @override
  void initState() {
    super.initState();
    widget.sessions.addListener(_glance);
    _glance();
  }

  void _glance() => unawaited(widget.sessions.shelf.glance());

  @override
  void dispose() {
    widget.sessions.removeListener(_glance);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}
