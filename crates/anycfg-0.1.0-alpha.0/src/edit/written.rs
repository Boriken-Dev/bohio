//! The printing the editor cannot do. It keeps one place and one spelling for a name that dotted
//! keys or headers share, so a text that has such a name in two places, or spelled two ways, is
//! printed here: every `key = value` where it was, under the names it was written with.

use alloc::borrow::Cow;
use std::collections::{HashMap, HashSet};

use toml_edit::{
    Array, Decor, Document, DocumentMut, InlineTable, Item, Key, KeyMut, RawString, Table, Value,
};

use super::{Loose, join, positions, split_comment};

/// Starts the number a key of the text is marked with, kept where a `key = value` prints
/// nothing: after the last of its names. No TOML text holds a NUL, so no file's spacing is one.
const MARK: char = '\0';

/// The names of a text as it wrote them.
#[derive(Clone, Debug, Default)]
pub(super) struct Written {
    /// The names before each `=`, by where the last one starts, which is also their order.
    keys: HashMap<usize, Vec<Key>>,
    /// Each header, by its table's position.
    headers: HashMap<isize, Header>,
}

#[derive(Clone, Debug)]
struct Header {
    /// The space after the opening bracket and before the closing one.
    space: (String, String),
    keys: Vec<Key>,
}

/// A `key = value` whose comment stands apart, kept out of the way of an edit.
struct Apart {
    mark: usize,
    /// Which table or inline table it is an entry of.
    held: usize,
    /// The position of the header over it.
    under: Option<isize>,
    /// The `key = value` whose inline table it is in.
    owner: Option<usize>,
    comment: String,
}

/// The `key = value`s of a text before an edit.
pub(super) struct Lifted(Vec<Apart>);

/// Where a walk over the `key = value`s is.
#[derive(Clone, Copy)]
struct Place {
    held: usize,
    under: Option<isize>,
    owner: Option<usize>,
}

type Visit<'v> = dyn FnMut(Place, &mut KeyMut<'_>) + 'v;

impl Written {
    /// Notes how `parsed` writes its names, and marks the keys of `document`, made from it.
    pub(super) fn mark(parsed: &Document<&str>, document: &mut DocumentMut) -> Self {
        let mut written = Self::default();
        let mut marks = Vec::new();
        written.read_table(parsed.raw(), parsed.as_table(), &mut marks);
        let mut marks = marks.into_iter();
        walk(document.as_table_mut(), &mut |_, key| {
            if let Some(mark) = marks.next() {
                key.dotted_decor_mut().set_suffix(format!("{MARK}{mark}"));
            }
        });
        written
    }

    /// The position after every header of the text, those an edit removed among them.
    pub(super) fn next_position(&self) -> isize {
        self.headers.keys().max().map_or(0, |last| last + 1)
    }

    fn read_table(&mut self, source: &str, table: &Table, marks: &mut Vec<usize>) {
        for (name, item) in table.iter() {
            match item {
                Item::Value(value) => {
                    if let Some(key) = table.key(name) {
                        self.read_key(source, key, marks);
                    }
                    self.read_value(source, value, marks);
                }
                Item::Table(inner) => {
                    self.read_header(source, inner);
                    self.read_table(source, inner, marks);
                }
                Item::ArrayOfTables(tables) => {
                    for inner in tables.iter() {
                        self.read_header(source, inner);
                        self.read_table(source, inner, marks);
                    }
                }
                Item::None => {}
            }
        }
    }

