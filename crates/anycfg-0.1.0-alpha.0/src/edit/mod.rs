//! TOML text edited in place: what is set, removed or renamed changes, and every other byte
//! stays.

mod lines;
mod node;
mod written;

use serde::Serialize;
use toml_edit::{
    Array, Decor, DocumentMut, InlineTable, Item, Key, RawString, Table, TableLike, Value,
};

use crate::codec::CodecError;
use crate::convert::escape;
use crate::error::Error;
use crate::formats::{Formats, Options};
use crate::update::FileUpdate;
use node::Node;
use written::{Lifted, Written};

/// The name a registry must know TOML by for [`Formats::edit_file`].
const TOML: &str = "toml";

/// The text of a TOML file, edited in place.
///
/// A path is the names of the tables from the root down, then the key's own, each as it is and
/// never quoted. Comments, order, blank lines, line endings and the way each name and value is
/// spelled stay for everything an edit does not name.
///
/// ```
/// use anycfg::Document;
///
/// let mut document = Document::parse("# mine\n[server]\nport = 80 # old\n")?;
/// document.set(&["server", "port"], &8080)?;
/// document.set(&["server", "host"], "localhost")?;
/// assert_eq!(
///     document.to_text()?,
///     "# mine\n[server]\nport = 8080 # old\nhost = \"localhost\"\n",
/// );
/// # Ok::<(), anycfg::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Document {
    original: String,
    /// The length of what the parser was not given.
    head: usize,
    document: DocumentMut,
    /// What the text must say once written.
    meant: Node,
    /// Whether any line ends in `\r\n`.
    carriage: bool,
    /// How the text writes its names, when the editor's printing would not give it back.
    written: Option<Written>,
    /// Whether the text can be printed as it is.
    faithful: bool,
}

