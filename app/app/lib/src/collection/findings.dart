import '../core/core.dart';
import 'new_id.dart';
import 'shelf.dart';

/// What files hold, put together for the person to choose from. Nothing of it is kept yet.
class Findings {
  /// Puts [read] together. What was at the top of a file goes [into] a kept folder, or to the top. A folder or a host that
  /// is in several of them, or kept already, is one.
  Findings(Shelf shelf, Iterable<Found> read, {String? into}) {
    final places = {
      for (final each in shelf.all)
        if (each is Folder || each is Host) _placeOf(each): each.id,
    };
    for (final found in read) {
      leftovers.addAll(found.leftovers);
      final ids = <String, String>{};
      // A folder comes before what is in it.
      for (final record in found.records) {
        final parent = record.parent;
        final here = record.changed({
          'parent': parent == null ? into : ids[parent] ?? into,
        });
        final known = shelf[here.id];
        switch (here) {
          case Folder() || Host():
            // One that was exported here is the same, whatever became of it since.
            ids[here.id] = known is Folder || known is Host
                ? here.id
                : places.putIfAbsent(_placeOf(here), () {
                    _places[here.id] = here;
                    return here.id;
                  });
          case Connection():
            if (connections.any((each) => each.id == here.id)) continue;
            if (known == null) {
              connections.add(here);
            } else {
              final again = here.changed({'id': newId()}) as Connection;
              connections.add(again);
              _again.add(again.id);
            }
          case Profile() || Source():
            if (known == null && extras.every((each) => each.id != here.id)) {
              extras.add(here);
            }
        }
      }
    }
    final there = {
      for (final each in shelf.all)
        if (each is Connection) _wayOf(each),
    };
    kept = {
      for (final each in connections)
        if (_again.contains(each.id) || there.contains(_wayOf(each))) each.id,
    };
    for (final each in connections) {
      _holding.addAll(_above(each));
    }
  }

  final connections = <Connection>[];
  final leftovers = <ImportedLeftoversItem>[];

  /// The profiles and the sources that are not kept yet.
  final extras = <Record>[];

  /// The connections that are kept under the id they had, and have another one here.
  final _again = <String>{};

  /// The ids of those the person has kept already, by their name and where they lead.
  late final Set<String> kept;

  /// The new folders and hosts, by their ids.
  final _places = <String, Record>{};

  /// The new folders and hosts with a connection somewhere in them.
  final _holding = <String>{};

  /// The connections of [ids] with the new folders and hosts they are in. A folder that was empty comes along, one whose
  /// connections all stay behind does not.
  List<Record> chosen(Set<String> ids) {
    final taken = connections.where((each) => ids.contains(each.id)).toList();
    final around = {for (final each in taken) ..._above(each)};
    bool goes(Record place) =>
        around.contains(place.id) ||
        !_holding.contains(place.id) &&
            switch (_places[place.parent]) {
              null => true,
              final parent => goes(parent),
            };
    return [..._places.values.where(goes), ...taken];
  }

  /// Whether a connection is in a new folder.
  bool get hasFolders => _holding.isNotEmpty;

  /// The names of the new folders and hosts [connection] is in, the outermost first.
  String folderOf(Connection connection) =>
      _above(connection).map((id) => _places[id]!.name).join(' / ');

  /// The ids of the new folders and hosts [record] is in, the outermost first.
  List<String> _above(Record record) {
    final ids = <String>[];
    for (
      var next = _places[record.parent];
      next != null;
      next = _places[next.parent]
    ) {
      ids.insert(0, next.id);
    }
    return ids;
  }

  /// All of a folder or a host but its id: what it hands on to what is in it counts too.
  static String _placeOf(Record place) =>
      '${place.changed({'id': ''}).toDart()}';

  static (String, String, String?, int?, String?, String?) _wayOf(
    Connection connection,
  ) => (
    connection.name,
    connection.scheme,
    // One in a host is told by the host it is in.
    connection.address ?? connection.parent,
    connection.port,
    connection.path,
    connection.username,
  );
}
