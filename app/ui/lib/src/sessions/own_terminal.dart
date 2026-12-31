/// The terminal program of the computer the person is at, for what they would rather have there.
abstract interface class OwnTerminal {
  /// Opens the kept connection [id]. Answers why it could not, for a person.
  Future<String?> open(String id);
}
