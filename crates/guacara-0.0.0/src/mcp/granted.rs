//! The tools of an agent that asks with a key over HTTP: each is one request as any program with that key makes it, and what the
//! key may do decides. One that runs programs is there for a key whose settings say so.

use core::sync::atomic::AtomicBool;

use guacara_api::guatiao::{FromValue, Map, Secret, TryAsRef, Value};
use guacara_api::{
    Field, Listing, Looking, Outcome, Place, Read, Reading, Reference, Removing, Vaulting, Writing,
};
use guacara_link::Asking;

use super::tools::{Def, USE_SCHEMA, failure, listed, run, with};
use super::{Reply, Tools};
use crate::AgentSettings;
use crate::inject::{ResolveError, generate, resolve_with, value_of};

const INSTRUCTIONS: &str = "The vaults of secrets this key may use. An item is named by its whole id, <vault>/<item>, as list_items \
gives it. Prefer generate to a value of your own when you keep a new password, and do not read a value you do not need: a person \
may be asked about each read and each change, and sees what you asked for.";

const USE: Def = Def {
    name: "use_secret",
    description: "Run a program on the machine that holds the vaults, with secrets handed to it, without reading them: env maps variable names to references (secret:<vault>/<item>#<field>), stdin is a reference written to the program's input, files maps variable names to references (the variable holds the path of a private file removed afterwards). Output comes back with every value replaced by ****, bounded in size. Which programs may run and which variables may be set is that machine's to say (agents.run, agents.programs, agents.variables), and each value is read as this key may read it.",
    schema: USE_SCHEMA,
    read_only: false,
};

const DEFS: [Def; 7] = [
    Def {
        name: "list_vaults",
        description: "The vaults this key may know of, whether each can be read now and what may be done there.",
        schema: r#"{"type":"object","properties":{}}"#,
        read_only: true,
    },
    Def {
        name: "list_items",
        description: "The items this key may see, a page at a time: ids, titles, kinds and field names, never a value. next is what to pass as after for the page that follows.",
        schema: r#"{"type":"object","properties":{"query":{"type":"string","description":"Text in an item's id, title or host."},"host":{"type":"string","description":"Exactly this host name."},"under":{"type":"string","description":"Only items in this place (Work/Servers)."},"deep":{"type":"boolean","description":"With under, also what is beneath it."},"after":{"type":"string"},"limit":{"type":"integer","minimum":1}}}"#,
        read_only: true,
    },
    Def {
        name: "look_item",
        description: "One item as it stands: its fields' names and kinds, hosts and revision, never a value.",
        schema: r#"{"type":"object","properties":{"item":{"type":"string","description":"<vault>/<item>"}},"required":["item"]}"#,
        read_only: true,
    },
    Def {
        name: "read_secret",
        description: "The values of an item's fields; its main one when none is named. A person may be asked first.",
        schema: r#"{"type":"object","properties":{"item":{"type":"string","description":"<vault>/<item>"},"fields":{"type":"array","items":{"type":"string"}}},"required":["item"]}"#,
        read_only: true,
    },
    Def {
        name: "add_item",
        description: "Make a new item. Each field takes exactly one of generate (a new random value, never returned), public (text that is not a secret) or value (a secret).",
        schema: r#"{"type":"object","properties":{"item":{"type":"string","description":"<vault>/<new id>, or <vault>/ to have it named there."},"title":{"type":"string"},"kind":{"type":"string"},"hosts":{"type":"array","items":{"type":"string"}},"fields":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"generate":{"type":"object","properties":{"length":{"type":"integer","minimum":1,"maximum":4096},"charset":{"type":"string","description":"alnum (default), alpha, lower, upper, digits, hex, symbols, or the characters themselves."}}},"public":{"type":"string"},"value":{"type":"string"}},"required":["name"]}}},"required":["item"]}"#,
        read_only: false,
    },
    Def {
        name: "update_item",
        description: "Change an item that is there; fields as in add_item (one not named stays as it is), drop takes fields away, hosts replaces the ones it has, expect is the revision the change replaces.",
        schema: r#"{"type":"object","properties":{"item":{"type":"string","description":"<vault>/<item>"},"title":{"type":"string"},"kind":{"type":"string"},"hosts":{"type":"array","items":{"type":"string"}},"fields":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"generate":{"type":"object","properties":{"length":{"type":"integer","minimum":1,"maximum":4096},"charset":{"type":"string"}}},"public":{"type":"string"},"value":{"type":"string"}},"required":["name"]}},"drop":{"type":"array","items":{"type":"string"}},"expect":{"type":"string"}},"required":["item"]}"#,
        read_only: false,
    },
    Def {
        name: "remove_item",
        description: "Remove an item; expect is the revision that is removed.",
        schema: r#"{"type":"object","properties":{"item":{"type":"string","description":"<vault>/<item>"},"expect":{"type":"string"}},"required":["item"]}"#,
        read_only: false,
    },
];

