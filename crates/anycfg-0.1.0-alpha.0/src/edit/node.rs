//! What a value is in TOML's terms: what a caller gives an edit, and what a document holds.

use core::fmt;

use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use toml_edit::{Item, TableLike, Value};

use crate::error::Error;

#[derive(Clone, Debug)]
pub(super) enum Node {
    Table(Vec<(String, Node)>),
    List(Vec<Node>),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Text(String),
    /// A date or a time as TOML writes it, which equals that text.
    Date(String),
}

impl Node {
    /// A value of the caller's.
    pub(super) fn of<T: Serialize + ?Sized>(value: &T) -> Result<Self, Error> {
        let refused = |message: String| Error::Serialize {
            format: super::TOML.to_owned(),
            message: Some(message),
        };
        match value.serialize(ToNode) {
            Ok(Some(node)) => Ok(node),
            Ok(None) => Err(refused(NULL.to_owned())),
            Err(error) => Err(refused(error.0)),
        }
    }

    pub(super) fn read(item: &Item) -> Option<Self> {
        match item {
            Item::None => None,
            Item::Value(value) => Some(Self::read_value(value)),
            Item::Table(table) => Some(Self::read_table(table)),
            Item::ArrayOfTables(tables) => Some(Self::List(
                tables.iter().map(|table| Self::read_table(table)).collect(),
            )),
        }
    }

    pub(super) fn read_table(table: &dyn TableLike) -> Self {
        Self::Table(
            table
                .iter()
                .filter_map(|(key, item)| Some((key.to_owned(), Self::read(item)?)))
                .collect(),
        )
    }

    fn read_value(value: &Value) -> Self {
        match value {
            Value::String(text) => Self::Text(text.value().clone()),
            Value::Integer(number) => Self::Integer(*number.value()),
            Value::Float(number) => Self::Float(*number.value()),
            Value::Boolean(flag) => Self::Boolean(*flag.value()),
            Value::Datetime(date) => Self::Date(date.value().to_string()),
            Value::Array(items) => Self::List(items.iter().map(Self::read_value).collect()),
            Value::InlineTable(table) => Self::read_table(table),
        }
    }

    pub(super) fn entries(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Table(entries) => Some(entries),
            _ => None,
        }
    }

    /// The entries of the table at `path`, made with its parents when it is not there.
    fn at(&mut self, path: &[&str]) -> Option<&mut Vec<(String, Self)>> {
        let mut at = self;
        for key in path {
            let Self::Table(entries) = at else {
                return None;
            };
            let index = match entries.iter().position(|(name, _)| name == key) {
                Some(index) => index,
                None => {
                    entries.push(((*key).to_owned(), Self::Table(Vec::new())));
                    entries.len() - 1
                }
            };
            at = &mut entries[index].1;
        }
        match at {
            Self::Table(entries) => Some(entries),
            _ => None,
        }
    }

    /// The same change [`Document::set`](super::Document::set) makes.
    pub(super) fn set(&mut self, path: &[&str], value: Self) {
        let Some((last, parents)) = path.split_last() else {
            *self = value;
            return;
        };
        if let Some(entries) = self.at(parents) {
            entries.retain(|(name, _)| name != last);
            entries.push(((*last).to_owned(), value));
        }
    }

    /// The same change [`Document::merge`](super::Document::merge) makes.
    pub(super) fn merge(&mut self, path: &[&str], value: Self) {
        if let Some((last, parents)) = path.split_last()
            && let Some(entries) = self.at(parents)
            && let Some((_, held)) = entries.iter_mut().find(|(name, _)| name == last)
            && held.entries().is_none()
        {
            *held = Self::Table(Vec::new());
        }
        let Self::Table(values) = value else {
            return;
        };
        for (key, value) in values {
            let inside: Vec<&str> = path.iter().copied().chain([key.as_str()]).collect();
            if value.entries().is_some() {
                self.merge(&inside, value);
            } else {
                self.set(&inside, value);
            }
        }
        // A table with nothing in it is made too.
        let _ = self.at(path);
    }

    /// The same change [`Document::remove`](super::Document::remove) makes.
    pub(super) fn remove(&mut self, path: &[&str]) {
        if let Some((last, parents)) = path.split_last()
            && let Some(entries) = self.at(parents)
        {
            entries.retain(|(name, _)| name != last);
        }
    }

    /// The same change [`Document::rename`](super::Document::rename) makes.
    pub(super) fn rename(&mut self, path: &[&str], name: &str) {
        if let Some((last, parents)) = path.split_last()
            && let Some(entries) = self.find_table(parents)
            && let Some((key, _)) = entries.iter_mut().find(|(key, _)| key == last)
        {
            *key = name.to_owned();
        }
    }

    fn find_table(&mut self, path: &[&str]) -> Option<&mut Vec<(String, Self)>> {
        let mut at = self;
        for key in path {
            let Self::Table(entries) = at else {
                return None;
            };
            let (_, child) = entries.iter_mut().find(|(name, _)| name == key)?;
            at = child;
        }
        match at {
            Self::Table(entries) => Some(entries),
            _ => None,
        }
    }
}

