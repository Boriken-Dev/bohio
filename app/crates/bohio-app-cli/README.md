# bohio-app-cli

The Bohío app without a window: what is kept, a terminal on a machine in this console, the gateway that lets other apps in,
on a computer with no screen too, and the app in a browser. It uses the same core and the same files as the app.

## Commands

```
bohio-app-cli list [--tag T]... [--folder NAME-OR-ID] [--resolve] [--format text|json]
bohio-app-cli connect NAME-OR-ADDRESS [--id ID] [--escape ctrl-X|none] [--terminal | --gui]
bohio-app-cli find [SOURCE] [--format text|json]
bohio-app-cli add ADDRESS [--name N] [--in FOLDER-OR-HOST]
bohio-app-cli rename NAME NEW
bohio-app-cli move NAME [--in FOLDER-OR-HOST]
bohio-app-cli remove NAME [--yes]
bohio-app-cli profiles [--for NAME-OR-ID] [--format text|json]
bohio-app-cli protocols [--format text|json]
bohio-app-cli schema SCHEME
bohio-app-cli serve [--at ENDPOINT]...
bohio-app-cli web [--port N]
bohio-app-cli guests [list | allow ID --name NAME [--folder NAME-OR-ID]... | remove ID]
bohio-app-cli trusted [list | forget MACHINE]
bohio-app-cli about
bohio-app-cli licences
```

`--config FILE` names the `bohio-app.cfg` to read, for every command.

- `list` shows the kept connections: name, folder, tags, address, and whether a password is kept. `--resolve` adds what
  each will really use and which record says so. A password is never read or shown.
- `find` looks once for what announces itself on the local network, or with the kept source named. What it has to ask is
  asked as `connect` asks.
- `add` keeps a connection to an address; one with a password in it is not taken. `rename`, `move` and `remove` take a
  name or an id. `move` without `--in` moves to the top. `remove` asks at the terminal, and needs `--yes` where there is
  none; what is in a folder moves out of it, and a host's connections are removed with it.
- `profiles` shows the kept profiles, the highest priority first, with what each applies to and gives, and marks one that
  applies to no kept connection. `--for` shows those that give something to that connection, and what.
- `protocols` says what this program opens by itself: the scheme, whether it shows a screen, a terminal or either, the usual
  port, and whether all of it crosses in the clear.
- `schema` writes the settings of one protocol as a JSON Schema, without the secrets and without what the address says.
- `connect` takes a kept connection's name first, else an address as the app takes it (`host:7600`,
  `ssh://ana@host`, `serial://COM3`). Several of one name are listed with their ids; `--id` picks one.
  - A machine that shows a screen opens in the app, which has to be beside this program or on the search path. A kept
    connection is told to it by its id. `--gui` opens anything there; `--terminal` opens a terminal here, where the
    machine has one.
  - `Ctrl-]` then `.` ends the session, `z` suspends this program (not on Windows), `s` says how many bytes went each way and
    for how long, `q` or `Ctrl-]` again sends `Ctrl-]`, and `?` lists these. `--escape` changes the key, and
    `escape = "ctrl-a"` (or `"none"`) in `bohio-app.cfg` changes it for good.
  - With input or output that is no terminal, `--terminal` is needed; the bytes then pass through untouched, and the
    session ends when the program on the other side does.
- What only a person can answer (whether to trust a machine, a user name, a password, keeping it in a vault) is asked on
  the terminal's own device, also when input is piped. With no terminal it is declined, and the error says what was
  asked.
- `serve` listens where `--at` says, else where the app was told to share. It prints where it listens and its id, and
  logs who came, what they opened and how it ended. Nothing is asked of anybody: what a kept secret or an open vault
  answers goes on, and all else is declined.
- `web` serves the app's page to a browser of this computer, on port 8390 of 127.0.0.1, or on `--port` (0 for a free one).
  It prints one address, `http://127.0.0.1:PORT/#KEY`, and runs until Ctrl-C or SIGTERM, which end every session. The key is
  made at each start: whoever has the address uses the app as you do. The page's files are those of the folder `web` beside
  this program. A page's sessions end when it goes, and several pages do not see each other's.
- `guests` lets apps in and shares folders with them, with the records the app's Sharing page uses. Nothing lets
  anybody in by itself: an app that comes unknown is logged with its id and the command that lets it in.

## Exit status

| Status | Meaning |
|--------|---------|
| 0 | done |
| 1 | failed |
| 2 | wrong use, or a name nothing has |
| 130 | interrupted, or given up at a question |

`connect` exits with the far program's own status when it says one from 0 to 255.

Results are on standard output, all else on standard error.

## Environment

| Variable | Meaning |
|----------|---------|
| `BOHIO_APP_HOME` | the folder of the files, in place of the app's usual one |
| `BOHIO_APP_CONFIG` | as `--config` |
| `BOHIO_APP_LOG` | how much is logged: `off`, `error`, `warn`, `info`, `debug`, `trace` (default `info` for `serve`, else `error`) |

## Where the files are

The folder is the app's own:

- Linux: `$XDG_DATA_HOME/dev.boriken.bohio`, else `~/.local/share/dev.boriken.bohio`
- Windows: `%APPDATA%\Boriken Dev\Bohio`
- or the folder `BOHIO_APP_HOME` names, which also has its own `bohio-app.cfg`

In it: `collection.sqlite3` (what is kept, unless `bohio-app.cfg` names another place), `client.key` (the key this program
proves itself with) and `machines` (the keys of machines it serves). Keep the folder the user's alone. A command that
only reads makes none of it.

## A systemd user unit

For a computer where nobody signs in to a screen. Save it as `~/.config/systemd/user/bohio-app.service`, then
`systemctl --user enable --now bohio-app`, and `loginctl enable-linger` for it to run while you are signed out.

```ini
[Unit]
Description=Gateway of the Bohío app
After=network-online.target

[Service]
ExecStart=%h/.local/bin/bohio-app-cli serve --at tcp://127.0.0.1:7630
Restart=on-failure

[Install]
WantedBy=default.target
```

`journalctl --user -u bohio-app` shows who came. To let an app in:

```
bohio-app-cli guests allow THE-ID-IT-SHOWS --name "My laptop" --folder Servers
```

`--at tcp://127.0.0.1:7630` is reached from this computer only; to be reached from others, give the address of the
interface that should listen.