impl Document {
    /// Reads `text`, which may be empty.
    ///
    /// # Errors
    ///
    /// [`Error::Parse`] with the line and column when it is not TOML.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let (head, body) = lines::split_head(text);
        let parsed = toml_edit::Document::parse(body).map_err(|error| {
            let offset = head.len() + error.span().map_or(0, |span| span.start);
            let place = CodecError::at_offset(text.as_bytes(), offset);
            Error::Parse {
                format: TOML.to_owned(),
                line: error.span().and(place.line),
                column: error.span().and(place.column),
                message: Some(error.message().to_owned()),
            }
        })?;
        let mut document = parsed.clone().into_mut();
        let kept = |printed: String| lines::restore(body, &printed) == body;
        let written = (!kept(document.to_string())).then(|| Written::mark(&parsed, &mut document));
        let faithful = written
            .as_ref()
            .is_none_or(|written| kept(written.print(&document)));
        Ok(Self {
            head: head.len(),
            meant: Node::read_table(document.as_table()),
            carriage: text.contains("\r\n"),
            original: text.to_owned(),
            document,
            written,
            faithful,
        })
    }

    /// Makes the value at `path` be `value`: a table holds exactly the keys given, and a key that
    /// already has its value keeps its text. Tables on the way are made. An absent `Option` in a
    /// table is a key the table does not have.
    ///
    /// # Errors
    ///
    /// [`Error::NotATable`] when a name on the way is a value; [`Error::Serialize`] when `value`
    /// holds what TOML cannot: a null, bytes, an integer beyond 64 bits, a key that is not text.
    /// The document is then as it was.
    pub fn set<T: Serialize + ?Sized>(&mut self, path: &[&str], value: &T) -> Result<(), Error> {
        self.put(path, Node::of(value)?, true)
    }

    /// Sets the keys of `table` in the table at `path`, made when there is none, and in the tables
    /// inside it; every other key stays.
    ///
    /// # Errors
    ///
    /// As [`Document::set`], and [`Error::Serialize`] when `table` is not a table.
    pub fn merge<T: Serialize + ?Sized>(&mut self, path: &[&str], table: &T) -> Result<(), Error> {
        self.put(path, Node::of(table)?, false)
    }

    fn put(&mut self, path: &[&str], node: Node, drop_others: bool) -> Result<(), Error> {
        if node.entries().is_none() && (path.is_empty() || !drop_others) {
            return Err(Error::Serialize {
                format: TOML.to_owned(),
                message: Some("the value is not a table".to_owned()),
            });
        }
        let had_keys = has_keys(self.document.as_table());
        let apart = self.lift();
        let done = self.write(path, node, drop_others);
        let loose = self.put_back(apart);
        done?;
        self.keep_loose(loose);
        self.settle_opening(had_keys);
        Ok(())
    }

    /// [`Document::put`] without what keeps the comments and the opening where they are.
    fn write(&mut self, path: &[&str], node: Node, drop_others: bool) -> Result<(), Error> {
        let mut edit = Edit::of(&self.document, self.carriage, drop_others);
        if let Some(written) = &self.written {
            // Past the headers taken out too, whose spelling a new one must not be given.
            edit.next = edit.next.max(written.next_position());
        }
        match path.split_last() {
            None => edit.table(self.document.as_table_mut(), &node, None),
            Some((last, parents)) => {
                let (at, position) = walk(self.document.as_table_mut(), parents, true)?
                    .ok_or_else(|| not_a_table(parents))?;
                edit.key(at, last, &node, position);
                place_first(self.document.as_table_mut(), parents);
            }
        }
        if drop_others {
            self.meant.set(path, node);
        } else {
            self.meant.merge(path, node);
        }
        self.keep_loose(edit.loose);
        Ok(())
    }

    /// Takes out the key or the whole table at `path`, with its own comment, and says whether it
    /// was there. A comment above it with a blank line between them stays.
    ///
    /// # Errors
    ///
    /// [`Error::NotATable`] when a name on the way is a value.
    pub fn remove(&mut self, path: &[&str]) -> Result<bool, Error> {
        let apart = self.lift();
        let taken = self.take(path);
        let loose = self.put_back(apart);
        self.keep_loose(loose);
        taken
    }

    /// [`Document::remove`] without what keeps the comments where they are.
    fn take(&mut self, path: &[&str]) -> Result<bool, Error> {
        let Some((last, parents)) = path.split_last() else {
            return Ok(false);
        };
        let Some((at, position)) = walk(self.document.as_table_mut(), parents, false)? else {
            return Ok(false);
        };
        if !at.contains_key(last) {
            return Ok(false);
        }
        let loose = take_out(at, last, position);
        self.meant.remove(path);
        // A table the file has no header for is there only while something is in it.
        for depth in (1..path.len()).rev() {
            let Some((last, parents)) = path[..depth].split_last() else {
                break;
            };
            let Some((at, _)) = walk(self.document.as_table_mut(), parents, false)? else {
                break;
            };
            let unsaid =
                |table: &Table| table.is_empty() && (table.is_implicit() || table.is_dotted());
            if !at.get(last).and_then(Item::as_table).is_some_and(unsaid) {
                break;
            }
            at.remove(last);
            self.meant.remove(&path[..depth]);
        }
        self.keep_loose(loose.into_iter().collect());
        Ok(true)
    }

    /// Gives the key or table at `path` the name `name` in the same table, and says whether it was
    /// there. Every other byte of the text stays: its place among its neighbours, comments,
    /// spacing and sub-tables. Renaming to the same name changes nothing and returns `Ok(true)`.
    ///
    /// ```
    /// use anycfg::Document;
    ///
    /// let mut document = Document::parse("[old]\nport = 80 # keep\n[old.tls]\non = true\n")?;
    /// assert!(document.rename(&["old"], "server")?);
    /// assert_eq!(
    ///     document.to_text()?,
    ///     "[server]\nport = 80 # keep\n[server.tls]\non = true\n",
    /// );
    /// # Ok::<(), anycfg::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotATable`] when a name on the way is a value; [`Error::AlreadyExists`] when the
    /// table already has `name`. The document is then as it was.
    pub fn rename(&mut self, path: &[&str], name: &str) -> Result<bool, Error> {
        let Some((last, parents)) = path.split_last() else {
            return Ok(false);
        };
        let Some(at) = walk_holding(self.document.as_table_mut(), parents)? else {
            return Ok(false);
        };
        if !at.contains_key(last) {
            return Ok(false);
        }
        if *last == name {
            return Ok(true);
        }
        if at.contains_key(name) {
            return Err(already_exists(parents, name));
        }
        at.rename(last, name);
        self.meant.rename(path, name);
        Ok(true)
    }

    /// The text, once it is read again and says what was meant.
    ///
    /// # Errors
    ///
    /// [`Error::EditMismatch`] when it would say something else, or when the text that was read
    /// cannot be printed as it was: nothing should then be written. No valid TOML is known to be
    /// such; a dotted key reaching into an array of tables from another header is.
    pub fn to_text(&self) -> Result<String, Error> {
        let (head, body) = self.original.split_at(self.head);
        let mut head = head.to_owned();
        let edited = match &self.written {
            None => self.document.to_string(),
            // Refused rather than rearranged.
            Some(_) if !self.faithful => return Err(Error::EditMismatch),
            Some(written) => written.print(&self.document),
        };
        if !edited.is_empty() && head.trim_start_matches('\u{feff}').starts_with('#') {
            // A `#!` line that was the whole file has no ending yet.
            if !head.ends_with('\n') {
                head.push('\n');
            }
        }
        let text = head + &lines::restore(body, &edited);
        match Self::parse(&text) {
            Ok(read) if read.meant == self.meant => Ok(text),
            _ => Err(Error::EditMismatch),
        }
    }

    /// In a text printed here, a comment standing apart is left where it is by an edit that takes
    /// out what is under it: the editor would move it within its table of dotted keys, past what
    /// stood between.
    fn lift(&mut self) -> Option<Lifted> {
        self.written
            .is_some()
            .then(|| written::lift(&mut self.document))
    }

    fn put_back(&mut self, lifted: Option<Lifted>) -> Vec<Loose> {
        lifted.map_or_else(Vec::new, |lifted| {
            written::put_back(&mut self.document, lifted)
        })
    }

    /// Puts each comment whose neighbour went before the table that now follows, or at the end.
    fn keep_loose(&mut self, loose: Vec<Loose>) {
        for Loose { after, comment } in loose {
            let next = positions(self.document.as_table())
                .into_iter()
                .filter(|position| after.is_none_or(|after| *position > after))
                .min();
            let follows = next.and_then(|at| table_at(self.document.as_table_mut(), at));
            if let Some(table) = follows {
                let joined = join(&comment, prefix_of(table.decor()));
                table.decor_mut().set_prefix(joined);
            } else {
                let joined = join(&comment, raw(self.document.trailing()));
                self.document.set_trailing(joined);
            }
        }
    }

    /// Keeps what opens the file at its start when a first key or a first table is made, which the
    /// editor would write above it.
    fn settle_opening(&mut self, had_keys: bool) {
        let first = positions(self.document.as_table()).into_iter().min();
        let first_key = (!had_keys)
            .then(|| first_key(self.document.as_table()))
            .flatten();
        let Some(key) = first_key else {
            // The text of a file that had nothing else is a comment.
            let comment = with_ending(raw(self.document.trailing()));
            let made = positions(self.document.as_table()).len() == 1;
            if made
                && !had_keys
                && !comment.trim().is_empty()
                && self.original[self.head..].trim() == comment.trim()
                && let Some(table) = first.and_then(|at| table_at(self.document.as_table_mut(), at))
            {
                table.decor_mut().set_prefix(format!("{comment}\n"));
                self.document.set_trailing("");
            }
            return;
        };
        let opening = match first.and_then(|at| table_at(self.document.as_table_mut(), at)) {
            Some(table) => {
                let prefix = prefix_of(table.decor()).to_owned();
                let (opening, rest) = split_comment(&prefix);
                let blank = if rest.starts_with('\n') { "" } else { "\n" };
                table.decor_mut().set_prefix(format!("{blank}{rest}"));
                opening.to_owned()
            }
            None => {
                let comment = with_ending(raw(self.document.trailing()));
                self.document.set_trailing("");
                comment
            }
        };
        if !opening.is_empty()
            && let Some(mut key) = self.document.as_table_mut().key_mut(&key)
        {
            key.leaf_decor_mut().set_prefix(opening);
        }
    }
}

