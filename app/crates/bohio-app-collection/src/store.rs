//! The collection in its database.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use coqui_db::records::{
    AnyTable, ColumnKind, Expr, Filter, Order, Query, RecordSchema, RecordTx, Step, Store, Stored,
    Table,
};
use coqui_db::{Database, ErrorKind, Location, Value as Cell};
use guatiao::value::visit::{FromWalk, Walk};
use guatiao::{FromValue, Schema, ToValue};

use crate::import::Import;
use crate::record::{
    Choices, Connection, Folder, Guest, Host, Kind, Leftover, Opening, Profile, Record, Share,
    Source, Trusted,
};

/// How many openings are remembered.
const REMEMBERED: u64 = 100;
/// How long a call waits for another program's write.
const BUSY: Duration = Duration::from_secs(5);

/// Why the collection did not do something.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The record cannot be kept as it is.
    #[error("{0}")]
    BadRecord(String),
    /// There is no such record.
    #[error("there is no such {0}")]
    NotThere(&'static str),
    /// The record was changed or removed since it was read, here or by another program.
    #[error("it was changed elsewhere in the meantime")]
    Changed,
    /// A new record has the id of one that is there.
    #[error("there is one with this id already")]
    Taken,
    /// Its file cannot be made.
    #[error("the file of the collection cannot be made: {0}")]
    File(#[from] std::io::Error),
    /// The database.
    #[error(transparent)]
    Database(#[from] coqui_db::Error),
}

/// A record with the revision it was read at.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Kept {
    /// Its revision, which a change to it names.
    pub revision: i64,
    /// The record.
    pub record: Record,
}

/// Every record, as of one moment.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Contents {
    /// Grows with every change to a record, by any program.
    pub changes: i64,
    /// The records, by name within each kind.
    pub records: Vec<Kept>,
}

/// Every record by its id, to be looked things up in.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Shelf {
    /// The folders.
    pub folders: BTreeMap<String, Folder>,
    /// The machines.
    pub hosts: BTreeMap<String, Host>,
    /// The connections.
    pub connections: BTreeMap<String, Connection>,
    /// The rules.
    pub profiles: BTreeMap<String, Profile>,
    /// What finds connections.
    pub sources: BTreeMap<String, Source>,
}

/// Whom the person shares with, and what.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Shared {
    /// The apps that are let in, by name.
    pub guests: Vec<Guest>,
    /// What each may do, and with what.
    pub shares: Vec<Share>,
}

impl FromIterator<Record> for Shelf {
    fn from_iter<I: IntoIterator<Item = Record>>(records: I) -> Self {
        let mut shelf = Self::default();
        for record in records {
            match record {
                Record::Folder(row) => drop(shelf.folders.insert(row.id.clone(), row)),
                Record::Host(row) => drop(shelf.hosts.insert(row.id.clone(), row)),
                Record::Connection(row) => drop(shelf.connections.insert(row.id.clone(), row)),
                Record::Profile(row) => drop(shelf.profiles.insert(row.id.clone(), row)),
                Record::Source(row) => drop(shelf.sources.insert(row.id.clone(), row)),
            }
        }
        shelf
    }
}

impl From<Contents> for Shelf {
    fn from(contents: Contents) -> Self {
        contents
            .records
            .into_iter()
            .map(|kept| kept.record)
            .collect()
    }
}

#[derive(Debug)]
struct Tables {
    folders: Table<Folder>,
    hosts: Table<Host>,
    connections: Table<Connection>,
    profiles: Table<Profile>,
    sources: Table<Source>,
    openings: Table<Opening>,
    choices: Table<Choices>,
    leftovers: Table<Leftover>,
    trusted: Table<Trusted>,
    guests: Table<Guest>,
    shares: Table<Share>,
}

