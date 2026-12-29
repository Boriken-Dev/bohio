import 'package:caney/shell.dart';
import 'package:flutter/widgets.dart';

/// Gives the focus to the first control in [child] as it appears, where a remote steers and nothing has the focus:
/// without one, OK does nothing and the person does not see where they are.
class FirstFocus extends StatefulWidget {
  const FirstFocus({super.key, required this.child});

  final Widget child;

  @override
  State<FirstFocus> createState() => _FirstFocusState();
}

class _FirstFocusState extends State<FirstFocus> {
  final _node = FocusNode(canRequestFocus: false, skipTraversal: true);

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) => _give());
  }

  void _give() {
    if (!mounted || ShellReach.of(context).steering != Steering.arrows) return;
    if (_node.enclosingScope?.focusedChild != null) return;
    final controls = ReadingOrderTraversalPolicy().sortDescendants(
      _node.traversalDescendants,
      _node,
    );
    controls.firstOrNull?.requestFocus();
  }

  @override
  void dispose() {
    _node.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Focus(
    focusNode: _node,
    canRequestFocus: false,
    skipTraversal: true,
    includeSemantics: false,
    child: widget.child,
  );
}