impl<V> Formats<V> {
    /// Edits the TOML file `update` names in place, as [`FileUpdate::run`] does: under its lock,
    /// checked by [`Document::to_text`], and replaced in one step. A file that is not there is
    /// made; an edit that changes nothing writes nothing.
    ///
    /// The file's format is told as in [`Formats::load`], an empty one's by its default. A file in
    /// another format has no edit in place: the caller may write it whole through
    /// [`FileUpdate::run`].
    ///
    /// # Errors
    ///
    /// What `edit` returns; [`Error::NotEditable`] for another format;
    /// [`Error::UnsupportedFormat`] when no registered format answers to `toml`; what
    /// [`FileUpdate::run`], [`Document::parse`] and [`Document::to_text`] return, in
    /// [`Error::File`] with the path. The file is then as it was.
    pub fn edit_file<T, E: From<Error>>(
        &self,
        update: &FileUpdate,
        options: Options<'_>,
        edit: impl FnOnce(&mut Document) -> Result<T, E>,
    ) -> Result<T, E> {
        let path = update.path();
        let failed = |cause: Error| {
            E::from(Error::File {
                path: path.to_owned(),
                cause: Box::new(cause),
            })
        };
        let name = path.to_string_lossy();
        let options = Options {
            name: options.name.or(Some(&name)),
            ..options
        };
        update.run(|bytes| {
            if bytes.len() > options.max_bytes {
                return Err(failed(Error::TooLarge {
                    limit: options.max_bytes,
                }));
            }
            let format = self.detect(bytes, options).map_err(failed)?.format;
            if format != self.canonical(TOML).map_err(failed)? {
                return Err(failed(Error::NotEditable {
                    format: format.to_owned(),
                }));
            }
            let text = core::str::from_utf8(bytes).map_err(|error| {
                failed(Error::InvalidUtf8 {
                    offset: error.valid_up_to(),
                })
            })?;
            let mut document = Document::parse(text).map_err(failed)?;
            let answer = edit(&mut document)?;
            *bytes = document.to_text().map_err(failed)?.into_bytes();
            Ok(answer)
        })
    }
}

