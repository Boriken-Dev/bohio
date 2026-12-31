import 'dart:async';

import 'package:caney/caney.dart';
import 'package:material_ui/material_ui.dart';

import '../collection/new_id.dart';
import '../collection/shelf.dart';
import '../core/core.dart';
import '../sessions/sessions.dart';
import '../sessions/sharing.dart';
import 'glances.dart';
import 'question_view.dart';
import 'record_actions.dart';
import 'words.dart';

/// Which other apps may use the person's machines through this one, and what they do now.
class SharingPage extends StatelessWidget {
  const SharingPage({super.key, required this.sessions, this.livesOn = false});

  final Sessions sessions;

  /// Whether the app goes on without its window while it lets others in.
  final bool livesOn;

  Sharing get _sharing => sessions.sharing;

  @override
  Widget build(BuildContext context) =>
      Glances(sessions: sessions, child: _groups());

  Widget _groups() => ListenableBuilder(
    listenable: Listenable.merge([_sharing, sessions.shelf]),
    builder: (context, _) {
      final shelf = sessions.shelf;
      final look = LookTokens.of(context);
      if (shelf.why case final why?) {
        return EmptyState(
          problem: true,
          icon: Icons.folder_off_outlined,
          title: 'Nothing can be kept',
          body: why,
        );
      }
      final shared = shelf.shared();
      return Align(
        alignment: AlignmentDirectional.topStart,
        child: SingleChildScrollView(
          padding: EdgeInsets.all(look.gap),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: look.gap,
              children: [
                _where(context),
                if (_sharing.asking.isNotEmpty) _asks(context, shared),
                if (_sharing.knocks.isNotEmpty) _outside(context),
                for (final guest in shared.guests)
                  _guest(context, shared, guest),
              ],
            ),
          ),
        ),
      );
    },
  );

  Widget _where(BuildContext context) {
    final served = _sharing.served;
    return SettingsGroup(
      title: 'Other apps',
      children: [
        SettingsSwitch(
          title: 'Let other apps use what you share with them',
          description:
              'While Bohío runs, an app you let in opens your machines through it. Passwords stay here: what a machine asks is asked '
              'of you.',
          value: _sharing.on,
          onChanged: (on) => tryIt(context, () => _sharing.turn(on: on)),
        ),
        if (_sharing.on) ...[
          SettingsSwitch(
            title: 'Also from other computers',
            description: 'On every network this computer is on. An app from there is let in by you like any other.',
            value: _sharing.anywhere,
            onChanged: (on) =>
                tryIt(context, () => _sharing.turn(on: true, anywhere: on)),
          ),
          if (_sharing.anywhere)
            SettingsSwitch(
              title: 'Say so on the local network',
              description: switch (served) {
                Served(:final announcedAs?) =>
                  'Another Bohío finds this one as "$announcedAs". The name of this computer is not told.',
                Served(:final notAnnounced?) => notAnnounced,
                _ => 'Another Bohío finds this one without its address. The name of this computer is not told.',
              },
              value: _sharing.announce,
              onChanged: (on) => tryIt(context, () => _sharing.tellOthers(on)),
            ),
          if (_sharing.why case final why?)
            SettingsRow(
              title: 'It did not work',
              description: why,
              leading: Icon(
                Icons.error_outline,
                color: LookTokens.of(context).danger,
              ),
              control: OutlinedButton(
                onPressed: _sharing.again,
                child: const Text('Try again'),
              ),
            ),
          if (served != null)
            SettingsRow(
              title: 'Where an app finds Bohío, and the id Bohío proves there',
              content: SelectableText(
                [...served.endpoints, served.id].join('\n'),
                style: const TextStyle(fontFamily: 'monospace'),
              ),
            ),
          if (served != null && livesOn)
            const SettingsRow(
              title: 'Closing the window leaves Bohío running',
              description: 'Its icon in the tray opens it again. Quit ends it for the other apps too.',
              control: OutlinedButton(onPressed: quitApp, child: Text('Quit')),
            ),
        ],
      ],
    );
  }

  Widget _asks(BuildContext context, Shared shared) => SettingsGroup(
    title: 'They wait for you',
    children: [
      for (final visit in _sharing.asking)
        SettingsRow(
          key: ValueKey(visit.id),
          title: visitWords(sessions.shelf, shared, visit),
          description: visit.question?.asked.title,
          control: FilledButton(
            onPressed: () => unawaited(answerFor(context, sessions, visit)),
            child: const Text('Answer'),
          ),
        ),
    ],
  );

  Widget _outside(BuildContext context) => SettingsGroup(
    title: 'Apps that want in',
    description: 'Let one in only if the app shows this same id of itself.',
    children: [
      for (final knock in _sharing.knocks)
        SettingsRow(
          key: ValueKey(knock.app),
          title: switch (knock.from) {
            final from? => 'From $from',
            null => 'From this computer',
          },
          content: SelectableText(
            knock.app,
            style: const TextStyle(fontFamily: 'monospace'),
          ),
          control: Row(
            mainAxisSize: MainAxisSize.min,
            spacing: 8,
            children: [
              TextButton(
                onPressed: () => _sharing.ignore(knock.app),
                child: const Text('Ignore'),
              ),
              FilledButton(
                onPressed: () => unawaited(_letIn(context, knock.app)),
                child: const Text('Let in'),
              ),
            ],
          ),
        ),
    ],
  );

  Widget _guest(BuildContext context, Shared shared, Guest guest) {
    final shelf = sessions.shelf;
    final open = [
      for (final visit in _sharing.visits)
        if (visit.apps.contains(guest.id))
          shelf[visit.connection]?.name ?? 'a machine',
    ];
    return SettingsGroup(
      title: guest.name,
      trailing: ToolMenu(
        icon: Icons.more_vert,
        tooltip: 'More for ${guest.name}',
        items: () => [
          ShellMenuItem(
            label: 'Rename',
            icon: Icons.edit_outlined,
            onPressed: () => unawaited(_rename(context, guest)),
          ),
          ShellMenuItem(
            label: 'Let it in no longer',
            icon: Icons.block,
            onPressed: () => unawaited(_turnAway(context, guest)),
          ),
        ],
      ),
      children: [
        SettingsRow(
          title: open.isEmpty
              ? 'It has nothing open'
              : 'It has ${open.join(', ')} open',
          content: SelectableText(
            guest.id,
            style: const TextStyle(fontFamily: 'monospace'),
          ),
        ),
        for (final share in shared.shares)
          if (share.guest == guest.id)
            SettingsRow(
              key: ValueKey(share.id),
              title: sharedName(shelf, share),
              description: rightsWords(share),
              control: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  ToolButton(
                    icon: Icons.tune,
                    tooltip: 'Change what ${guest.name} may do',
                    onPressed: () =>
                        unawaited(askRights(context, sessions, guest, share)),
                  ),
                  ToolButton(
                    icon: Icons.delete_outline,
                    tooltip: 'Take it back from ${guest.name}',
                    onPressed: () =>
                        tryIt(context, () => shelf.unshare(share.id)),
                  ),
                ],
              ),
            ),
        SettingsRow(
          title: 'Share with ${guest.name}',
          description: 'All, a folder, a host or a connection.',
          control: OutlinedButton(
            onPressed: () => unawaited(_shareMore(context, guest)),
            child: const Text('Choose'),
          ),
        ),
      ],
    );
  }

  Future<void> _letIn(BuildContext context, String app) async {
    final name = await askName(
      context,
      title: 'Which app is it?',
      action: 'Let it in',
    );
    if (name == null || !context.mounted) return;
    await tryIt(
      context,
      () => sessions.shelf.letIn(
        Guest(id: app, name: name, at: DateTime.now().toUtc()),
      ),
    );
  }

  Future<void> _rename(BuildContext context, Guest guest) async {
    final name = await askName(
      context,
      title: 'Rename ${guest.name}',
      action: 'Rename',
      before: guest.name,
    );
    if (name == null || !context.mounted) return;
    await tryIt(
      context,
      () => sessions.shelf.letIn(Guest(id: guest.id, name: name, at: guest.at)),
    );
  }

  Future<void> _turnAway(BuildContext context, Guest guest) async {
    final sure = await confirmRemoval(
      context,
      title: 'Let ${guest.name} in no longer?',
      body: 'What it has open ends, and what you shared with it is forgotten.',
      action: 'Let it in no longer',
    );
    if (sure && context.mounted) {
      await tryIt(context, () => sessions.shelf.turnAway(guest.id));
    }
  }

  /// Asks what to share, and then what may be done with it.
  Future<void> _shareMore(BuildContext context, Guest guest) async {
    final shelf = sessions.shelf;
    final records = [
      for (final each in shelf.all)
        if (each is Folder || each is Host || each is Connection) each,
    ]..sort((one, two) => shelf.pathOf(one).compareTo(shelf.pathOf(two)));
    void choose(Record? record) =>
        unawaited(shareWith(context, sessions, guest, record));
    await showCommandPalette(
      context,
      items: [
        CommandItem(
          label: 'Everything here, also what is plugged in or added later',
          icon: Icons.all_inclusive,
          run: () => choose(null),
        ),
        for (final record in records)
          CommandItem(
            id: record.id,
            label: shelf.pathOf(record),
            icon: iconOf(record),
            run: () => choose(record),
          ),
      ],
    );
  }
}