/// A table's order is not part of what it says; a float is compared by its bits, so a `nan` is itself.
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Table(one), Self::Table(two)) => {
                one.len() == two.len()
                    && one.iter().all(|(key, value)| {
                        two.iter().any(|(name, held)| name == key && held == value)
                    })
            }
            (Self::List(one), Self::List(two)) => one == two,
            (Self::Integer(one), Self::Integer(two)) => one == two,
            (Self::Float(one), Self::Float(two)) => one.to_bits() == two.to_bits(),
            (Self::Boolean(one), Self::Boolean(two)) => one == two,
            (Self::Text(one) | Self::Date(one), Self::Text(two) | Self::Date(two)) => one == two,
            _ => false,
        }
    }
}

/// The one field a TOML crate's date serializes as, which is how it knows its own.
const DATE: &str = "$__toml_private_datetime";

const NULL: &str = "a null is no setting";
const KEY: &str = "a key is not text";
const LARGE: &str = "an integer is beyond 64 bits";

/// Why a value cannot be written: words of this file, never the value.
#[derive(Debug)]
struct Refused(String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for Refused {}

impl ser::Error for Refused {
    // The message may hold anything, the value included.
    fn custom<T: fmt::Display>(_message: T) -> Self {
        Self("refused by its type".to_owned())
    }
}

fn refused<T>(why: &str) -> Result<T, Refused> {
    Err(Refused(why.to_owned()))
}

/// Serializes into a [`Node`]; `None` is an absent `Option`, which a table leaves out.
struct ToNode;

type Made = Result<Option<Node>, Refused>;

fn made(node: Node) -> Made {
    Ok(Some(node))
}

impl Serializer for ToNode {
    type Ok = Option<Node>;
    type Error = Refused;
    type SerializeSeq = Items;
    type SerializeTuple = Items;
    type SerializeTupleStruct = Items;
    type SerializeTupleVariant = Items;
    type SerializeMap = Entries;
    type SerializeStruct = Entries;
    type SerializeStructVariant = Entries;

    fn serialize_bool(self, value: bool) -> Made {
        made(Node::Boolean(value))
    }
    fn serialize_i8(self, value: i8) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_i16(self, value: i16) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_i32(self, value: i32) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_i64(self, value: i64) -> Made {
        made(Node::Integer(value))
    }
    fn serialize_i128(self, value: i128) -> Made {
        i64::try_from(value).map_or_else(|_| refused(LARGE), |value| self.serialize_i64(value))
    }
    fn serialize_u8(self, value: u8) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_u16(self, value: u16) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_u32(self, value: u32) -> Made {
        self.serialize_i64(value.into())
    }
    fn serialize_u64(self, value: u64) -> Made {
        self.serialize_u128(value.into())
    }
    fn serialize_u128(self, value: u128) -> Made {
        i64::try_from(value).map_or_else(|_| refused(LARGE), |value| self.serialize_i64(value))
    }
    fn serialize_f32(self, value: f32) -> Made {
        self.serialize_f64(value.into())
    }
    fn serialize_f64(self, value: f64) -> Made {
        made(Node::Float(value))
    }
    fn serialize_char(self, value: char) -> Made {
        made(Node::Text(value.into()))
    }
    fn serialize_str(self, value: &str) -> Made {
        made(Node::Text(value.to_owned()))
    }
    fn serialize_bytes(self, _value: &[u8]) -> Made {
        refused("bytes are no setting")
    }
    fn serialize_none(self) -> Made {
        Ok(None)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Made {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Made {
        refused(NULL)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Made {
        refused(NULL)
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Made {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, value: &T) -> Made {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Made {
        named(Some(variant), value.serialize(self)?)
    }
    fn serialize_seq(self, _length: Option<usize>) -> Result<Items, Refused> {
        Ok(Items::default())
    }
    fn serialize_tuple(self, _length: usize) -> Result<Items, Refused> {
        Ok(Items::default())
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Items, Refused> {
        Ok(Items::default())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Items, Refused> {
        Ok(Items {
            variant: Some(variant),
            items: Vec::new(),
        })
    }
    fn serialize_map(self, _length: Option<usize>) -> Result<Entries, Refused> {
        Ok(Entries::default())
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Entries, Refused> {
        Ok(Entries::default())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Entries, Refused> {
        Ok(Entries {
            variant: Some(variant),
            ..Entries::default()
        })
    }
}

/// `node`, as the one entry of an enum's variant when it is one.
fn named(variant: Option<&'static str>, node: Option<Node>) -> Made {
    match (variant, node) {
        (None, node) => Ok(node),
        (Some(variant), Some(node)) => made(Node::Table(vec![(variant.to_owned(), node)])),
        (Some(_), None) => refused(NULL),
    }
}

#[derive(Default)]
struct Items {
    variant: Option<&'static str>,
    items: Vec<Node>,
}

impl Items {
    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        match value.serialize(ToNode)? {
            Some(node) => self.items.push(node),
            None => return refused(NULL),
        }
        Ok(())
    }

    fn done(self) -> Made {
        named(self.variant, Some(Node::List(self.items)))
    }
}

impl SerializeSeq for Items {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.push(value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

impl SerializeTuple for Items {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.push(value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

impl SerializeTupleStruct for Items {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.push(value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

impl SerializeTupleVariant for Items {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.push(value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

#[derive(Default)]
struct Entries {
    variant: Option<&'static str>,
    key: String,
    entries: Vec<(String, Node)>,
}

impl Entries {
    fn put<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<(), Refused> {
        if let Some(node) = value.serialize(ToNode)? {
            self.entries.retain(|(name, _)| name != key);
            self.entries.push((key.to_owned(), node));
        }
        Ok(())
    }

    fn done(self) -> Made {
        if let [(key, Node::Text(date))] = self.entries.as_slice()
            && key == DATE
        {
            return named(self.variant, Some(Node::Date(date.clone())));
        }
        named(self.variant, Some(Node::Table(self.entries)))
    }
}

impl SerializeMap for Entries {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Refused> {
        match key.serialize(ToNode) {
            Ok(Some(Node::Text(key))) => {
                self.key = key;
                Ok(())
            }
            _ => refused(KEY),
        }
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        let key = core::mem::take(&mut self.key);
        self.put(&key, value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

impl SerializeStruct for Entries {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.put(key, value)
    }
    fn end(self) -> Made {
        self.done()
    }
}

impl SerializeStructVariant for Entries {
    type Ok = Option<Node>;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.put(key, value)
    }
    fn end(self) -> Made {
        self.done()
    }
}