/// A comment left when what stood under it went, and the position of the table it was in.
struct Loose {
    after: Option<isize>,
    comment: String,
}

/// One edit's settings and what it leaves behind.
struct Edit {
    /// Where the next table made goes: after every table the file has.
    next: isize,
    carriage: bool,
    drop_others: bool,
    loose: Vec<Loose>,
}

impl Edit {
    fn of(document: &DocumentMut, carriage: bool, drop_others: bool) -> Self {
        let last = positions(document.as_table()).into_iter().max();
        Self {
            next: last.map_or(0, |last| last + 1),
            carriage,
            drop_others,
            loose: Vec::new(),
        }
    }

    fn table(&mut self, held: &mut dyn TableLike, node: &Node, position: Option<isize>) {
        let entries = node.entries().unwrap_or_default();
        if self.drop_others {
            let gone: Vec<String> = held
                .iter()
                .map(|(key, _)| key.to_owned())
                .filter(|key| !entries.iter().any(|(name, _)| name == key))
                .collect();
            for key in gone {
                self.loose.extend(take_out(held, &key, position));
            }
        }
        for (key, value) in entries {
            self.key(held, key, value, position);
        }
    }

    fn key(&mut self, at: &mut dyn TableLike, key: &str, node: &Node, position: Option<isize>) {
        match at.get_mut(key) {
            Some(item) if item.is_table_like() && node.entries().is_some() => {
                let position = own_position(item).or(position);
                if let Some(held) = item.as_table_like_mut() {
                    self.table(held, node, position);
                }
                // With nothing left in it, only a header says the table is there.
                if let Item::Table(table) = item
                    && table.is_empty()
                    && (table.is_implicit() || table.is_dotted())
                {
                    table.set_implicit(false);
                    table.set_dotted(false);
                    table.set_position(Some(self.next));
                    self.next += 1;
                }
            }
            Some(item) if Node::read(item).as_ref() == Some(node) => {}
            Some(item) => {
                let mut next = self.item(node);
                // The comment and the spacing of the value stay with the one in its place.
                if let (Item::Value(old), Item::Value(new)) = (&*item, &mut next) {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = next;
            }
            None => {
                let item = self.item(node);
                at.insert(key, item);
            }
        }
    }

    fn item(&mut self, node: &Node) -> Item {
        let Some(entries) = node.entries() else {
            return Item::Value(self.value(node));
        };
        let mut made = Table::new();
        // A table that holds only tables has no header of its own.
        if !entries.is_empty() && entries.iter().all(|(_, value)| value.entries().is_some()) {
            made.set_implicit(true);
        } else {
            made.set_position(Some(self.next));
            self.next += 1;
        }
        for (key, value) in entries {
            let item = self.item(value);
            made.insert(key, item);
        }
        Item::Table(made)
    }

    fn value(&self, node: &Node) -> Value {
        match node {
            // Over several lines it would take the file's `\r\n` into the text.
            Node::Text(text) if self.carriage && text.contains('\n') => on_one_line(text),
            Node::Text(text) => Value::from(text.as_str()),
            Node::Date(date) => date.parse().unwrap_or_else(|_| Value::from(date.as_str())),
            Node::Integer(number) => Value::from(*number),
            Node::Float(number) => Value::from(*number),
            Node::Boolean(flag) => Value::from(*flag),
            Node::List(items) => {
                Value::Array(items.iter().map(|item| self.value(item)).collect::<Array>())
            }
            Node::Table(entries) => {
                let mut inline = InlineTable::new();
                for (key, value) in entries {
                    inline.insert(key, self.value(value));
                }
                Value::InlineTable(inline)
            }
        }
    }
}

/// `text` as a basic string with its line breaks escaped.
fn on_one_line(text: &str) -> Value {
    let mut written = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            other if other.is_control() => {
                written.push_str(&format!("\\u{:04X}", u32::from(other)));
            }
            other => written.push(other),
        }
    }
    written.push('"');
    written.parse().unwrap_or_else(|_| Value::from(text))
}