impl Tables {
    fn new() -> Self {
        Self {
            folders: Table::new::<Folder>("folders").key(&["id"]),
            hosts: Table::new::<Host>("hosts").key(&["id"]),
            connections: Table::new::<Connection>("connections").key(&["id"]),
            profiles: Table::new::<Profile>("profiles").key(&["id"]),
            sources: Table::new::<Source>("sources").key(&["id"]),
            openings: Table::new::<Opening>("openings")
                .key(&["id"])
                .native_timestamp("at")
                .index(&["at"]),
            choices: Table::new::<Choices>("choices").key_column("only", ColumnKind::Int),
            leftovers: Table::new::<Leftover>("leftovers").assigned_key("number"),
            trusted: Table::new::<Trusted>("trusted")
                .key(&["machine"])
                .native_timestamp("at"),
            guests: Table::new::<Guest>("guests")
                .key(&["id"])
                .native_timestamp("at"),
            shares: Table::new::<Share>("shares").key(&["id"]),
        }
    }

    fn schema(&self) -> Result<RecordSchema, coqui_db::Error> {
        let mut schema = RecordSchema::builder("bohio_app_collection", 4);
        for column in [
            "terminal_size",
            "ctrl_v_typed",
            "lines_unasked",
            "look",
            "mode",
            "language",
        ] {
            schema = schema.step(2, Step::add_column("choices", column));
        }
        schema = schema.step(3, Step::add_column("choices", "share_at"));
        for table in ["guests", "shares"] {
            schema = schema.step(3, Step::add_table(table));
        }
        schema = schema.step(4, Step::add_column("choices", "shortcuts"));
        schema
            .table(&self.folders)
            .table(&self.hosts)
            .table(&self.connections)
            .table(&self.profiles)
            .table(&self.sources)
            .table(&self.openings)
            .table(&self.choices)
            .table(&self.leftovers)
            .table(&self.trusted)
            .table(&self.guests)
            .table(&self.shares)
            .build()
    }

    /// The tables that say what is shared, and with whom.
    fn shared(&self) -> [&dyn AnyTable; 2] {
        [&self.guests, &self.shares]
    }

    /// The tables of [`Record`]s.
    fn records(&self) -> [&dyn AnyTable; 5] {
        [
            &self.folders,
            &self.hosts,
            &self.connections,
            &self.profiles,
            &self.sources,
        ]
    }
}

/// The collection.
///
/// Several programs may have one open: a change is one transaction, and a change to a record that another program
/// changed first is refused with [`Error::Changed`].
#[derive(Debug)]
pub struct Collection {
    store: Store,
    tables: Tables,
}

impl Collection {
    /// Opens the collection at `location`, made when it is not there; a file is made this user's alone.
    ///
    /// # Errors
    ///
    /// [`Error::File`], and [`Error::Database`] when it cannot be read, is no collection, or was made by a newer Bohío app.
    pub fn open(location: Location) -> Result<Self, Error> {
        crate::setup::make_private(&location)?;
        let tables = Tables::new();
        let schema = tables.schema()?;
        let database = Database::builder(location).busy_timeout(BUSY).open()?;
        let store = Store::with_database(database, &schema)?;
        Ok(Self { store, tables })
    }