    fn read_value(&mut self, source: &str, value: &Value, marks: &mut Vec<usize>) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.read_value(source, item, marks);
                }
            }
            Value::InlineTable(table) => self.read_inline(source, table, marks),
            _ => {}
        }
    }

    fn read_inline(&mut self, source: &str, table: &InlineTable, marks: &mut Vec<usize>) {
        for (name, value) in table.iter() {
            match value {
                Value::InlineTable(inner) if inner.is_dotted() => {
                    self.read_inline(source, inner, marks);
                }
                _ => {
                    if let Some(key) = table.key(name) {
                        self.read_key(source, key, marks);
                    }
                    self.read_value(source, value, marks);
                }
            }
        }
    }

    /// Notes the names that end in `key`.
    fn read_key(&mut self, source: &str, key: &Key, marks: &mut Vec<usize>) {
        let Some(span) = key.span() else {
            return;
        };
        marks.push(span.start);
        // What is above the first name ends where it starts; with nothing there, it starts a line.
        let start = key
            .leaf_decor()
            .prefix()
            .and_then(RawString::span)
            .map(|above| above.end)
            .or_else(|| {
                let above = source.get(..span.start)?;
                Some(above.rfind('\n').map_or(0, |end| end + 1))
            });
        let names = start
            .and_then(|start| source.get(start..span.end))
            .and_then(|names| Key::parse(names.trim_start()).ok());
        if let Some(names) = names {
            self.keys.insert(span.start, names);
        }
    }

    fn read_header(&mut self, source: &str, table: &Table) {
        let Some(position) = table.position() else {
            return;
        };
        let Some(header) = table.span().and_then(|span| source.get(span)) else {
            return;
        };
        let inside = header.trim_start_matches('[').trim_end_matches(']');
        let names = inside.trim_matches([' ', '\t']);
        let Some((before, after)) = inside.split_once(names) else {
            return;
        };
        if let Ok(keys) = Key::parse(names) {
            let space = (before.to_owned(), after.to_owned());
            self.headers.insert(position, Header { space, keys });
        }
    }

    /// The text of `document`, as the editor writes it but for the order and the spelling of
    /// names, which are the text's own.
    pub(super) fn print(&self, document: &DocumentMut) -> String {
        let root = document.as_table();
        let mut tables = Vec::new();
        let mut last = 0;
        nested(root, &mut Vec::new(), false, &mut |table, path, array| {
            last = table.position().unwrap_or(last);
            tables.push((last, table, path.to_vec(), array));
        });
        tables.sort_by_key(|(position, _, path, _)| (!path.is_empty(), *position));
        let mut out = prefix(root.decor(), "").to_owned();
        let mut first = true;
        for (_, table, path, array) in tables {
            self.table(&mut out, table, &path, array, &mut first);
        }
        out.push_str(suffix(root.decor(), ""));
        out.push_str(document.trailing().as_str().unwrap_or_default());
        out
    }

    /// One header, when `table` shows one, and the lines under it.
    fn table(&self, out: &mut String, table: &Table, path: &[&Key], array: bool, first: &mut bool) {
        let entries = table.get_values();
        match path.last() {
            None => *first &= entries.is_empty(),
            Some(last) if array || !table.is_implicit() || !entries.is_empty() => {
                let above = if core::mem::take(first) { "" } else { "\n" };
                let around = last.leaf_decor();
                // A comment above a key that became a table stays above the bracket.
                let lifted = prefix(around, "").contains('\n');
                if lifted {
                    out.push_str(prefix(around, ""));
                }
                out.push_str(prefix(table.decor(), above));
                out.push_str(if array { "[[" } else { "[" });
                let plain = Decor::default();
                let around = if lifted { &plain } else { around };
                let header = table
                    .position()
                    .and_then(|position| self.headers.get(&position))
                    .filter(|header| header.keys.len() == path.len());
                match header {
                    Some(header) => {
                        let around = Decor::new(&header.space.0, &header.space.1);
                        names(out, path, Some(&header.keys), &around, ("", ""));
                    }
                    None => names(out, path, None, around, ("", "")),
                }
                out.push_str(if array { "]]" } else { "]" });
                out.push_str(suffix(table.decor(), ""));
                out.push('\n');
            }
            Some(_) => {}
        }
        for (path, value) in ordered(entries) {
            self.entry(out, &path, ("", " "));
            out.push('=');
            self.value(out, value, (" ", ""));
            out.push('\n');
        }
    }

    /// The names of a `key = value`.
    fn entry(&self, out: &mut String, path: &[&Key], default: (&str, &str)) {
        let Some(last) = path.last() else {
            return;
        };
        let written = mark_of(last.dotted_decor()).and_then(|mark| self.keys.get(&mark));
        names(
            out,
            path,
            written.map(Vec::as_slice),
            last.leaf_decor(),
            default,
        );
    }

    fn value(&self, out: &mut String, value: &Value, default: (&str, &str)) {
        match value {
            Value::String(it) => scalar(out, it.decor(), &it.display_repr(), default),
            Value::Integer(it) => scalar(out, it.decor(), &it.display_repr(), default),
            Value::Float(it) => scalar(out, it.decor(), &it.display_repr(), default),
            Value::Boolean(it) => scalar(out, it.decor(), &it.display_repr(), default),
            Value::Datetime(it) => scalar(out, it.decor(), &it.display_repr(), default),
            Value::Array(items) => self.array(out, items, default),
            Value::InlineTable(table) => self.inline(out, table, default),
        }
    }

    fn array(&self, out: &mut String, items: &Array, default: (&str, &str)) {
        out.push_str(prefix(items.decor(), default.0));
        out.push('[');
        for (index, item) in items.iter().enumerate() {
            if index == 0 {
                self.value(out, item, ("", ""));
            } else {
                out.push(',');
                self.value(out, item, (" ", ""));
            }
        }
        if items.trailing_comma() && !items.is_empty() {
            out.push(',');
        }
        out.push_str(items.trailing().as_str().unwrap_or_default());
        out.push(']');
        out.push_str(suffix(items.decor(), default.1));
    }

    fn inline(&self, out: &mut String, table: &InlineTable, default: (&str, &str)) {
        out.push_str(prefix(table.decor(), default.0));
        out.push('{');
        let entries = ordered(table.get_values());
        let count = entries.len();
        for (index, (path, value)) in entries.into_iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            self.entry(out, &path, (" ", " "));
            out.push('=');
            let after = if index + 1 == count { " " } else { "" };
            self.value(out, value, (" ", after));
        }
        if table.trailing_comma() && !table.is_empty() {
            out.push(',');
        }
        out.push_str(table.trailing().as_str().unwrap_or_default());
        out.push('}');
        out.push_str(suffix(table.decor(), default.1));
    }
}