fn dotted_path<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    parts.into_iter().map(escape).collect::<Vec<_>>().join(".")
}

fn not_a_table(path: &[&str]) -> Error {
    Error::NotATable {
        path: dotted_path(path.iter().copied()),
    }
}

fn already_exists(parents: &[&str], name: &str) -> Error {
    Error::AlreadyExists {
        path: dotted_path(parents.iter().copied().chain([name])),
    }
}

enum Holding<'a> {
    Table(&'a mut Table),
    Inline(&'a mut InlineTable),
}

impl Holding<'_> {
    fn contains_key(&self, key: &str) -> bool {
        match self {
            Self::Table(table) => table.contains_key(key),
            Self::Inline(table) => table.contains_key(key),
        }
    }

    fn rename(self, old: &str, new: &str) {
        match self {
            Self::Table(table) => rename_in_table(table, old, new),
            Self::Inline(table) => rename_in_inline(table, old, new),
        }
    }
}

fn walk_holding<'a>(root: &'a mut Table, path: &[&str]) -> Result<Option<Holding<'a>>, Error> {
    let mut at = Holding::Table(root);
    for (index, key) in path.iter().enumerate() {
        let item = match at {
            Holding::Table(table) => table.get_mut(key),
            Holding::Inline(table) => match table.get_mut(key) {
                Some(Value::InlineTable(inner)) => {
                    at = Holding::Inline(inner);
                    continue;
                }
                Some(_) => return Err(not_a_table(&path[..=index])),
                None => return Ok(None),
            },
        };
        let Some(item) = item else {
            return Ok(None);
        };
        at = match item {
            Item::Table(table) => Holding::Table(table),
            Item::Value(Value::InlineTable(table)) => Holding::Inline(table),
            _ => return Err(not_a_table(&path[..=index])),
        };
    }
    Ok(Some(at))
}

