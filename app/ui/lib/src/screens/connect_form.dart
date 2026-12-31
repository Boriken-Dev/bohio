import 'package:caney/command_line.dart';
import 'package:caney/look.dart';
import 'package:caney/shell.dart';
import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../core/core.dart';
import 'words.dart';

/// Asks for an address and what to open there.
class ConnectForm extends StatefulWidget {
  const ConnectForm({
    super.key,
    required this.core,
    required this.onOpen,
    required this.onKeep,
    required this.onSettings,
    this.isFirst = false,
    this.address,
  });

  final Core core;
  final ValueChanged<Open> onOpen;

  /// Keeps it for another time; null when nothing can be kept.
  final ValueChanged<Open>? onKeep;

  /// Lets the person set more of it before it is opened; null when that cannot be.
  final ValueChanged<Open>? onSettings;

  /// Whether a remote starts here, as nothing beside it is there to start at.
  final bool isFirst;

  /// What the box begins with.
  final String? address;

  @override
  State<ConnectForm> createState() => _ConnectFormState();
}

class _ConnectFormState extends State<ConnectForm> {
  late final _address = TextEditingController(text: widget.address);

  /// What the person chose, if they did.
  OpenSurface? _chosen;

  /// Keeps what is typed, and its focus, as [ConnectForm.isFirst] changes.
  final _form = GlobalKey();

  OpenSurface get _surface =>
      _chosen ?? widget.core.spoken.usualOf(_address.text);

  static const _terminal = OpenSurfaceTerminal();
  static const _desktop = OpenSurfaceDesktop();

  @override
  void dispose() {
    _address.dispose();
    super.dispose();
  }

  void _open() => _with(widget.onOpen);

  void _with(ValueChanged<Open> act) {
    final address = _address.text.trim();
    if (address.isEmpty) return;
    final surface = widget.core.spoken.surfaceOf(address, _surface);
    act(Open(address: address, surface: surface));
  }

  /// Where typing takes no part of the screen: on a phone or a television the focus alone brings up the keyboard over it.
  static bool get _hasKeys => switch (defaultTargetPlatform) {
    TargetPlatform.windows ||
    TargetPlatform.linux ||
    TargetPlatform.macOS => true,
    _ => false,
  };

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    final words = Theme.of(context).textTheme;
    final form = Center(
      key: _form,
      child: SingleChildScrollView(
        padding: EdgeInsets.all(look.gap),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 520),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            spacing: look.gap,
            children: [
              Row(
                spacing: look.gap,
                children: [
                  Image.asset(
                    'assets/icon/bohio-app_mark.png',
                    width: 56,
                    excludeFromSemantics: true,
                  ),
                  Expanded(
                    child: Text(
                      'Open another machine',
                      style: words.headlineSmall,
                    ),
                  ),
                ],
              ),
              TextField(
                key: const ValueKey('address'),
                controller: _address,
                autofocus: _hasKeys,
                autocorrect: false,
                enableSuggestions: false,
                keyboardType: TextInputType.url,
                textInputAction: TextInputAction.go,
                onSubmitted: (_) => _open(),
                decoration: const InputDecoration(
                  labelText: 'Address',
                  hintText: 'host:port, ssh://user@host, rdp://host, vnc://host or serial://COM3',
                  border: OutlineInputBorder(),
                ),
              ),
              // Most machines without Bohío have one or the other.
              ListenableBuilder(
                listenable: _address,
                builder: (context, _) =>
                    !widget.core.spoken.hasBoth(_address.text)
                    ? const SizedBox.shrink()
                    : Align(
                        alignment: AlignmentDirectional.centerStart,
                        child: SegmentedChoice<OpenSurface>(
                          label: 'What to open',
                          options: const [
                            SegmentOption(
                              value: _terminal,
                              label: 'Terminal',
                              icon: Icons.terminal,
                            ),
                            SegmentOption(
                              value: _desktop,
                              label: 'Screen',
                              icon: Icons.desktop_windows_outlined,
                            ),
                          ],
                          selected: _surface,
                          onChanged: (surface) =>
                              setState(() => _chosen = surface),
                        ),
                      ),
              ),
              ListenableBuilder(
                listenable: _address,
                builder: (context, _) {
                  final empty = _address.text.trim().isEmpty;
                  return Row(
                    spacing: look.padding,
                    children: [
                      Expanded(
                        child: FilledButton(
                          onPressed: empty ? null : _open,
                          child: const Text('Open'),
                        ),
                      ),
                      if (widget.onSettings case final settings?)
                        OutlinedButton(
                          onPressed: empty ? null : () => _with(settings),
                          child: const Text('Settings'),
                        ),
                      if (widget.onKeep case final keep?)
                        OutlinedButton(
                          onPressed: empty ? null : () => _with(keep),
                          child: const Text('Keep'),
                        ),
                    ],
                  );
                },
              ),
              ListenableBuilder(
                listenable: _address,
                builder: (context, _) =>
                    widget.core.spoken.isInTheClear(_address.text)
                    ? Text(
                        'Nothing on the way to it is encrypted: what you type, a password too, can be read and changed. Use ssh where the machine has it.',
                        style: words.bodyMedium?.copyWith(color: look.warning),
                      )
                    : !widget.core.spoken.isNode(_address.text)
                    ? const SizedBox.shrink()
                    : Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        spacing: look.gap,
                        children: [
                          Divider(color: look.border),
                          Text(
                            'A machine with Bohío has to allow this app first. Its owner runs this there:',
                            style: words.bodyMedium?.copyWith(
                              color: look.muted,
                            ),
                          ),
                          CommandLine(
                            approvalFor(widget.core.clientId, _surface),
                          ),
                        ],
                      ),
              ),
            ],
          ),
        ),
      ),
    );
    return widget.isFirst ? FirstFocus(child: form) : form;
  }
}
