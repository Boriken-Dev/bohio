//! The tools: their descriptions and what each does.

use alloc::collections::BTreeMap;
use core::sync::atomic::AtomicBool;
use core::time::Duration;

use guacara_api::guatiao::{Alloc, FromValue, List, Map, Secret, ToValue, Value};
use guacara_api::{
    Caller, Listing, LockState, Looking, Outcome, Place, Placing, Reference, Writing,
};
use guatiao_serde::Presentation;

use super::{Reply, Server};
use crate::agents::names_whole;
use crate::inject::{
    Binding, Ended, FieldSpec, ResolveError, Resolved, Source, Stream, Target, build_fields,
    launch, resolve,
};
use crate::view::{ItemOut, PlaceOut, without_username};
use crate::{AgentSettings, Error, RunPolicy, field_of};

pub(super) struct Def {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) schema: &'static str,
    pub(super) read_only: bool,
}

/// What `use_secret` takes.
pub(super) const USE_SCHEMA: &str = r#"{"type":"object","properties":{"program":{"type":"string"},"args":{"type":"array","items":{"type":"string"}},"env":{"type":"object","additionalProperties":{"type":"string"},"description":"NAME to secret:<instance>/<item>#<field>"},"stdin":{"type":"string","description":"A reference."},"files":{"type":"object","additionalProperties":{"type":"string"}},"timeout_seconds":{"type":"integer","minimum":1,"maximum":600},"purpose":{"type":"string"}},"required":["program"]}"#;