    /// Every record.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn contents(&self) -> Result<Contents, Error> {
        self.store.read(|tx| {
            let tables = &self.tables;
            let mut records = Vec::new();
            read(tx, &tables.folders, Record::Folder, &mut records)?;
            read(tx, &tables.hosts, Record::Host, &mut records)?;
            read(tx, &tables.connections, Record::Connection, &mut records)?;
            read(tx, &tables.profiles, Record::Profile, &mut records)?;
            read(tx, &tables.sources, Record::Source, &mut records)?;
            Ok(Contents {
                changes: tx.counter_of(&tables.records())?,
                records,
            })
        })
    }

    /// A number that grows with every change to a record, by any program: read [`contents`](Self::contents) again when
    /// it has.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn changes(&self) -> Result<i64, Error> {
        self.store
            .read(|tx| Ok(tx.counter_of(&self.tables.records())?))
    }

    /// A number that grows with every change to a record or to what is shared, by any program.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn shared_changes(&self) -> Result<i64, Error> {
        self.store.read(|tx| {
            let records = tx.counter_of(&self.tables.records())?;
            Ok(records.saturating_add(tx.counter_of(&self.tables.shared())?))
        })
    }

    /// Whom the person shares with, and what.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn shared(&self) -> Result<Shared, Error> {
        self.store.read(|tx| {
            Ok(Shared {
                guests: all(tx, &self.tables.guests, &Order::asc("name").then_asc("id"))?,
                shares: all(tx, &self.tables.shares, &Order::by_key())?,
            })
        })
    }

    /// Lets an app in, or changes what it is called.
    ///
    /// # Errors
    ///
    /// [`Error::BadRecord`] when it has no id, and [`Error::Database`].
    pub fn let_in(&self, guest: &Guest) -> Result<(), Error> {
        if guest.id.is_empty() {
            return Err(Error::BadRecord("an app needs an id".to_owned()));
        }
        self.store.write(|tx| {
            tx.put(&self.tables.guests, guest)?;
            Ok(())
        })
    }

    /// Lets the app `id` in no longer, and forgets all that was shared with it.
    ///
    /// # Errors
    ///
    /// [`Error::NotThere`] and [`Error::Database`].
    pub fn turn_away(&self, id: &str) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.delete_where(&self.tables.shares, &Filter::eq("guest", id))?;
            if tx.delete(&self.tables.guests, &[Cell::from(id)])? {
                Ok(())
            } else {
                Err(Error::NotThere("app"))
            }
        })
    }

    /// Keeps what is shared: a new share, or a change to the one with its id.
    ///
    /// # Errors
    ///
    /// [`Error::BadRecord`] when it has no id, or its app is not let in or what it shares is not there.
    /// [`Error::Database`].
    pub fn share(&self, share: &Share) -> Result<(), Error> {
        if share.id.is_empty() {
            return Err(Error::BadRecord("a share needs an id".to_owned()));
        }
        self.store.write(|tx| {
            let tables = &self.tables;
            if tx
                .get(&tables.guests, &[Cell::from(share.guest.as_str())])?
                .is_none()
            {
                return Err(Error::BadRecord("the app is not let in".to_owned()));
            }
            if let Some(record) = &share.record
                && !self.can_be_shared(tx, record)?
            {
                return Err(Error::BadRecord("what it shares is not there".to_owned()));
            }
            tx.put(&tables.shares, share)?;
            Ok(())
        })
    }

    /// Takes back the share `id`.
    ///
    /// # Errors
    ///
    /// [`Error::NotThere`] and [`Error::Database`].
    pub fn unshare(&self, id: &str) -> Result<(), Error> {
        self.store.write(|tx| {
            if tx.delete(&self.tables.shares, &[Cell::from(id)])? {
                Ok(())
            } else {
                Err(Error::NotThere("share"))
            }
        })
    }

    /// Keeps `record`: a new one without a `revision`, a change to the one read at `revision` with it. Answers its
    /// revision.
    ///
    /// # Errors
    ///
    /// [`Error::BadRecord`] when it has no id, or its parent is not there, cannot hold it, or is inside it.
    /// [`Error::Taken`], [`Error::Changed`] and [`Error::Database`].
    pub fn save(&self, record: &Record, revision: Option<i64>) -> Result<i64, Error> {
        self.store.write(|tx| {
            self.check(tx, record)?;
            let tables = &self.tables;
            match record {
                Record::Folder(row) => write(tx, &tables.folders, &row.id, row, revision),
                Record::Host(row) => write(tx, &tables.hosts, &row.id, row, revision),
                Record::Connection(row) => write(tx, &tables.connections, &row.id, row, revision),
                Record::Profile(row) => write(tx, &tables.profiles, &row.id, row, revision),
                Record::Source(row) => write(tx, &tables.sources, &row.id, row, revision),
            }
        })
    }

    /// Removes a record. What was in a folder or a host moves to where that was, and a connection that used the host's
    /// address keeps it as its own; `with_contents` removes all of it instead. What was kept from an app with the folder or
    /// the host is then kept from it one by one.
    ///
    /// # Errors
    ///
    /// [`Error::NotThere`] and [`Error::Database`].
    pub fn remove(&self, kind: Kind, id: &str, with_contents: bool) -> Result<(), Error> {
        let key = [Cell::from(id)];
        self.store.write(|tx| {
            let tables = &self.tables;
            let gone = match kind {
                Kind::Folder => {
                    if with_contents {
                        self.empty_folder(tx, id)?;
                    } else if let Some(folder) = tx.get(&tables.folders, &key)? {
                        self.deny_inside(tx, id)?;
                        self.move_out(tx, id, folder.row.parent.as_deref(), None)?;
                    }
                    tx.delete(&tables.folders, &key)?
                }
                Kind::Host => {
                    if with_contents {
                        tx.delete_where(&tables.connections, &Filter::eq("parent", id))?;
                    } else if let Some(host) = tx.get(&tables.hosts, &key)? {
                        self.deny_inside(tx, id)?;
                        let (parent, address) = (host.row.parent, host.row.address);
                        self.move_out(tx, id, parent.as_deref(), address.as_deref())?;
                    }
                    tx.delete(&tables.hosts, &key)?
                }
                Kind::Connection => tx.delete(&tables.connections, &key)?,
                Kind::Profile => tx.delete(&tables.profiles, &key)?,
                Kind::Source => tx.delete(&tables.sources, &key)?,
            };
            if !gone {
                return Err(Error::NotThere(name_of(kind)));
            }
            self.unshare_what_is_gone(tx)
        })
    }

    /// Takes back every share of something that is there no more.
    fn unshare_what_is_gone(&self, tx: &mut RecordTx<'_>) -> Result<(), Error> {
        let tables = &self.tables;
        for share in all(tx, &tables.shares, &Order::by_key())? {
            if let Some(record) = &share.record
                && !self.can_be_shared(tx, record)?
            {
                tx.delete(&tables.shares, &[Cell::from(share.id.as_str())])?;
            }
        }
        Ok(())
    }

    /// Whether a folder, a host or a connection has this id.
    fn can_be_shared(&self, tx: &mut RecordTx<'_>, record: &str) -> Result<bool, Error> {
        let (tables, key) = (&self.tables, [Cell::from(record)]);
        Ok(tx.get(&tables.connections, &key)?.is_some()
            || tx.get(&tables.folders, &key)?.is_some()
            || tx.get(&tables.hosts, &key)?.is_some())
    }

    /// Remembers an opening, unless the person chose not to. Only the newest hundred are kept.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn opened(&self, opening: &Opening) -> Result<(), Error> {
        self.store.write(|tx| {
            if !self.read_choices(tx)?.keep_history {
                return Ok(());
            }
            let openings = &self.tables.openings;
            tx.put(openings, opening)?;
            let newest = Query::table(openings).order(newest()).limit(REMEMBERED);
            tx.delete_where(openings, &Filter::in_query("id", newest).not())?;
            Ok(())
        })
    }

    /// Says how the opening `id` went. One that is not remembered is left at that.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn went(&self, id: &str, outcome: &str) -> Result<(), Error> {
        self.store.write(|tx| {
            let how = [("outcome", Expr::value(outcome))];
            tx.update_where(&self.tables.openings, &Filter::eq("id", id), &how)?;
            Ok(())
        })
    }

    /// What was opened, the newest first.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn history(&self) -> Result<Vec<Opening>, Error> {
        self.store
            .read(|tx| all(tx, &self.tables.openings, &newest()))
    }

    /// Forgets what was opened.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn clear_history(&self) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.delete_all(&self.tables.openings)?;
            Ok(())
        })
    }

    /// What the person chose.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn choices(&self) -> Result<Choices, Error> {
        self.store.read(|tx| self.read_choices(tx))
    }

    /// Keeps what the person chose.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn choose(&self, choices: &Choices) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.put_at(&self.tables.choices, &only(), choices)?;
            Ok(())
        })
    }

    /// Takes over what [`import`](crate::import) read, all of it or nothing. What is there already stays as it is, so
    /// taking a file over twice changes nothing. Answers how many records and openings were new.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn take_over(&self, import: &Import) -> Result<u64, Error> {
        self.store.write(|tx| {
            let tables = &self.tables;
            let mut new = 0;
            for record in &import.records {
                new += u64::from(match record {
                    Record::Folder(row) => add(tx, &tables.folders, &row.id, row)?,
                    Record::Host(row) => add(tx, &tables.hosts, &row.id, row)?,
                    Record::Connection(row) => add(tx, &tables.connections, &row.id, row)?,
                    Record::Profile(row) => add(tx, &tables.profiles, &row.id, row)?,
                    Record::Source(row) => add(tx, &tables.sources, &row.id, row)?,
                });
            }
            for opening in &import.openings {
                new += u64::from(add(tx, &tables.openings, &opening.id, opening)?);
            }
            if tx.get(&tables.choices, &only())?.is_none() {
                tx.put_at(&tables.choices, &only(), &import.choices)?;
            }
            tx.delete_all(&tables.leftovers)?;
            for leftover in &import.leftovers {
                tx.insert_assigned(&tables.leftovers, leftover)?;
            }
            Ok(new)
        })
    }

    /// Keeps all of these new records, or none of them. One whose folder or host is neither among them nor kept goes
    /// to the top. Answers how many were kept.
    ///
    /// # Errors
    ///
    /// [`Error::BadRecord`] when one has no id, or a folder among them is inside itself; [`Error::Taken`] when an id is
    /// there already; [`Error::Database`].
    pub fn take(&self, records: &[Record]) -> Result<u64, Error> {
        let mut folders = HashMap::new();
        let mut hosts = HashSet::new();
        for record in records {
            match record {
                Record::Folder(row) => {
                    folders.insert(row.id.as_str(), row.parent.as_deref());
                }
                Record::Host(row) => {
                    hosts.insert(row.id.as_str());
                }
                _ => {}
            }
        }
        if folders.keys().any(|id| hosts.contains(id)) {
            return Err(Error::Taken);
        }
        if circle(&folders) {
            return Err(Error::BadRecord(
                "a folder cannot be inside itself".to_owned(),
            ));
        }
        self.store.write(|tx| {
            let tables = &self.tables;
            for record in records {
                let mut record = record.clone();
                let (parent, holds_hosts) = match &mut record {
                    Record::Folder(row) => (Some(&mut row.parent), false),
                    Record::Host(row) => (Some(&mut row.parent), false),
                    Record::Connection(row) => (Some(&mut row.parent), true),
                    Record::Profile(_) | Record::Source(_) => (None, false),
                };
                if let Some(parent) = parent
                    && let Some(named) = parent.as_deref()
                {
                    let key = [Cell::from(named)];
                    let there = folders.contains_key(named)
                        || tx.get(&tables.folders, &key)?.is_some()
                        || holds_hosts
                            && (hosts.contains(named) || tx.get(&tables.hosts, &key)?.is_some());
                    if !there {
                        *parent = None;
                    }
                }
                let id = match &record {
                    Record::Folder(row) => &row.id,
                    Record::Host(row) => &row.id,
                    Record::Connection(row) => &row.id,
                    Record::Profile(row) => &row.id,
                    Record::Source(row) => &row.id,
                };
                if id.is_empty() {
                    return Err(Error::BadRecord("a record needs an id".to_owned()));
                }
                if self.is_taken(tx, &record)? {
                    return Err(Error::Taken);
                }
                match &record {
                    Record::Folder(row) => write(tx, &tables.folders, id, row, None)?,
                    Record::Host(row) => write(tx, &tables.hosts, id, row, None)?,
                    Record::Connection(row) => write(tx, &tables.connections, id, row, None)?,
                    Record::Profile(row) => write(tx, &tables.profiles, id, row, None)?,
                    Record::Source(row) => write(tx, &tables.sources, id, row, None)?,
                };
            }
            Ok(records.len() as u64)
        })
    }

    /// What the last import could not take over, in the file's order.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn leftovers(&self) -> Result<Vec<Leftover>, Error> {
        self.store
            .read(|tx| all(tx, &self.tables.leftovers, &Order::by_key()))
    }

    /// Forgets them, once the person has seen them.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn clear_leftovers(&self) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.delete_all(&self.tables.leftovers)?;
            Ok(())
        })
    }

    /// The key the person trusts `machine` by. A machine that proves another is not the one they meant.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn trusted(&self, machine: &str) -> Result<Option<Trusted>, Error> {
        self.store.read(|tx| {
            let kept = tx.get(&self.tables.trusted, &[Cell::from(machine)])?;
            Ok(kept.map(|kept| kept.row))
        })
    }

    /// Every machine the person trusts, by its address.
    ///
    /// # Errors
    ///
    /// [`Error::Database`].
    pub fn all_trusted(&self) -> Result<Vec<Trusted>, Error> {
        self.store
            .read(|tx| all(tx, &self.tables.trusted, &Order::by_key()))
    }

    /// Trusts a machine from now on.
    ///
    /// # Errors
    ///
    /// [`Error::Changed`] when it is trusted by another key: that one is to be forgotten first, which only a person
    /// does. [`Error::Database`].
    pub fn trust(&self, machine: &Trusted) -> Result<(), Error> {
        self.store.write(|tx| {
            let key = [Cell::from(machine.machine.as_str())];
            match tx.get(&self.tables.trusted, &key)? {
                Some(known) if known.row.fingerprint == machine.fingerprint => Ok(()),
                Some(_) => Err(Error::Changed),
                None => {
                    tx.insert(&self.tables.trusted, machine)?;
                    Ok(())
                }
            }
        })
    }

    /// Trusts `machine` no longer: the next time it is a stranger.
    ///
    /// # Errors
    ///
    /// [`Error::NotThere`] and [`Error::Database`].
    pub fn forget(&self, machine: &str) -> Result<(), Error> {
        self.store.write(|tx| {
            if tx.delete(&self.tables.trusted, &[Cell::from(machine)])? {
                Ok(())
            } else {
                Err(Error::NotThere("machine"))
            }
        })
    }

    fn read_choices(&self, tx: &mut RecordTx<'_>) -> Result<Choices, Error> {
        let kept = tx.get(&self.tables.choices, &only())?;
        Ok(kept.map(|kept| kept.row).unwrap_or_default())
    }

    /// Whether `record` may be kept: it has an id, no folder and host share one, and its parent is there and not inside
    /// it.
    fn check(&self, tx: &mut RecordTx<'_>, record: &Record) -> Result<(), Error> {
        let (id, parent) = match record {
            Record::Folder(row) => (&row.id, row.parent.as_deref()),
            Record::Host(row) => (&row.id, row.parent.as_deref()),
            Record::Connection(row) => (&row.id, row.parent.as_deref()),
            Record::Profile(row) => (&row.id, None),
            Record::Source(row) => (&row.id, None),
        };
        if id.is_empty() {
            return Err(Error::BadRecord("a record needs an id".to_owned()));
        }
        if self.is_taken(tx, record)? {
            return Err(Error::Taken);
        }
        let Some(parent) = parent else {
            return Ok(());
        };
        if matches!(record, Record::Connection(_))
            && tx.get(&self.tables.hosts, &[Cell::from(parent)])?.is_some()
        {
            return Ok(());
        }
        let mut seen = HashSet::new();
        let mut at = Some(parent.to_owned());
        while let Some(folder) = at {
            if folder == *id && matches!(record, Record::Folder(_)) {
                return Err(Error::BadRecord(
                    "a folder cannot be inside itself".to_owned(),
                ));
            }
            let Some(kept) = tx.get(&self.tables.folders, &[Cell::from(folder.as_str())])? else {
                return Err(Error::BadRecord(
                    "the folder it is in is not there".to_owned(),
                ));
            };
            if !seen.insert(folder) {
                break;
            }
            at = kept.row.parent;
        }
        Ok(())
    }

    /// Moves everything in the folder or host `from` to `into`; a connection without an address gets `address`.
    fn move_out(
        &self,
        tx: &mut RecordTx<'_>,
        from: &str,
        into: Option<&str>,
        address: Option<&str>,
    ) -> Result<(), Error> {
        let tables = &self.tables;
        let inside = Filter::eq("parent", from);
        if let Some(address) = address {
            let without = inside.clone().and(Filter::is_null("address"));
            let its_own = [("address", Expr::value(address))];
            tx.update_where(&tables.connections, &without, &its_own)?;
        }
        let into = [("parent", into.map_or_else(Expr::null, Expr::value))];
        tx.update_where(&tables.folders, &inside, &into)?;
        tx.update_where(&tables.hosts, &inside, &into)?;
        tx.update_where(&tables.connections, &inside, &into)?;
        Ok(())
    }

    /// Denies what the folder or host `id` is denied on each thing in it.
    fn deny_inside(&self, tx: &mut RecordTx<'_>, id: &str) -> Result<(), Error> {
        let tables = &self.tables;
        let denied: Vec<_> = tx
            .find(
                &tables.shares,
                &Filter::eq("record", id),
                &Order::by_key(),
                usize::MAX,
            )?
            .into_iter()
            .map(|share| share.row)
            .filter(|share| share.denied)
            .collect();
        if denied.is_empty() {
            return Ok(());
        }
        let (inside, order) = (Filter::eq("parent", id), Order::by_key());
        let folders = tx.find(&tables.folders, &inside, &order, usize::MAX)?;
        let hosts = tx.find(&tables.hosts, &inside, &order, usize::MAX)?;
        let connections = tx.find(&tables.connections, &inside, &order, usize::MAX)?;
        let within = folders.into_iter().map(|kept| kept.row.id);
        let within = within.chain(hosts.into_iter().map(|kept| kept.row.id));
        for record in within.chain(connections.into_iter().map(|kept| kept.row.id)) {
            for share in &denied {
                let mut share = share.clone();
                share.id = crate::new_id();
                share.record = Some(record.clone());
                tx.put(&tables.shares, &share)?;
            }
        }
        Ok(())
    }

    /// Whether another kind of what can be shared has the id of `record`: a share and a parent name it by that alone.
    fn is_taken(&self, tx: &mut RecordTx<'_>, record: &Record) -> Result<bool, Error> {
        let tables = &self.tables;
        let (id, own) = match record {
            Record::Folder(row) => (&row.id, Kind::Folder),
            Record::Host(row) => (&row.id, Kind::Host),
            Record::Connection(row) => (&row.id, Kind::Connection),
            Record::Profile(_) | Record::Source(_) => return Ok(false),
        };
        let key = [Cell::from(id.as_str())];
        Ok(
            (own != Kind::Folder && tx.get(&tables.folders, &key)?.is_some())
                || (own != Kind::Host && tx.get(&tables.hosts, &key)?.is_some())
                || (own != Kind::Connection && tx.get(&tables.connections, &key)?.is_some()),
        )
    }

    /// Removes everything in the folder `id`, what the folders in it hold included.
    fn empty_folder(&self, tx: &mut RecordTx<'_>, id: &str) -> Result<(), Error> {
        let tables = &self.tables;
        let mut seen = HashSet::new();
        let mut next = vec![id.to_owned()];
        while let Some(folder) = next.pop() {
            let inside = Filter::eq("parent", folder.as_str());
            if !seen.insert(folder) {
                continue;
            }
            let hosts = Query::table(&tables.hosts).filter(inside.clone());
            tx.delete_where(&tables.connections, &Filter::in_query("parent", hosts))?;
            tx.delete_where(&tables.connections, &inside)?;
            tx.delete_where(&tables.hosts, &inside)?;
            let folders = tx.find(&tables.folders, &inside, &Order::by_key(), usize::MAX)?;
            next.extend(folders.into_iter().map(|folder| folder.row.id));
        }
        seen.remove(id);
        tx.delete_where(&tables.folders, &Filter::in_list("id", seen))?;
        Ok(())
    }
}