/// Asks what [guest] may do with [record], or with everything, as it was last said if it was.
Future<void> shareWith(
  BuildContext context,
  Sessions sessions,
  Guest guest,
  Record? record,
) {
  final before = sessions.shelf.shared().shares.where(
    (each) => each.guest == guest.id && each.record == record?.id,
  );
  return askRights(
    context,
    sessions,
    guest,
    before.firstOrNull ??
        Share(
          id: newId(),
          guest: guest.id,
          record: record?.id,
          rights: const ['operator'],
        ),
  );
}

/// What [share] is of, by the way to it.
String sharedName(Shelf shelf, Share share) => switch (share.record) {
  null => 'Everything',
  final id => switch (shelf[id]) {
    final record? => shelf.pathOf(record),
    null => 'Something that is kept no more',
  },
};

/// Who opens what, for a person who is asked something for it.
String visitWords(Shelf shelf, Shared shared, Visit visit) {
  final names = [
    for (final app in visit.apps)
      shared.guests.where((each) => each.id == app).firstOrNull?.name ??
          'An app',
  ];
  final who = names.isEmpty ? 'An app' : names.join(' and ');
  return '$who opens ${shelf[visit.connection]?.name ?? 'a machine'}';
}

/// How long the next question of a machine is waited for before the person is let go.
const _nextQuestion = Duration(seconds: 3);