/// Takes each comment that stands apart from above its key, so an edit leaves it behind.
pub(super) fn lift(document: &mut DocumentMut) -> Lifted {
    let mut found = Vec::new();
    walk(document.as_table_mut(), &mut |place, key| {
        let Some(mark) = mark_of(key.dotted_decor()) else {
            return;
        };
        let above = prefix(key.leaf_decor(), "");
        let (comment, own) = split_comment(above);
        let (comment, own) = (comment.to_owned(), own.to_owned());
        if !comment.is_empty() {
            key.leaf_decor_mut().set_prefix(own);
        }
        found.push(Apart {
            mark,
            held: place.held,
            under: place.under,
            owner: place.owner,
            comment,
        });
    });
    found.sort_by_key(|apart| (apart.held, apart.mark));
    Lifted(found)
}

/// Puts each comment back above its key, or above the next one that is left in the same table,
/// and gives back those with none left after them, last first, with where they were. Those of a
/// table that was taken out whole went with it.
pub(super) fn put_back(document: &mut DocumentMut, lifted: Lifted) -> Vec<Loose> {
    let Lifted(found) = lifted;
    let mut left = HashSet::new();
    walk(document.as_table_mut(), &mut |_, key| {
        left.extend(mark_of(key.dotted_decor()));
    });
    let headers: HashSet<isize> = positions(document.as_table()).into_iter().collect();
    let stands = |apart: &Apart| {
        apart.under.is_none_or(|under| headers.contains(&under))
            && apart.owner.is_none_or(|owner| left.contains(&owner))
    };
    // What each key that is left gets above it, and the next one left for each that is gone.
    let mut above: HashMap<usize, String> = HashMap::new();
    let mut gone = Vec::new();
    let mut next: Option<(usize, usize)> = None;
    for apart in found.into_iter().rev() {
        if left.contains(&apart.mark) {
            next = Some((apart.held, apart.mark));
            if !apart.comment.is_empty() {
                above.insert(apart.mark, apart.comment);
            }
        } else if !apart.comment.is_empty() && stands(&apart) {
            let next = next.filter(|(held, _)| *held == apart.held);
            gone.push((next.map(|(_, mark)| mark), apart));
        }
    }
    let mut loose = Vec::new();
    let mut moved: HashMap<usize, Vec<String>> = HashMap::new();
    for (next, apart) in gone {
        match next {
            Some(mark) => moved.entry(mark).or_default().push(apart.comment),
            None => loose.push(Loose {
                after: apart.under,
                comment: apart.comment,
            }),
        }
    }
    walk(document.as_table_mut(), &mut |_, key| {
        let Some(mark) = mark_of(key.dotted_decor()) else {
            return;
        };
        let own = above.remove(&mark);
        let came = moved.remove(&mark);
        if own.is_none() && came.is_none() {
            return;
        }
        let mut text = own.unwrap_or_default() + prefix(key.leaf_decor(), "");
        // The nearest came first.
        for comment in came.into_iter().flatten() {
            text = join(&comment, &text);
        }
        key.leaf_decor_mut().set_prefix(text);
    });
    loose
}