/// The tools over `ask`, which answers a request with the model it asks for, or not at all.
pub(crate) struct Granted<'a, A> {
    pub(crate) ask: A,
    /// What it may run, if it may, and what ends that when it is raised.
    pub(crate) runs: Option<(AgentSettings, &'a AtomicBool)>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct ListArgs {
    query: Option<String>,
    host: Option<String>,
    under: Option<String>,
    deep: bool,
    after: Option<String>,
    limit: Option<u32>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct ItemArgs {
    item: String,
    fields: Vec<String>,
    expect: Option<String>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct Generate {
    length: Option<u64>,
    charset: Option<String>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct FieldArg {
    name: String,
    generate: Option<Generate>,
    public: Option<String>,
    value: Option<Secret<String>>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct WriteArgs {
    item: String,
    title: Option<String>,
    kind: Option<String>,
    hosts: Option<Vec<String>>,
    fields: Vec<FieldArg>,
    drop: Vec<String>,
    expect: Option<String>,
}

/// The field to keep, or why there is none.
fn field(asked: FieldArg) -> Result<Field, String> {
    let name = asked.name;
    let mut field = Field::new(&name, String::new());
    match (asked.generate, asked.public, asked.value) {
        (Some(new), None, None) => {
            let length = new.length.and_then(|length| usize::try_from(length).ok());
            let made = generate(length, new.charset.as_deref());
            field.value = made.map_err(|error| format!("field {name}: {error}"))?;
        }
        (None, Some(text), None) => {
            field.value = text.into();
            field.public = true;
        }
        (None, None, Some(value)) => field.value = value,
        _ => {
            return Err(format!(
                "the field {name} needs exactly one of generate, public and value"
            ));
        }
    }
    Ok(field)
}

impl<A: Fn(Asking) -> Option<Value>> Granted<'_, A> {
    /// The value `reference` names, read as every read of this key is.
    fn value(&self, reference: &Reference) -> Result<Secret<String>, ResolveError> {
        let mut reading = Reading::default();
        reading.item = format!("{}/{}", reference.instance(), reference.item());
        reading.fields = reference.field().map(str::to_owned).into_iter().collect();
        let answer = (self.ask)(Asking::read(reading));
        let read = answer
            .as_ref()
            .and_then(|answer| Read::from_value(answer).ok());
        let refused = || {
            let mut read = Read::of(Vec::new());
            read.outcome = Outcome::Refused;
            read.why = Some("nothing is granted to this key".to_owned());
            read
        };
        value_of(&read.unwrap_or_else(refused), reference)
    }

    fn ask(&self, asking: Asking) -> Reply {
        let answer = (self.ask)(asking);
        let Some(body) = answer.as_ref().and_then(TryAsRef::<Map>::try_as_ref) else {
            return failure("refused", "nothing is granted to this key");
        };
        let outcome = body.get("outcome").map(Outcome::from_value);
        Reply {
            body: body.clone(),
            error: !matches!(outcome, Some(Ok(Outcome::Done))),
        }
    }

    fn write(&self, args: WriteArgs, create: bool) -> Reply {
        if args.item.is_empty() {
            return failure("invalid", "item is required");
        }
        let fields: Result<Vec<_>, _> = args.fields.into_iter().map(field).collect();
        let mut writing = Writing::default();
        writing.fields = match fields {
            Ok(fields) => fields,
            Err(why) => return failure("invalid", &why),
        };
        writing.item = Some(args.item);
        writing.title = args.title;
        writing.kind = args.kind;
        writing.hosts = args.hosts;
        writing.drop = args.drop;
        writing.expect = args.expect;
        writing.create_only = create;
        self.ask(Asking::write(writing))
    }
}

impl<A: Fn(Asking) -> Option<Value>> Tools for Granted<'_, A> {
    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    fn list(&self) -> Value {
        listed(DEFS.iter().chain(self.runs.is_some().then_some(&USE)))
    }

    fn call(&self, name: &str, arguments: &Value, _: Option<&str>) -> Option<Reply> {
        Some(match name {
            "list_vaults" => self.ask(Asking::vaults(Vaulting::default())),
            "list_items" => with(arguments, |args: ListArgs| {
                let mut listing = Listing::default();
                listing.query = args.query;
                listing.host = args.host;
                listing.under = args.under.as_deref().map(Place::parse);
                listing.deep = args.deep;
                listing.after = args.after;
                listing.limit = args.limit;
                self.ask(Asking::list(listing))
            }),
            "look_item" => with(arguments, |args: ItemArgs| {
                let mut looking = Looking::default();
                looking.item = args.item;
                self.ask(Asking::look(looking))
            }),
            "read_secret" => with(arguments, |args: ItemArgs| {
                let mut reading = Reading::default();
                reading.item = args.item;
                reading.fields = args.fields;
                self.ask(Asking::read(reading))
            }),
            "add_item" => with(arguments, |args| self.write(args, true)),
            "update_item" => with(arguments, |args| self.write(args, false)),
            "remove_item" => with(arguments, |args: ItemArgs| {
                let mut removing = Removing::default();
                removing.item = args.item;
                removing.expect = args.expect;
                self.ask(Asking::remove(removing))
            }),
            "use_secret" => {
                let (agents, interrupt) = self.runs.as_ref()?;
                with(arguments, |args| {
                    run(agents, interrupt, args, |bindings| {
                        resolve_with(bindings, |reference| self.value(reference))
                    })
                })
            }
            _ => return None,
        })
    }
}
