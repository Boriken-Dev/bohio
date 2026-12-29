import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException, Value;

import '../core/core.dart';

/// What only the person knows, to be answered by its [number]; [keepable] when the answer can hold for the next time too,
/// and a password that is typed can be kept in one of [vaults].
typedef SessionQuestion = ({
  int number,
  NewsEventsItemAskedQuestion asked,
  bool keepable,
  List<String> vaults,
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

  /// Leaves [question] without an answer.
  void decline() => _reply(const Reply());

  void _reply(Reply reply) {
    final number = question?.number;
    if (number == null) return;
    withdrawn(number);
    // It may be a password.
    final answer = Value.sensitive(reply.toDart());
    try {
      act((session) => session.answer(number, answer));
    } finally {
      answer.close();
    }
  }

  /// Does [what] in the core, if this is still there. What ended meanwhile refuses, and its end is on its way.
  @protected
  void act(void Function(BohioAppSession session) what) {
    final id = this.id;
    if (id == null) return;
    final session = core.session(id);
    if (session == null) return;
    try {
      what(session);
    } on GuatiaoException catch (refusal) {
      debugPrint('session $id: ${refusal.message}');
    }
  }

  @protected
  void asked(NewsEventsItemAsked event) {
    _questions.add((
      number: event.number.toInt(),
      asked: event.question,
      keepable: event.keepable,
      vaults: event.vaults ?? const [],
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
