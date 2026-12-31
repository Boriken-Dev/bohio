import 'dart:async';

import 'package:caney/window_files.dart';
import 'package:flutter/widgets.dart';

import '../core/core.dart';
import 'session.dart';

/// The kinds of contents that go between this machine's clipboard and a screen's.
const clipKinds = {ClipKind.text, ClipKind.html, ClipKind.picture};

extension ClipOf on NewsEventsItemCopiedClip {
  bool get isEmpty =>
      (text ?? '').isEmpty && (html ?? '').isEmpty && picture == null;
}

ClipboardOffer _offerOf(NewsEventsItemCopiedClip clip) {
  ClipValue<T>? value<T extends Object>(T? it) =>
      it == null ? null : ClipValue(it);
  return ClipboardOffer(
    text: value(clip.text),
    html: value(clip.html),
    picture: value(clip.picture),
    isPrivate: clip.private ?? false,
  );
}

/// Puts [clip] on this machine's clipboard, or as much of it as the system takes.
///
/// A refusal comes back as one. Kinds the system cannot take are offered again without them.
Future<ClipboardWriteAnswer> copyClip(
  BuildContext context,
  NewsEventsItemCopiedClip clip,
) async {
  final offer = _offerOf(clip);
  final answer = await writeClipboard(context, offer);
  if (answer is! ClipboardWriteUnavailable) return answer;
  final less = ClipboardOffer(
    text: answer.kinds.contains(ClipKind.text) ? null : offer.text,
    html: answer.kinds.contains(ClipKind.html) ? null : offer.html,
    picture: answer.kinds.contains(ClipKind.picture) ? null : offer.picture,
    isPrivate: offer.isPrivate,
  );
  if (less.kinds.isEmpty || !context.mounted) return answer;
  return writeClipboard(context, less);
}

/// Keeps the clipboard of this machine and that of a screen the same: what is copied on one can be pasted on the other.
///
/// Only the screens the person linked, and of them the one in front.
class ClipboardLink {
  ClipboardLink({required this.context});

  /// Where the clipboard is asked for; null when there is no such place.
  final BuildContext? Function() context;

  final _linked = <DesktopSession>{};
  DesktopSession? _front;
  bool _watches = false;

  /// How often something else was copied here, and how often it had been when each screen was given it.
  int _copies = 1;
  final _given = Expando<int>();

  /// The screens whose clipboard was asked for to be put here.
  final _wanted = <DesktopSession>{};

  bool holds(Session session) => _linked.contains(session);

  /// Links [session], or ends that.
  void toggle(DesktopSession session) {
    if (!_linked.remove(session)) _linked.add(session);
    _given[session] = null;
    _watch();
    unawaited(_give());
  }

  /// Of the sessions there are, [all], [front] is in front now.
  void follow(Session? front, Iterable<Session> all) {
    _linked.retainWhere(all.contains);
    _wanted.retainWhere(all.contains);
    _watch();
    _front = front is DesktopSession ? front : null;
    unawaited(_give());
  }

  /// Something else is on [session]'s clipboard.
  void changedThere(Session session) {
    if (session != _front || !_linked.contains(session)) return;
    _wanted.add(session as DesktopSession);
    session.askClipboard();
  }

  /// Whether [clip], which came from [session], was asked for here. It is put on this machine's clipboard then.
  bool takes(Session session, NewsEventsItemCopiedClip clip) {
    if (!_wanted.remove(session)) return false;
    final place = context();
    if (place != null && !clip.isEmpty) unawaited(copyClip(place, clip));
    return true;
  }

  void dispose() {
    _linked.clear();
    _watch();
  }

  void _watch() {
    final watches = _linked.isNotEmpty;
    if (watches == _watches) return;
    _watches = watches;
    if (watches) {
      clipboardWatch.addListener(_copiedHere);
    } else {
      clipboardWatch.removeListener(_copiedHere);
    }
  }

  void _copiedHere() {
    // What this app puts there is told as nobody's.
    if (clipboardWatch.value == null) return;
    _copies++;
    unawaited(_give());
  }

  Future<void> _give() async {
    final session = _front;
    final place = context();
    if (session == null ||
        place == null ||
        !_linked.contains(session) ||
        !session.takesInput ||
        !session.clipboard ||
        _given[session] == _copies) {
      return;
    }
    final copy = _copies;
    // What a password manager marks as private is not read.
    final answer = await readClipboard(place, kinds: clipKinds);
    if (answer is! ClipboardRead || copy != _copies || session != _front) {
      return;
    }
    _given[session] = copy;
    if (answer.contents.kinds.isNotEmpty) {
      session.giveClipboard(answer.contents);
    }
  }
}
