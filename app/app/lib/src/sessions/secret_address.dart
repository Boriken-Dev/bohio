import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:guatiao/guatiao.dart' show GuatiaoException;

import '../core/core.dart';
import 'asking.dart';

/// The address of a kept connection with its password, on its way from the vault. The person may be asked to unlock that.
class SecretAddress extends ChangeNotifier with Asking {
  /// Begins to read it. Throws a [GuatiaoException] that says why when the connection has none to give.
  SecretAddress(this.core, String connection)
    : _id = core.addressWithPassword(connection);

  @override
  final Core core;
  int? _id;
  final _done = Completer<String?>();

  @override
  int? get id => _id;

  /// The address; null when it was not read, and [why] tells the reason.
  Future<String?> get address => _done.future;

  /// Why it was not read; null when the person left it.
  String? get why => _why;
  String? _why;

  void take(NewsEventsItem event) {
    switch (event) {
      case NewsEventsItemAsked():
        asked(event);
      case NewsEventsItemWithdrawn(:final number):
        withdrawn(number.toInt());
      case NewsEventsItemEnded(:final ending, :final words):
        final number = _id;
        _id = null;
        dropQuestions();
        String? address;
        if (ending == NewsEventsItemEndedEnding.exited && number != null) {
          try {
            address = core.takeAddress(number);
          } on GuatiaoException catch (refusal) {
            _why = refusal.message;
          }
        } else if (ending != NewsEventsItemEndedEnding.closed) {
          _why = words;
        }
        if (!_done.isCompleted) _done.complete(address);
        notifyListeners();
      default:
        return;
    }
  }

  /// Reads it no longer.
  void stop() {
    if (_id case final id?) core.stopSearch(id);
  }
}