/// The visits whose questions are before the person.
final _answered = <Visit>{};

/// Whether what [visit] asks is before the person already.
bool isAnswered(Visit visit) => _answered.contains(visit);

/// Puts what [visit] asks before the person, one question after the other, and says for whom it is.
Future<void> answerFor(
  BuildContext context,
  Sessions sessions,
  Visit visit,
) async {
  if (visit.question == null || !_answered.add(visit)) return;
  final navigator = Navigator.of(context, rootNavigator: true);
  final shelf = sessions.shelf;
  final title = visitWords(shelf, shelf.shared(), visit);
  var shown = true;
  Timer? leaves;
  void leave() {
    if (!shown) return;
    shown = false;
    navigator.pop();
  }

  void follow() {
    leaves?.cancel();
    if (visit.isOver) {
      leave();
    } else if (visit.question == null) {
      // A machine that is known now may still ask for a password.
      leaves = Timer(_nextQuestion, leave);
    }
  }

  visit.addListener(follow);
  try {
    await showShellDialog<void>(
      context,
      builder: (_) => ShellDialog(
        title: title,
        body: ListenableBuilder(
          listenable: visit,
          builder: (_, _) => switch (visit.question) {
            final question? => QuestionView(session: visit, question: question),
            null => const LinearProgressIndicator(minHeight: 2),
          },
        ),
      ),
    );
  } finally {
    shown = false;
    leaves?.cancel();
    _answered.remove(visit);
    visit.removeListener(follow);
  }
}

