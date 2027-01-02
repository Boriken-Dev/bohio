# Git over a link

Git can push to, clone from and fetch from a host over a Bohío link, with no `sshd` and no public server between: two machines share
their work with the keys, pairing and grants Bohío already has. Each side uses its own git.

The protocol is `bohio-git/1` ([the protocol](protocol.md#git-repositories)) and the permission is `git`.

## On the host

Install git where the account of `bohio serve` finds it on its `PATH`, and name the folders a peer may use:

```sh
bohio peer approve PEER --add --git-write /srv/git
bohio peer approve PEER --add --git-read /srv/mirrors
```

which is this in `bohio.cfg`:

```toml
[peer."sha256:...".git]
read = ["/srv/mirrors"]
write = ["/srv/git"]
```

The peer fetches from the repositories below `read`, and fetches from and pushes to those below `write`. Nothing has to be made first: a
push to a path below `write` that holds nothing makes an empty bare repository there. The peer can start no program with it and reaches no
other file. [Security](security.md) says what the hooks of a repository mean.

Git refuses a repository that belongs to another account than the one it runs as (`safe.directory`): the folders are best owned by the
account of `bohio serve`.

## From git

`git-remote-bohio` comes with `bohio`; with both in one folder of the `PATH`, git knows the addresses `bohio::HOST/PATH`. Nothing goes into
git's own configuration.

```sh
git remote add box bohio::box/site.git
git push box main
git clone bohio::box/site.git
```

`HOST` is one of these:

| Address | The host |
| --- | --- |
| `bohio::box/site.git` | `[remote.box]` of `bohio.cfg`, with its `jump` and everything else it says |
| `bohio::tcp://203.0.113.5:7620/site.git` | the endpoint, `tcp`, `pipe`, `ws`, `wss` or `webtransport`; it must prove a key that this side paired with |
| `bohio::sha256:.../site.git` | the peer with that id, over the link this machine's running node holds to it, whichever side made the link |
| `bohio::box,lab/site.git` | the machine `lab` that `box` leads to, whatever names `box`; `%2C` and `%2F` stand for a comma and a slash in its id |

`PATH` is below a folder of the host's grant, `write` before `read`. A whole path needs its own slash (`bohio::box//srv/git/site.git`) or its
drive (`bohio::box/C:/git/site.git`).

The configuration is found as for any other command: the system's and the user's file, or the one in `BOHIO_CONFIG`.

### Over a link a program holds

A program that embeds a node and serves its [control endpoint](embedding.md#a-local-control-endpoint) lends its links the same way. Start git
with `BOHIO_CONFIG` naming a file with the program's `[service] data_dir` and, when it has its own, `[control] endpoint`, and use the
address with the peer's id.

## A meeting place for two machines

Neither machine needs to be reached by the other: both push to and fetch from a folder on a third one that both are paired with.

```sh
# on the third machine
bohio peer approve FIRST --add --git-write /srv/meet
bohio peer approve SECOND --add --git-write /srv/meet

# on the first
git push bohio::third/project.git HEAD:refs/heads/first

# on the second
git fetch bohio::third/project.git first
```

Both may rewrite each other's branches there, as in any repository two people push to.

## From a program

`bohio remote HOST git upload-pack|receive-pack PATH` carries one fetch or push between standard input and output and the host's git, for a
program that speaks git's pack protocol itself. In Rust it is `bohio_client::git::open`.