/// The number a key is marked with, from the spacing around its dots.
fn mark_of(dotted: &Decor) -> Option<usize> {
    let after = dotted.suffix()?.as_str()?;
    after.strip_prefix(MARK)?.parse().ok()
}

/// Every `key = value`, in the order [`Written::read_table`] meets them.
fn walk(root: &mut Table, visit: &mut Visit<'_>) {
    let mut count = 0;
    let place = Place {
        held: 0,
        under: None,
        owner: None,
    };
    walk_table(root, place, &mut count, visit);
}

fn walk_table(table: &mut Table, place: Place, count: &mut usize, visit: &mut Visit<'_>) {
    for (mut key, item) in table.iter_mut() {
        match item {
            Item::Value(value) => {
                visit(place, &mut key);
                let owner = mark_of(key.dotted_decor());
                walk_value(value, Place { owner, ..place }, count, visit);
            }
            Item::Table(inner) if inner.is_dotted() => walk_table(inner, place, count, visit),
            Item::Table(inner) => walk_header(inner, place, count, visit),
            Item::ArrayOfTables(tables) => {
                for inner in tables.iter_mut() {
                    walk_header(inner, place, count, visit);
                }
            }
            Item::None => {}
        }
    }
}

/// A table whose lines are its own.
fn walk_header(table: &mut Table, place: Place, count: &mut usize, visit: &mut Visit<'_>) {
    *count += 1;
    let place = Place {
        held: *count,
        under: table.position().or(place.under),
        ..place
    };
    walk_table(table, place, count, visit);
}

fn walk_value(value: &mut Value, place: Place, count: &mut usize, visit: &mut Visit<'_>) {
    match value {
        Value::Array(items) => {
            for item in items.iter_mut() {
                walk_value(item, place, count, visit);
            }
        }
        Value::InlineTable(table) => {
            *count += 1;
            let place = Place {
                held: *count,
                ..place
            };
            walk_inline(table, place, count, visit);
        }
        _ => {}
    }
}

fn walk_inline(table: &mut InlineTable, place: Place, count: &mut usize, visit: &mut Visit<'_>) {
    for (mut key, value) in table.iter_mut() {
        match value {
            Value::InlineTable(inner) if inner.is_dotted() => {
                walk_inline(inner, place, count, visit);
            }
            _ => {
                visit(place, &mut key);
                let owner = mark_of(key.dotted_decor());
                walk_value(value, Place { owner, ..place }, count, visit);
            }
        }
    }
}