/// Whether some of these folders, each with the one it is in, are inside themselves. Each is walked once.
fn circle(folders: &HashMap<&str, Option<&str>>) -> bool {
    let mut outside = HashSet::new();
    folders.keys().any(|start| {
        let mut walked = HashSet::new();
        let mut at = Some(*start);
        while let Some(folder) = at.filter(|folder| !outside.contains(folder)) {
            if !walked.insert(folder) {
                return true;
            }
            at = folders.get(folder).copied().flatten();
        }
        outside.extend(walked);
        false
    })
}

/// The key of the one row of [`Choices`].
fn only() -> [Cell; 1] {
    [Cell::from(1_i64)]
}

fn newest() -> Order {
    Order::desc("at").then_desc("id")
}

fn name_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Folder => "folder",
        Kind::Host => "host",
        Kind::Connection => "connection",
        Kind::Profile => "profile",
        Kind::Source => "source",
    }
}

fn all<T: FromWalk>(
    tx: &mut RecordTx<'_>,
    table: &Table<T>,
    order: &Order,
) -> Result<Vec<T>, Error> {
    let stored: Vec<Stored<T>> = tx.find(table, &Filter::all(), order, usize::MAX)?;
    Ok(stored.into_iter().map(|stored| stored.row).collect())
}

fn read<T: FromWalk>(
    tx: &mut RecordTx<'_>,
    table: &Table<T>,
    record: impl Fn(T) -> Record,
    into: &mut Vec<Kept>,
) -> Result<(), Error> {
    let order = Order::asc("name").then_asc("id");
    let stored = tx.find(table, &Filter::all(), &order, usize::MAX)?;
    into.extend(stored.into_iter().map(|stored| Kept {
        revision: stored.revision,
        record: record(stored.row),
    }));
    Ok(())
}