fn renamed_key(old: &Key, name: &str) -> Key {
    Key::new(name)
        .with_leaf_decor(old.leaf_decor().clone())
        .with_dotted_decor(old.dotted_decor().clone())
}

/// Replaces `old` with `new` without changing the order or formatting of the entries around it.
fn rename_in_table(table: &mut Table, old: &str, new: &str) {
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let Some(at) = keys.iter().position(|key| key == old) else {
        return;
    };
    let mut tail = Vec::with_capacity(keys.len() - at);
    for key in &keys[at..] {
        if let Some(entry) = table.remove_entry(key) {
            tail.push(entry);
        }
    }
    for (index, (key, item)) in tail.into_iter().enumerate() {
        let key = if index == 0 {
            renamed_key(&key, new)
        } else {
            key
        };
        table.insert_formatted(&key, item);
    }
}

/// Replaces `old` with `new` in an inline table without changing order or surrounding formatting.
fn rename_in_inline(table: &mut InlineTable, old: &str, new: &str) {
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let Some(at) = keys.iter().position(|key| key == old) else {
        return;
    };
    let mut tail = Vec::with_capacity(keys.len() - at);
    for key in &keys[at..] {
        if let Some(entry) = table.remove_entry(key) {
            tail.push(entry);
        }
    }
    for (index, (key, value)) in tail.into_iter().enumerate() {
        let key = if index == 0 {
            renamed_key(&key, new)
        } else {
            key
        };
        table.insert_formatted(&key, value);
    }
}

/// The table at `path` and the position of the header it is under; made, with no header of its
/// own, when `make` is set, and none otherwise.
#[allow(clippy::type_complexity)]
fn walk<'a>(
    root: &'a mut Table,
    path: &[&str],
    make: bool,
) -> Result<Option<(&'a mut dyn TableLike, Option<isize>)>, Error> {
    let mut at: &mut dyn TableLike = root;
    let mut position = None;
    for (index, key) in path.iter().enumerate() {
        if !at.contains_key(key) {
            if !make {
                return Ok(None);
            }
            let mut table = Table::new();
            table.set_implicit(true);
            at.insert(key, Item::Table(table));
        }
        let item = at
            .get_mut(key)
            .ok_or_else(|| not_a_table(&path[..=index]))?;
        position = own_position(item).or(position);
        at = item
            .as_table_like_mut()
            .ok_or_else(|| not_a_table(&path[..=index]))?;
    }
    Ok(Some((at, position)))
}

fn own_position(item: &Item) -> Option<isize> {
    item.as_table().and_then(Table::position)
}

/// Whether a table shows a header, and so has a place among the others.
fn has_header(table: &Table) -> bool {
    !table.is_dotted() && (!table.is_implicit() || has_keys(table))
}

/// Gives the table at `path` a place when it is the only one with a header, as one made on the way
/// to a key has none, and what opens the file is kept above the first table by its place.
fn place_first(root: &mut Table, path: &[&str]) {
    if !positions(root).is_empty() {
        return;
    }
    let mut table = root;
    for name in path {
        let Some(inner) = table.get_mut(name).and_then(Item::as_table_mut) else {
            return;
        };
        table = inner;
    }
    if !path.is_empty() && has_header(table) {
        table.set_position(Some(0));
    }
}

fn has_keys(table: &Table) -> bool {
    first_key(table).is_some()
}

