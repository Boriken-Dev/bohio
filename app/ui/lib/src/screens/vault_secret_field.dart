import 'package:material_ui/material_ui.dart';

/// Whether [text] is, or is becoming, the name of a place a secret is kept in: `secret:NAME/ITEM#FIELD` or `file:PATH`.
bool mayNameAPlace(String text) => const [
  'secret:',
  'file:',
].any((start) => start.startsWith(text) || text.startsWith(start));

/// A setting that takes only where a secret is kept, and never the secret. What is typed there and is no place is
/// drawn as dots, as it may be the secret itself.
class SecretPlaceField extends StatefulWidget {
  const SecretPlaceField({
    super.key,
    required this.label,
    required this.onChanged,
    this.about,
    this.initial,
    this.placeholder,
    this.problem,
    this.enabled = true,
    String? takes,
  }) : takes = takes ?? 'secret:vault/item#field or file:/path';

  final String label;

  /// What the setting is for, in the provider's words.
  final String? about;

  /// The place as it is kept; [placeholder] where something is kept that is not shown.
  final String? initial;
  final String? placeholder;
  final String? problem;
  final bool enabled;

  /// The ways a place can be written here, as the person reads them.
  final String takes;

  /// Null for none; [placeholder] for what is kept to stay.
  final ValueChanged<String?> onChanged;

  @override
  State<SecretPlaceField> createState() => _SecretPlaceFieldState();
}

class _SecretPlaceFieldState extends State<SecretPlaceField> {
  late final bool _held =
      widget.placeholder != null && widget.initial == widget.placeholder;
  late final _text = TextEditingController(
    text: _held ? '' : widget.initial ?? '',
  );

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  void _changed(String typed) {
    setState(() {});
    final text = typed.trim();
    widget.onChanged(
      text.isNotEmpty
          ? text
          : _held
          ? widget.placeholder
          : null,
    );
  }

  @override
  Widget build(BuildContext context) => TextField(
    controller: _text,
    enabled: widget.enabled,
    obscureText: !mayNameAPlace(_text.text.trim()),
    autocorrect: false,
    enableSuggestions: false,
    onChanged: _changed,
    decoration: InputDecoration(
      labelText: widget.label,
      helperText: [
        'Not the secret itself, but where it is kept: ${widget.takes}.',
        ?widget.about,
      ].join(' '),
      helperMaxLines: 5,
      hintText: _held ? 'Kept as it is. Type a place to replace it.' : null,
      floatingLabelBehavior: _held ? FloatingLabelBehavior.always : null,
      errorText: widget.problem,
      errorMaxLines: 4,
      border: const OutlineInputBorder(),
    ),
  );
}