fn write<T: Walk>(
    tx: &mut RecordTx<'_>,
    table: &Table<T>,
    id: &str,
    row: &T,
    revision: Option<i64>,
) -> Result<i64, Error> {
    let (written, refused) = match revision {
        None => (tx.insert(table, row), Error::Taken),
        Some(revision) => (
            tx.update_if(table, &[Cell::from(id)], revision, row),
            Error::Changed,
        ),
    };
    written.map_err(|error| {
        if error.kind() == ErrorKind::Conflict {
            refused
        } else {
            error.into()
        }
    })
}

fn add<T: Walk + FromWalk>(
    tx: &mut RecordTx<'_>,
    table: &Table<T>,
    id: &str,
    row: &T,
) -> Result<bool, Error> {
    if tx.get(table, &[Cell::from(id)])?.is_some() {
        return Ok(false);
    }
    tx.insert(table, row)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`Choices`] as version 1 kept them.
    #[derive(ToValue, FromValue, Schema)]
    struct First {
        #[map(default = true)]
        keep_history: bool,
        unlock: Option<String>,
        lock_with_system: Option<bool>,
    }

    #[test]
    fn a_collection_of_version_1_opens_with_what_it_held() {
        let folder = tempfile::tempdir().expect("a folder");
        let place = || Location::file(&folder.path().join("collection.sqlite3"));
        let tables = Tables::new();
        let first = Table::new::<First>("choices").key_column("only", ColumnKind::Int);
        let schema = RecordSchema::builder("bohio_app_collection", 1)
            .table(&tables.folders)
            .table(&tables.hosts)
            .table(&tables.connections)
            .table(&tables.profiles)
            .table(&tables.sources)
            .table(&tables.openings)
            .table(&first)
            .table(&tables.leftovers)
            .table(&tables.trusted)
            .build()
            .expect("a schema");
        let database = Database::builder(place()).open().expect("it opens");
        let store = Store::with_database(database, &schema).expect("it is made");
        let chosen = First {
            keep_history: false,
            unlock: Some("start".to_owned()),
            lock_with_system: Some(true),
        };
        store
            .write(|tx| tx.put_at(&first, &only(), &chosen).map(drop))
            .expect("it is kept");
        drop(store);

        let mut expected = Choices {
            keep_history: false,
            unlock: Some("start".to_owned()),
            lock_with_system: Some(true),
            ..Choices::default()
        };
        let collection = Collection::open(place()).expect("it opens again");
        assert_eq!(collection.choices().expect("it reads"), expected);
        expected.terminal_size = Some(16);
        expected.look = Some("paper".to_owned());
        expected.shortcuts = Some([("full".to_owned(), "F10".to_owned())].into());
        collection.choose(&expected).expect("chosen");
        assert_eq!(collection.choices().expect("it reads"), expected);
    }
}
