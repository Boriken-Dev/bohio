import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException, Value;

import '../core/core.dart';

/// What only the person knows, to be answered by its [number]; [keepable] when the answer can hold for the next time too,
/// and a password that is typed can be kept in one of [vaults]. [fromVault] when a login of a vault can answer it.
typedef SessionQuestion = ({
  int number,
  NewsEventsItemAskedQuestion asked,
  bool keepable,
  List<String> vaults,
  bool fromVault,
});

/// What the core does for the person and asks them about: a session, or a search.
mixin Asking on ChangeNotifier {
  final _questions = <SessionQuestion>[];

  Core get core;

  /// The core's number for it; null while it is not at work there.
  int? get id;

  /// What is asked now, the oldest first.
  SessionQuestion? get question => _questions.firstOrNull;

  /// Answers [question], which shows who a machine says it is: it is the one that is meant.
  void trust({required bool always}) {
    final shown = question?.asked.identity;
    if (shown == null) return;
    _reply(Reply(values: {'fingerprint': shown.fingerprint}, always: always));
  }

  /// Answers [question] with [values], by the names of its fields, to be kept in the vault [keepIn] once it is right.
  void fill(Map<String, Object?> values, {String? keepIn}) =>
      _reply(Reply(values: values, keepIn: keepIn));

  /// Answers [question] with the password that [reference] names in a vault.
  void fillFrom(String reference) => _reply(Reply(login: reference));

  /// Leaves [question] without an answer.
  void decline() => _reply(const Reply());

  void _reply(Reply reply) {
    final number = question?.number;
    if (number == null) return;
    withdrawn(number);
    // It may be a password.
    final answer = Value.sensitive(reply.toDart());
    unawaited(
      act((session) => session.answer(number, answer))
          .whenComplete(answer.close),
    );
  }

  /// Done once the last that was asked of it is.
  Future<void> _last = Future.value();

  /// Does [what] in the core, if this is still there. What ended meanwhile refuses, and its end is on its way.
  ///
  /// Each waits for the one before it: a core a link away need not keep the order of what it is asked at once.
  @protected
  Future<void> act(Future<void> Function(CoreSession session) what) {
    final id = this.id;
    if (id == null) return Future.value();
    final done = _last.then((_) async {
      try {
        final session = await core.session(id);
        if (session != null) await what(session);
      } on GuatiaoException catch (refusal) {
        debugPrint('session $id: ${refusal.message}');
      }
    });
    _last = done.then((_) {}, onError: (Object _) {});
    return done;
  }

  @protected
  void asked(NewsEventsItemAsked event) {
    _questions.add((
      number: event.number.toInt(),
      asked: event.question,
      keepable: event.keepable,
      vaults: event.vaults ?? const [],
      fromVault: event.fromVault ?? false,
    ));
    notifyListeners();
  }

  /// Nobody waits for the answer to the question [number] any more.
  @protected
  void withdrawn(int number) {
    _questions.removeWhere((each) => each.number == number);
    notifyListeners();
  }

  /// Nobody waits for any answer.
  @protected
  void dropQuestions() => _questions.clear();
}