/// Every table that is not one of dotted keys, with the names that lead to it.
fn nested<'t>(
    table: &'t Table,
    path: &mut Vec<&'t Key>,
    array: bool,
    found: &mut impl FnMut(&'t Table, &[&'t Key], bool),
) {
    if !table.is_dotted() {
        found(table, path, array);
    }
    for (name, item) in table.iter() {
        let Some(key) = table.key(name) else {
            continue;
        };
        match item {
            Item::Table(inner) => {
                path.push(key);
                nested(inner, path, false, found);
                path.pop();
            }
            Item::ArrayOfTables(tables) => {
                for inner in tables.iter() {
                    path.push(key);
                    nested(inner, path, true, found);
                    path.pop();
                }
            }
            _ => {}
        }
    }
}

type Entry<'a> = (Vec<&'a Key>, &'a Value);

/// `entries`, those of the text in its order. A new one goes after the last of the table its
/// names put it in, or where the editor has it when that table has no other.
fn ordered(entries: Vec<Entry<'_>>) -> Vec<Entry<'_>> {
    let marks: Vec<Option<usize>> = entries
        .iter()
        .map(|(path, _)| path.last().and_then(|key| mark_of(key.dotted_decor())))
        .collect();
    let mut order: Vec<usize> = (0..entries.len())
        .filter(|index| marks[*index].is_some())
        .collect();
    order.sort_by_key(|index| marks[*index]);
    // How many of the tables `one` is in `other` is in too.
    let shared = |one: usize, other: usize| {
        let tables = |index: usize| entries[index].0.iter().rev().skip(1).rev();
        tables(one)
            .zip(tables(other))
            .take_while(|(one, other)| one.get() == other.get())
            .count()
    };
    for index in (0..entries.len()).filter(|index| marks[*index].is_none()) {
        let at = if entries[index].0.len() < 2 {
            order.len()
        } else {
            let most = order.iter().map(|other| shared(index, *other)).max();
            match most {
                Some(most) if most > 0 => order
                    .iter()
                    .rposition(|other| shared(index, *other) == most)
                    .map_or(order.len(), |last| last + 1),
                _ => index
                    .checked_sub(1)
                    .and_then(|before| order.iter().position(|other| *other == before))
                    .map_or(0, |before| before + 1),
            }
        };
        order.insert(at, index);
    }
    let mut entries: Vec<Option<Entry<'_>>> = entries.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|index| entries[index].take())
        .collect()
}

/// `path` with a dot between the names, each spelled and spaced as `written` has it while it is
/// the same name, and `around` outside them.
fn names(
    out: &mut String,
    path: &[&Key],
    written: Option<&[Key]>,
    around: &Decor,
    default: (&str, &str),
) {
    let written = written.filter(|written| written.len() == path.len());
    for (index, key) in path.iter().enumerate() {
        let was = written.and_then(|written| written.get(index));
        let spelled: Cow<'_, str> = was
            .filter(|was| was.get() == key.get())
            .map_or_else(|| key.display_repr(), Key::display_repr);
        let space = was.unwrap_or(key).dotted_decor();
        if index == 0 {
            out.push_str(prefix(around, default.0));
        } else {
            out.push('.');
            out.push_str(prefix(space, ""));
        }
        out.push_str(&spelled);
        if index + 1 == path.len() {
            out.push_str(suffix(around, default.1));
        } else {
            out.push_str(suffix(space, ""));
        }
    }
}

fn scalar(out: &mut String, decor: &Decor, repr: &str, default: (&str, &str)) {
    out.push_str(prefix(decor, default.0));
    out.push_str(repr);
    out.push_str(suffix(decor, default.1));
}

fn prefix<'a>(decor: &'a Decor, default: &'a str) -> &'a str {
    decor
        .prefix()
        .and_then(RawString::as_str)
        .unwrap_or(default)
}

fn suffix<'a>(decor: &'a Decor, default: &'a str) -> &'a str {
    decor
        .suffix()
        .and_then(RawString::as_str)
        .filter(|text| !text.starts_with(MARK))
        .unwrap_or(default)
}