/// Asks what [guest] may do with what [share] is of, and keeps the answer.
Future<void> askRights(
  BuildContext context,
  Sessions sessions,
  Guest guest,
  Share share,
) async {
  final chosen = await showShellDialog<Share>(
    context,
    builder: (_) => _Rights(
      guest: guest,
      share: share,
      what: sharedName(sessions.shelf, share),
    ),
  );
  if (chosen != null && context.mounted) {
    await tryIt(context, () => sessions.shelf.share(chosen));
  }
}

/// The least that lets an app see that a machine is there and open it.
const _least = ['machine.see', 'info'];

/// What an app can be let do with a machine, by Bohío's names.
const _acts = {
  'shell': 'Use a terminal',
  'exec': 'Run commands',
  'fs.read': 'Read files',
  'fs.write': 'Write files',
  'gui.view': 'See the screen',
  'gui.sound': 'Hear its sound',
  'gui.input': 'Use the keyboard and the pointer',
  'gui.clipboard': 'Use the clipboard',
};

enum _How { watch, use, some, none }

_How _howOf(Share share) {
  if (share.denied ?? false) return _How.none;
  return switch (share.rights) {
    ['viewer'] => _How.watch,
    ['operator'] => _How.use,
    _ => _How.some,
  };
}

/// What [share] lets an app do.
String rightsWords(Share share) => switch (_howOf(share)) {
  _How.watch => 'It may watch: see the screen and hear it.',
  _How.use => 'It may use it: terminal, commands, files and the screen.',
  _How.none => 'It is kept from this.',
  _How.some => switch ([
    for (final right in share.rights)
      if (!_least.contains(right)) (_acts[right] ?? right).toLowerCase(),
  ]) {
    [] => 'It may see that it is there.',
    [final act] => 'It may $act.',
    [...final acts, final last] => 'It may ${acts.join(', ')} and $last.',
  },
};

class _Rights extends StatefulWidget {
  const _Rights({required this.guest, required this.share, required this.what});

  final Guest guest;
  final Share share;
  final String what;

  @override
  State<_Rights> createState() => _RightsState();
}

class _RightsState extends State<_Rights> {
  late var _how = _howOf(widget.share);
  late final _some = {
    if (_how == _How.some)
      for (final right in widget.share.rights)
        if (_acts.containsKey(right)) right,
  };

  Share get _chosen => Share(
    id: widget.share.id,
    guest: widget.share.guest,
    record: widget.share.record,
    rights: switch (_how) {
      _How.watch => const ['viewer'],
      _How.use => const ['operator'],
      _How.none => const ['machine.see'],
      _How.some => [
        ..._least,
        for (final act in _acts.keys)
          if (_some.contains(act)) act,
      ],
    },
    denied: _how == _How.none,
  );

  @override
  Widget build(BuildContext context) {
    final look = LookTokens.of(context);
    return ShellDialog(
      title: 'What may ${widget.guest.name} do?',
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: look.padding,
        children: [
          Text(widget.what),
          SegmentedChoice<_How>(
            label: 'What it may do',
            selected: _how,
            onChanged: (how) => setState(() => _how = how),
            options: const [
              SegmentOption(value: _How.watch, label: 'Watch'),
              SegmentOption(value: _How.use, label: 'Use'),
              SegmentOption(value: _How.some, label: 'Choose'),
              SegmentOption(value: _How.none, label: 'Nothing'),
            ],
          ),
          Text(rightsWords(_chosen), style: TextStyle(color: look.muted)),
          if (_how == _How.some)
            for (final MapEntry(:key, :value) in _acts.entries)
              CheckboxListTile(
                controlAffinity: ListTileControlAffinity.leading,
                contentPadding: EdgeInsets.zero,
                dense: true,
                title: Text(value),
                value: _some.contains(key),
                onChanged: (on) => setState(
                  () => on == true ? _some.add(key) : _some.remove(key),
                ),
              ),
          Text(
            'What is nearer goes before what is further out: a folder can be shared but for one connection in it. A machine with Bohío '
            'decides itself what the app may do there.',
            style: TextStyle(color: look.muted),
          ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(_chosen),
          child: const Text('Keep it'),
        ),
      ],
    );
  }
}