const DEFS: [Def; 9] = [
    Def {
        name: "list_instances",
        description: "The configured instances (stores of secrets) and whether each is locked. Never holds a value.",
        schema: r#"{"type":"object","properties":{"purpose":{"type":"string","description":"Why the secret is needed, for a later audit."}}}"#,
        read_only: true,
    },
    Def {
        name: "state",
        description: "Whether one instance is locked. A locked instance needs a person; this server never prompts.",
        schema: r#"{"type":"object","properties":{"instance":{"type":"string"},"purpose":{"type":"string"}},"required":["instance"]}"#,
        read_only: true,
    },
    Def {
        name: "list_items",
        description: "The items of an instance, optionally filtered: names, kinds, field names and places, never a value.",
        schema: r#"{"type":"object","properties":{"instance":{"type":"string"},"query":{"type":"string","description":"Text in an item's id, title or host."},"host":{"type":"string","description":"Exactly this host name."},"under":{"type":"string","description":"Only items in this place, as list_places names it (Work/Servers; \\/ for a slash inside a name; / is the top)."},"deep":{"type":"boolean","description":"With under, also the items in every place beneath it."},"purpose":{"type":"string"}},"required":["instance"]}"#,
        read_only: true,
    },
    Def {
        name: "list_places",
        description: "The folders, collections and other places an instance keeps items in, each with how many items sit directly in it and whether an item may be put there. A reference never names a place.",
        schema: r#"{"type":"object","properties":{"instance":{"type":"string"},"under":{"type":"string","description":"Only the places beneath this one; the top when absent."},"deep":{"type":"boolean","description":"Every place beneath, not only those directly in it."},"purpose":{"type":"string"}},"required":["instance"]}"#,
        read_only: true,
    },
    Def {
        name: "look_item",
        description: "One item as it stands: its fields' names and kinds, hosts and revision, never a value.",
        schema: r#"{"type":"object","properties":{"reference":{"type":"string","description":"secret:<instance>/<item>"},"purpose":{"type":"string"}},"required":["reference"]}"#,
        read_only: true,
    },
    Def {
        name: "add_item",
        description: "Make a new item, where the host lets agents write (agents.write names the instance). hosts are refused unless the host's agents.hosts is on. Each field takes its value from exactly one of: reference (another secret, read inside the server; when the host lets agents read some secrets, only one of those), generate (a new random value, never returned), public (text that is not a secret) or value (a plain secret value, refused unless the host's agents.accept_values is on).",
        schema: r#"{"type":"object","properties":{"instance":{"type":"string"},"item":{"type":"string","description":"The new item's id; the provider names it when absent."},"title":{"type":"string"},"kind":{"type":"string"},"hosts":{"type":"array","items":{"type":"string"}},"places":{"type":"array","items":{"type":"string"},"description":"The places the item sits in (Work/Servers; \\/ for a slash inside a name); an empty list is the top."},"fields":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"reference":{"type":"string"},"generate":{"type":"object","properties":{"length":{"type":"integer","minimum":1,"maximum":4096},"charset":{"type":"string","description":"alnum (default), alpha, lower, upper, digits, hex, symbols, or the characters themselves."}}},"public":{"type":"string"},"value":{"type":"string"}},"required":["name"]}},"purpose":{"type":"string"}},"required":["instance"]}"#,
        read_only: false,
    },
    Def {
        name: "update_item",
        description: "Change an item that is there, where the host lets agents write (agents.write names the instance or the item, by its exact id); hosts as in add_item, fields as in add_item (a field not named stays as it is), drop takes fields away, places replaces the places it sits in, expect is the revision the change replaces.",
        schema: r#"{"type":"object","properties":{"instance":{"type":"string"},"item":{"type":"string"},"title":{"type":"string"},"kind":{"type":"string"},"hosts":{"type":"array","items":{"type":"string"}},"places":{"type":"array","items":{"type":"string"}},"fields":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"reference":{"type":"string"},"generate":{"type":"object","properties":{"length":{"type":"integer","minimum":1,"maximum":4096},"charset":{"type":"string"}}},"public":{"type":"string"},"value":{"type":"string"}},"required":["name"]}},"drop":{"type":"array","items":{"type":"string"}},"expect":{"type":"string"},"purpose":{"type":"string"}},"required":["instance","item"]}"#,
        read_only: false,
    },
    Def {
        name: "use_secret",
        description: "Run a program with secrets handed to it, without reading them: env maps variable names to references, stdin is a reference written to the program's input, files maps variable names to references (the variable holds the path of a private file removed afterwards). Output comes back with every value replaced by ****, bounded in size; that guards against accidents, not against a program that sends a value away or prints it in another form. Which programs may run is the host's policy (agents.run, agents.programs), and with an allowlist so are the variables env and files may set (agents.variables). Allowing a program allows everything its arguments can make it do.",
        schema: USE_SCHEMA,
        read_only: false,
    },
    Def {
        name: "read_secret",
        description: "A secret's value, only where the host allows revealing it to agents (agents.reveal); otherwise refused, and use_secret is the way.",
        schema: r#"{"type":"object","properties":{"reference":{"type":"string","description":"secret:<instance>/<item>#<field>"},"purpose":{"type":"string"}},"required":["reference"]}"#,
        read_only: true,
    },
];

/// The most bytes kept of each of a program's outputs.
const OUTPUT_LIMIT: usize = 64 * 1024;
/// The most items `list_items` answers.
const ITEM_LIMIT: usize = 500;
/// How long `use_secret` lets a program run when it says nothing, and the most it lets it.
const DEFAULT_SECONDS: u64 = 60;
const MAX_SECONDS: u64 = 600;

pub(super) fn exists(name: &str) -> bool {
    DEFS.iter().any(|d| d.name == name)
}

/// The answer to `tools/list`.
pub(super) fn list() -> Value {
    listed(&DEFS)
}

pub(super) fn listed<'a>(defs: impl IntoIterator<Item = &'a Def>) -> Value {
    let mut tools = List::new();
    for def in defs {
        let mut tool = Map::new();
        tool.set("name", def.name);
        tool.set("description", def.description);
        let schema =
            guatiao_serde::text::json::from_str(def.schema, Alloc::rust(), Presentation::new())
                .unwrap_or_else(|_| Map::new().into());
        tool.set("inputSchema", schema);
        let mut hints = Map::new();
        hints.set("readOnlyHint", def.read_only);
        tool.set("annotations", hints);
        tools.push(tool);
    }
    let mut result = Map::new();
    result.set("tools", tools);
    result.into()
}

