# Editing a file in place

A program that saves a setting should not cost a person their comments. With the `edit` feature, a TOML file is edited in place: the key or table that is named changes, and every other byte stays, comments, order, spelling and line endings included.

```bash
cargo add anycfg --features edit --git https://github.com/jose-pr/anycfg-rs
```

## Edit a text

~~~rust
use anycfg::Document;

# fn main() -> Result<(), anycfg::Error> {
let mut document = Document::parse("# mine\n[server]\nport = 80 # old\n")?;
document.set(&["server", "port"], &8080)?;
document.set(&["server", "host"], "localhost")?;
document.rename(&["server"], "http")?;
document.remove(&["cache"])?;
assert_eq!(
    document.to_text()?,
    "# mine\n[http]\nport = 8080 # old\nhost = \"localhost\"\n",
);
# Ok(())
# }
~~~

| Edit | What it does |
| --- | --- |
| `set` | The value at the path is the one given. A table then holds exactly the keys given |
| `merge` | The keys given are set in the table at the path; every other key stays |
| `remove` | The key or the whole table goes, with the comment directly above it |
| `rename` | The key or table takes a new name in the same table; its place, comments and sub-tables stay |

A value is anything that implements `Serialize`. An absent `Option` is a key the table does not have; a null, bytes, and an integer beyond 64 bits are refused, and the document is then as it was.

A new key goes after the last key of its table. The dotted keys of one table need not be together: `a.x`, `b`, `a.y` stay in that order, each under the name it was written with.

`to_text` reads its own result again and compares it with what the edits meant. A text that would say something else is `Error::EditMismatch` and is not given out. So is a text that could not be printed back as it was read, rather than one with its lines moved. The one such text known is not valid TOML, though the parser takes it: a dotted key that reaches into an array of tables from another header, as `l.d.e = 1` under `[x]` does after `[[x.l]]`.

## Edit a file

~~~rust
use anycfg::{Document, Error, FileUpdate, Formats, Options};

# fn example<V>(formats: &Formats<V>, path: &std::path::Path) -> Result<(), Error> {
formats.edit_file(&FileUpdate::new(path), Options::new(), |document| {
    document.set(&["server", "port"], &8080)
})?;
# Ok(())
# }
~~~

This reads the file, edits, checks and replaces it under a lock where the file system supports one. The registry must know TOML by the name or extension `toml`. A file that is not there is made, and an edit that changes nothing writes nothing.

A file in another format is `Error::NotEditable`, which names the format. A program may then write it whole, which loses its comments and layout, or tell the person: `FileUpdate::run` gives the bytes of a file in any format under the same lock, and needs no feature.

~~~rust
use anycfg::{Error, FileUpdate, Formats, Options};

# fn example<V>(formats: &Formats<V>, path: &std::path::Path, change: impl FnOnce(&mut V)) -> Result<(), Error> {
FileUpdate::new(path).run(|bytes| {
    let options = Options::new().name("app.yaml");
    let mut value = formats.from_slice(bytes, options)?;
    change(&mut value);
    *bytes = formats.to_vec(&value, "yaml")?;
    Ok(())
})
# }
~~~

## The lock

The lock is the operating system's, on an empty file beside the changed one: `.app.cfg.lock` for `app.cfg`. The empty file stays there. A program that ends, however it ends, lets the lock go.

On file systems without lock support, updates proceed unlocked and two programs changing the file at once may lose one change.

- A change waits 10 seconds for another one, then is `Error::Locked`. `FileUpdate::wait` sets another time.
- `FileUpdate::without_lock` lets callers use a lock of their own.
- `FileUpdate::private` makes a file that is not there for its owner alone (mode `0600`). Use it for settings that may hold a secret. A file that is there keeps its permissions. On Windows a new file takes those of its folder either way.
- An editor or a program that does not take the lock is not held back by it.

## The replacement

The new text is written beside the file and renamed into place, so a reader sees the old file or the new one. A symbolic link stays a link, and the file it names is replaced. The file keeps its permissions, and its owner where the system allows it.