fn first_key(table: &Table) -> Option<String> {
    table
        .iter()
        .find(|(_, item)| item.is_value())
        .map(|(key, _)| key.to_owned())
}

/// The positions of every table with a header inside `table`.
fn positions(table: &Table) -> Vec<isize> {
    let mut found = Vec::new();
    for (_, item) in table.iter() {
        match item {
            Item::Table(table) => {
                found.extend(table.position().filter(|_| has_header(table)));
                found.extend(positions(table));
            }
            Item::ArrayOfTables(tables) => {
                for table in tables.iter() {
                    found.extend(table.position());
                    found.extend(positions(table));
                }
            }
            _ => {}
        }
    }
    found
}

fn table_at(table: &mut Table, position: isize) -> Option<&mut Table> {
    for (_, item) in table.iter_mut() {
        let tables: Vec<&mut Table> = match item {
            Item::Table(table) => vec![table],
            Item::ArrayOfTables(tables) => tables.iter_mut().collect(),
            _ => continue,
        };
        for table in tables {
            if table.position() == Some(position) && !table.is_dotted() {
                return Some(table);
            }
            if let Some(found) = table_at(table, position) {
                return Some(found);
            }
        }
    }
    None
}

/// Takes `key` out of `at`, and gives back the comment above it that is not its own when nothing
/// in `at` follows to hold it.
fn take_out(at: &mut dyn TableLike, key: &str, position: Option<isize>) -> Option<Loose> {
    let item = at.get(key)?;
    if item.is_value() {
        let prefix = at
            .key(key)
            .map(|name| prefix_of(name.leaf_decor()).to_owned())?;
        let comment = split_comment(&prefix).0.to_owned();
        let next = at
            .iter()
            .skip_while(|(name, _)| *name != key)
            .skip(1)
            .find(|(_, item)| item.is_value())
            .map(|(name, _)| name.to_owned());
        at.remove(key);
        if comment.is_empty() {
            return None;
        }
        if let Some(mut name) = next.and_then(|next| at.key_mut(&next)) {
            let joined = join(&comment, prefix_of(name.leaf_decor()));
            name.leaf_decor_mut().set_prefix(joined);
            return None;
        }
        return Some(Loose {
            after: position,
            comment,
        });
    }
    let mut taken = at.remove(key)?;
    let mut holder = Table::new();
    let first = match &mut taken {
        Item::Table(table) if has_header(table) => table.position(),
        Item::Table(table) => positions(table).into_iter().min(),
        Item::ArrayOfTables(tables) => tables.iter().filter_map(Table::position).min(),
        _ => None,
    };
    holder.insert(key, taken);
    let comment = split_comment(prefix_of(table_at(&mut holder, first?)?.decor()))
        .0
        .to_owned();
    (!comment.is_empty()).then_some(Loose {
        after: first,
        comment,
    })
}

fn raw(text: &RawString) -> &str {
    text.as_str().unwrap_or_default()
}

fn prefix_of(decor: &Decor) -> &str {
    decor.prefix().map(raw).unwrap_or_default()
}

fn with_ending(text: &str) -> String {
    let mut text = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// What stands above a key or a header, split after the last blank line that has a comment before
/// it: the first part is about the file or a group, the second about the key or the table.
fn split_comment(prefix: &str) -> (&str, &str) {
    let (mut at, mut end, mut commented) = (0, 0, false);
    for line in prefix.split_inclusive('\n') {
        at += line.len();
        if line.trim_start().starts_with('#') {
            commented = true;
        } else if commented && line.ends_with('\n') && line.trim().is_empty() {
            end = at;
        }
    }
    prefix.split_at(end)
}

/// `comment`, which ends in a blank line, above what `below` already has.
fn join(comment: &str, below: &str) -> String {
    let comment = if below.starts_with('\n') {
        comment.strip_suffix('\n').unwrap_or(comment)
    } else {
        comment
    };
    format!("{comment}{below}")
}