pub(super) fn call(server: &Server<'_>, caller: &Caller, name: &str, arguments: &Value) -> Reply {
    match name {
        "list_instances" => list_instances(server, caller),
        "state" => with(arguments, |a: InstanceArgs| state(server, caller, &a)),
        "list_items" => with(arguments, |a: ListArgs| list_items(server, caller, a)),
        "list_places" => with(arguments, |a: PlacesArgs| list_places(server, caller, &a)),
        "look_item" => with(arguments, |a: ReferenceArgs| look_item(server, caller, &a)),
        "add_item" => with(arguments, |a: WriteArgs| {
            write_item(server, caller, a, true)
        }),
        "update_item" => with(arguments, |a: WriteArgs| {
            write_item(server, caller, a, false)
        }),
        "use_secret" => with(arguments, |a: UseArgs| use_secret(server, caller, a)),
        "read_secret" => with(arguments, |a: ReferenceArgs| {
            read_secret(server, caller, &a)
        }),
        _ => failure("invalid", "no such tool"),
    }
}

pub(super) fn with<T: FromValue>(arguments: &Value, then: impl FnOnce(T) -> Reply) -> Reply {
    match T::from_value(arguments) {
        Ok(parsed) => then(parsed),
        Err(error) => failure(
            "invalid",
            &format!("the arguments do not fit the tool's input schema: {error}"),
        ),
    }
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct InstanceArgs {
    instance: String,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct ListArgs {
    instance: String,
    query: Option<String>,
    host: Option<String>,
    under: Option<String>,
    deep: bool,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct PlacesArgs {
    instance: String,
    under: Option<String>,
    deep: bool,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct ReferenceArgs {
    reference: String,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct GenerateArg {
    length: Option<u64>,
    charset: Option<String>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct FieldArg {
    name: String,
    reference: Option<String>,
    generate: Option<GenerateArg>,
    public: Option<String>,
    value: Option<Secret<String>>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
struct WriteArgs {
    instance: String,
    item: Option<String>,
    title: Option<String>,
    kind: Option<String>,
    hosts: Option<Vec<String>>,
    places: Option<Vec<String>>,
    fields: Vec<FieldArg>,
    drop: Vec<String>,
    expect: Option<String>,
}

#[derive(FromValue, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(super) struct UseArgs {
    program: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    stdin: Option<String>,
    timeout_seconds: Option<u64>,
}

fn reply(outcome: &str) -> Map {
    let mut body = Map::new();
    body.set("outcome", outcome);
    body
}

/// An answer that is not done, in the words of the library's outcomes (or `invalid` for arguments that do not fit).
pub(super) fn failure(outcome: &str, why: &str) -> Reply {
    let mut body = reply(outcome);
    body.set("why", why);
    Reply { body, error: true }
}

fn word(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Done => "done",
        Outcome::Missing => "missing",
        Outcome::Locked => "locked",
        Outcome::Unavailable => "unavailable",
        Outcome::Unreachable => "unreachable",
        Outcome::Waiting => "waiting",
        Outcome::Refused => "refused",
        Outcome::Conflict => "conflict",
        Outcome::NeedsInput => "needs_input",
        Outcome::Ambiguous => "ambiguous",
        Outcome::Unsupported => "unsupported",
        Outcome::Sealed => "sealed",
        _ => "unknown",
    }
}

/// A provider's answer that is not done; a locked one says a person is needed.
fn not_done(outcome: &Outcome, why: Option<&str>, needs_person: bool) -> Reply {
    let mut body = reply(word(outcome));
    let mut text = why.unwrap_or_default().to_owned();
    if needs_person || *outcome == Outcome::Locked {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str("A person has to unlock it: this server never prompts.");
        body.set("needs_person", true);
    }
    if !text.is_empty() {
        body.set("why", text);
    }
    Reply { body, error: true }
}

fn from_error(error: &Error) -> Reply {
    let outcome = match error {
        Error::UnknownInstance { .. } | Error::NoField { .. } => "missing",
        Error::ProviderUnavailable { .. } => "unavailable",
        Error::NotGiven { .. } => "locked",
        _ => "failed",
    };
    failure(outcome, &error.to_string())
}

fn from_resolve(error: ResolveError) -> Reply {
    match error {
        ResolveError::NotDone {
            reference,
            outcome,
            why,
            needs_person,
        } => {
            let mut reply = not_done(&outcome, why.as_deref(), needs_person);
            reply.body.set("reference", reference.to_string());
            reply
        }
        ResolveError::Failed { reference, error } => {
            let mut reply = from_error(&error);
            reply.body.set("reference", reference.to_string());
            reply
        }
        ResolveError::Invalid(why) => failure("invalid", &why),
    }
}

fn refused(why: &crate::Denied) -> Reply {
    failure("refused", &why.why)
}

/// The item of `reference`, held to its stored id, once `agents.reveal` was found to name it: an entry for one item
/// says nothing of an item the provider finds by another spelling.
fn held_to_its_id(
    server: &Server<'_>,
    caller: &Caller,
    reference: &Reference,
) -> Result<(), Reply> {
    if names_whole(&server.agents.reveal, reference.instance()) {
        return Ok(());
    }
    find(server, caller, reference.instance(), reference.item()).map_err(|mut reply| {
        reply.body.set("reference", reference.to_string());
        reply
    })
}

/// Whether `instance` holds an item whose stored id is exactly `item`; what to answer when it does not.
fn find(server: &Server<'_>, caller: &Caller, instance: &str, item: &str) -> Result<(), Reply> {
    match server.guacara.find(instance, item, caller) {
        Ok(looked) if looked.outcome.is_done() => Ok(()),
        Ok(looked) => Err(not_done(
            &looked.outcome,
            looked.why.as_deref(),
            looked.needs_person,
        )),
        Err(error) => Err(from_error(&error)),
    }
}

fn parse_reference(text: &str) -> Result<Reference, Reply> {
    text.parse::<Reference>()
        .map_err(|error| failure("invalid", &format!("not a reference: {error}")))
}

fn state_word(state: &LockState) -> &'static str {
    match state {
        LockState::Unlocked => "unlocked",
        LockState::Locked => "locked",
        _ => "unavailable",
    }
}

#[derive(ToValue)]
#[map(crate = ::guacara_api::guatiao)]
struct InstanceView {
    name: String,
    provider: String,
    title: Option<String>,
    state: Option<String>,
    why: Option<String>,
}

fn list_instances(server: &Server<'_>, caller: &Caller) -> Reply {
    let instances: Vec<InstanceView> = server
        .guacara
        .instances(caller)
        .into_iter()
        .map(|i| InstanceView {
            name: i.name,
            provider: i.provider,
            title: i.title,
            state: i.state.as_ref().map(|s| state_word(s).to_owned()),
            why: i.why,
        })
        .collect();
    let mut body = reply("done");
    set_view(&mut body, "instances", &instances);
    Reply { body, error: false }
}

/// Puts a described list in the document, or says it could not be.
fn set_view<T: ToValue>(body: &mut Map, key: &str, view: &T) {
    match view.to_value() {
        Ok(value) => body.set(key, value),
        Err(_) => body.set(key, Value::null()),
    }
}

fn state(server: &Server<'_>, caller: &Caller, args: &InstanceArgs) -> Reply {
    match server.guacara.state(&args.instance, caller) {
        Ok(lock) => {
            let mut body = reply("done");
            body.set("state", state_word(&lock.state));
            if let Some(why) = &lock.why {
                body.set("why", why.as_str());
            }
            if lock.state == LockState::Locked {
                body.set("needs_person", true);
            }
            Reply { body, error: false }
        }
        Err(error) => from_error(&error),
    }
}

fn list_items(server: &Server<'_>, caller: &Caller, args: ListArgs) -> Reply {
    let mut items = Vec::new();
    let mut after = None;
    let mut truncated = false;
    for _ in 0..1000 {
        let mut listing = Listing::default();
        listing.query.clone_from(&args.query);
        listing.host.clone_from(&args.host);
        listing.under = args.under.as_deref().map(Place::parse);
        listing.deep = args.deep;
        listing.after = after.take();
        listing.caller = caller.clone();
        let listed = match server.guacara.list(&args.instance, listing.clone()) {
            Ok(listed) => listed,
            Err(error) => return from_error(&error),
        };
        if !listed.outcome.is_done() {
            return not_done(&listed.outcome, listed.why.as_deref(), listed.needs_person);
        }
        let shown = listed
            .items
            .into_iter()
            .filter_map(|item| without_username(&listing, item));
        items.extend(shown.map(|item| ItemOut::from(&item)));
        if items.len() >= ITEM_LIMIT {
            items.truncate(ITEM_LIMIT);
            truncated = listed.next.is_some() || items.len() == ITEM_LIMIT;
            break;
        }
        match listed.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let mut body = reply("done");
    set_view(&mut body, "items", &items);
    if truncated {
        body.set("truncated", true);
    }
    Reply { body, error: false }
}

fn list_places(server: &Server<'_>, caller: &Caller, args: &PlacesArgs) -> Reply {
    let mut placing = Placing::new(caller.clone());
    placing.under = args.under.as_deref().map(Place::parse);
    placing.deep = args.deep;
    match server.guacara.places(&args.instance, placing) {
        Ok(placed) if placed.outcome.is_done() => {
            let places: Vec<PlaceOut> = placed.places.iter().map(PlaceOut::from).collect();
            let mut body = reply("done");
            set_view(&mut body, "places", &places);
            Reply { body, error: false }
        }
        Ok(placed) => not_done(&placed.outcome, placed.why.as_deref(), placed.needs_person),
        Err(error) => from_error(&error),
    }
}

fn look_item(server: &Server<'_>, caller: &Caller, args: &ReferenceArgs) -> Reply {
    let reference = match parse_reference(&args.reference) {
        Ok(reference) => reference,
        Err(reply) => return reply,
    };
    let mut looking = Looking::default();
    reference.item().clone_into(&mut looking.item);
    looking.caller = caller.clone();
    match server.guacara.look(reference.instance(), looking) {
        Ok(looked) if looked.outcome.is_done() => {
            let mut body = reply("done");
            if let Some(mut item) = looked.item {
                item.username = None;
                set_view(&mut body, "item", &ItemOut::from(&item));
            }
            Reply { body, error: false }
        }
        Ok(looked) => {
            let mut reply = not_done(&looked.outcome, looked.why.as_deref(), looked.needs_person);
            if !looked.matches.is_empty() {
                reply
                    .body
                    .set("matches", looked.matches.into_iter().collect::<List>());
            }
            reply
        }
        Err(error) => from_error(&error),
    }
}

fn write_item(server: &Server<'_>, caller: &Caller, args: WriteArgs, create: bool) -> Reply {
    if args.instance.is_empty() {
        return failure("invalid", "instance is required");
    }
    if !create && args.item.as_deref().is_none_or(str::is_empty) {
        return failure("invalid", "item is required");
    }
    let named = args.item.as_deref().filter(|_| !create);
    if let Err(denied) = server.agents.check_write(&args.instance, named) {
        return refused(&denied);
    }
    if args.hosts.is_some()
        && let Err(denied) = server.agents.check_hosts()
    {
        return refused(&denied);
    }
    let mut specs = Vec::new();
    let mut copied = Vec::new();
    for field in args.fields {
        let given = usize::from(field.reference.is_some())
            + usize::from(field.generate.is_some())
            + usize::from(field.public.is_some())
            + usize::from(field.value.is_some());
        if given != 1 {
            return failure(
                "invalid",
                &format!(
                    "the field {} needs exactly one of reference, generate, public and value",
                    field.name
                ),
            );
        }
        let source = if let Some(text) = &field.reference {
            let reference = match parse_reference(text) {
                Ok(reference) => reference,
                Err(reply) => return reply,
            };
            let allowed = &server.agents;
            if let Err(denied) = allowed.check_copy(reference.instance(), reference.item()) {
                return refused(&denied);
            }
            copied.push(reference.clone());
            Source::Reference(reference)
        } else if let Some(generate) = field.generate {
            Source::Generate {
                length: generate.length.and_then(|n| usize::try_from(n).ok()),
                charset: generate.charset,
            }
        } else if let Some(text) = field.public {
            Source::Public(text)
        } else if let Some(value) = field.value {
            if let Err(denied) = server.agents.check_value() {
                return refused(&denied);
            }
            Source::Value(value)
        } else {
            continue;
        };
        specs.push(FieldSpec {
            name: field.name,
            source,
        });
    }
    // What the settings name is the item stored under that id, not one the provider finds by another spelling.
    if let Some(item) = args.item.as_deref().filter(|_| !create)
        && let Err(reply) = find(server, caller, &args.instance, item)
    {
        return reply;
    }
    // While nothing may be read, a copy goes nowhere an agent reads, and its source needs no exact id.
    if !server.agents.reveal.iter().all(String::is_empty) {
        for reference in &copied {
            if let Err(reply) = held_to_its_id(server, caller, reference) {
                return reply;
            }
        }
    }
    let built = match build_fields(server.guacara, &specs, caller) {
        Ok(built) => built,
        Err(error) => return from_resolve(error),
    };
    let mut writing = Writing::default();
    writing.item = args.item;
    writing.title = args.title;
    writing.kind = args.kind;
    writing.hosts = args.hosts;
    writing.places = args
        .places
        .map(|places| places.iter().map(|text| Place::parse(text)).collect());
    writing.fields = built.fields;
    writing.drop = args.drop;
    writing.create_only = create;
    writing.expect = args.expect;
    writing.caller = caller.clone();
    match server.guacara.write(&args.instance, writing) {
        Ok(written) if written.outcome.is_done() => {
            let mut body = reply("done");
            if let Some(item) = &written.item {
                body.set("item", item.as_str());
            }
            if let Some(revision) = &written.revision {
                body.set("revision", revision.as_str());
            }
            if !built.generated.is_empty() {
                body.set(
                    "generated",
                    built
                        .generated
                        .iter()
                        .map(|(name, _)| name.as_str())
                        .collect::<List>(),
                );
            }
            Reply { body, error: false }
        }
        Ok(written) => {
            let mut reply = not_done(
                &written.outcome,
                written.why.as_deref(),
                written.needs_person,
            );
            if let Some(revision) = &written.revision {
                reply.body.set("revision", revision.as_str());
            }
            reply
        }
        Err(error) => from_error(&error),
    }
}

fn use_secret(server: &Server<'_>, caller: &Caller, args: UseArgs) -> Reply {
    run(server.agents, server.interrupt, args, |bindings| {
        resolve(server.guacara, bindings, caller)
    })
}

/// Runs the program `args` name, where `agents` allows it, with the values `resolve` gives.
pub(super) fn run(
    agents: &AgentSettings,
    interrupt: &AtomicBool,
    args: UseArgs,
    resolve: impl FnOnce(&[Binding]) -> Result<Resolved, ResolveError>,
) -> Reply {
    if args.program.is_empty() {
        return failure("invalid", "program is required");
    }
    let start = match agents.check_run(&args.program) {
        Ok(start) => start,
        Err(denied) => return refused(&denied),
    };
    for name in args.env.keys().chain(args.files.keys()) {
        if let Err(denied) = agents.check_variable(name) {
            return refused(&denied);
        }
    }
    let mut bindings = Vec::new();
    for (name, text) in args.env {
        match parse_reference(&text) {
            Ok(reference) => bindings.push(Binding {
                target: Target::Env(name),
                reference,
            }),
            Err(reply) => return reply,
        }
    }
    for (name, text) in args.files {
        match parse_reference(&text) {
            Ok(reference) => bindings.push(Binding {
                target: Target::File(name),
                reference,
            }),
            Err(reply) => return reply,
        }
    }
    if let Some(text) = args.stdin {
        match parse_reference(&text) {
            Ok(reference) => bindings.push(Binding {
                target: Target::Stdin,
                reference,
            }),
            Err(reply) => return reply,
        }
    }
    let resolved = match resolve(&bindings) {
        Ok(resolved) => resolved,
        Err(error) => return from_resolve(error),
    };
    let short = resolved.short_values();
    let seconds = args
        .timeout_seconds
        .unwrap_or(DEFAULT_SECONDS)
        .clamp(1, MAX_SECONDS);
    let mut program = crate::inject::Program::new(start, args.args);
    program.not_from_current_dir = agents.run == RunPolicy::Allowlist;
    program.timeout = Some(Duration::from_secs(seconds));
    let (mut out, mut err, mut over) = (Vec::new(), Vec::new(), false);
    let ended = {
        let mut sink = |stream: Stream, bytes: &[u8]| {
            let buffer = match stream {
                Stream::Out => &mut out,
                Stream::Err => &mut err,
            };
            let room = OUTPUT_LIMIT - buffer.len();
            buffer.extend_from_slice(&bytes[..bytes.len().min(room)]);
            over |= bytes.len() > room;
            !over
        };
        launch(&program, resolved, interrupt, &mut sink)
    };
    let ended = match ended {
        Ok(ended) => ended,
        Err(error) => return failure("unavailable", &error.to_string()),
    };
    let mut body = reply("done");
    match ended {
        Ended::Exited(code) => body.set("exit_status", i64::from(code)),
        Ended::TimedOut => body.set("timed_out", true),
        _ => body.set("stopped", true),
    }
    body.set("stdout", String::from_utf8_lossy(&out).into_owned());
    body.set("stderr", String::from_utf8_lossy(&err).into_owned());
    if over {
        body.set("output_limit_reached", true);
    }
    if short > 0 {
        body.set(
            "warning",
            "a value shorter than 4 bytes is not masked in the output",
        );
    }
    Reply { body, error: false }
}

fn read_secret(server: &Server<'_>, caller: &Caller, args: &ReferenceArgs) -> Reply {
    let reference = match parse_reference(&args.reference) {
        Ok(reference) => reference,
        Err(reply) => return reply,
    };
    let policy = server.agents;
    if let Err(denied) = policy.check_reveal(reference.instance(), reference.item()) {
        return refused(&denied);
    }
    if let Err(reply) = held_to_its_id(server, caller, &reference) {
        return reply;
    }
    let read = match server.guacara.resolve(&reference, caller) {
        Ok(read) => read,
        Err(error) => return from_error(&error),
    };
    if !read.outcome.is_done() {
        return not_done(&read.outcome, read.why.as_deref(), read.needs_person);
    }
    match field_of(&read, &reference) {
        Ok(field) => {
            let mut body = reply("done");
            body.set("field", field.name.as_str());
            body.set("value", field.value.expose().as_str());
            Reply { body, error: false }
        }
        Err(error) => from_error(&error),
    }
}
