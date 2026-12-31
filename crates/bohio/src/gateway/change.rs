//! Machines changed through a gateway: `bohio-machine-change/1`.
//!
//! The application keeps the machines, as a [`Keeper`]. The node does what must be alike for every application: it asks for the
//! right before anything else, hides each credential, puts those a peer left alone back, refuses to when what decides where they
//! are sent changed, and checks the values by their schema. A [`Keeper`] gets whole values and answers no credential to anybody.

use std::sync::Arc;

use bohio_client::relay::Relay;
use bohio_proto::gateway::change::{Act, Again, Invalid, KEPT, Kept, Kind, Outcome};
pub use bohio_proto::gateway::change::{Done, Holder, Tried};
use bohio_proto::gateway::is_id;
use bohio_proto::{Document, ErrorBody, ErrorCode};
use coqui_peer::PeerId;
use coqui_transport::Channel as _;
use coqui_transport::Failure;
use guatiao::schema::{
    SchemaRef, UnredactError, ValidationError, inline_refs, redact, unredact, validate_map,
};
use guatiao::{List, Map, TryAsRef, Value};
use guatiao_serde::SerdeValue;

use super::rights::{CHANGE_ACCESS, CHANGE_MACHINE, CHANGE_MACHINES, Role};
use super::{Context, NoWay, asked};

/// Keeps a gateway's machines and changes them for its peers ([`Gateway::keeper`](super::Gateway::keeper)).
///
/// Its methods run on the threads of the peers' streams and may take their time. The node calls none but [`Keeper::may`] before
/// that said yes.
pub trait Keeper: Send + Sync {
    /// Whether `peer` may do `act` now: [`CHANGE_MACHINE`] or [`CHANGE_ACCESS`] on `machine`, or [`CHANGE_MACHINES`], with the
    /// machine for one that is removed and without for one that is added.
    ///
    /// # Errors
    ///
    /// [`NoWay`] for a machine `peer` has not, as [`Gateway::offers`](super::Gateway::offers).
    fn may(&self, peer: &PeerId, machine: Option<&str>, act: &str) -> Result<bool, NoWay>;

    /// The kinds of machine that can be added. The default has none.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn kinds(&self) -> Result<Vec<Described>, No> {
        Err(No::Unsupported)
    }

    /// How `machine` is reached, its credentials as they are kept.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn kept(&self, machine: &str) -> Result<Settings, No>;

    /// Changes `machine`, which was in the state `change.revision`; the state it is in then.
    ///
    /// # Errors
    ///
    /// [`No`]; [`No::Changed`] when it is in another state.
    fn change(&self, peer: &PeerId, machine: &str, change: Edit) -> Result<Option<String>, No>;

    /// Adds a machine and answers its id. The default does not.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn add(&self, peer: &PeerId, new: New) -> Result<Done, No> {
        let _ = (peer, new);
        Err(No::Unsupported)
    }

    /// Removes `machine`, when it is in the state `revision`. The default does not.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn remove(&self, peer: &PeerId, machine: &str, revision: Option<&str>) -> Result<(), No> {
        let _ = (peer, machine, revision);
        Err(No::Unsupported)
    }

    /// Whether a machine of `kind` is reached with `values`, part by part. Nothing is kept. The default does not try.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn attempt(&self, peer: &PeerId, kind: &str, values: Value) -> Result<Vec<Tried>, No> {
        let _ = (peer, kind, values);
        Err(No::Unsupported)
    }

    /// Who has which role on `machine`. The default does not say.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn access(&self, machine: &str) -> Result<Vec<Holder>, No> {
        let _ = machine;
        Err(No::Unsupported)
    }

    /// Gives `who` the role `role` on `machine`, or takes theirs away. The default does not.
    ///
    /// # Errors
    ///
    /// [`No`].
    fn grant(&self, peer: &PeerId, machine: &str, who: &str, role: Option<Role>) -> Result<(), No> {
        let _ = (peer, machine, who, role);
        Err(No::Unsupported)
    }
}

/// A kind of machine and what describes its values.
///
/// The schema marks each credential (`x-sensitive`) and what decides where it is sent (`x-destination`); the node goes by these
/// marks. A credential kept by its name (`x-secret-name`) is no secret to the node: a [`Keeper`] whose schema has one asks
/// `guatiao::schema::destinations_changed` itself before it sends that credential to another place.
#[derive(Debug, Clone)]
pub struct Described {
    /// What names it.
    pub name: String,
    /// The guatiao schema of its values, which are a map. Peers see it whole, defaults and examples too, and a reference in it
    /// that cannot be put in its place (a kind that holds itself) is an error of each act that needs it.
    pub schema: Value,
}

/// How a machine is reached, as a [`Keeper`] keeps it.
#[derive(Clone)]
pub struct Settings {
    /// What a person calls it.
    pub name: String,
    /// Where it belongs, outermost first.
    pub group: Vec<String>,
    /// Its kind.
    pub kind: Described,
    /// Its values, credentials too.
    pub values: Value,
    /// Which state this is, for a [`Keeper`] that lets a change be made to one state only.
    pub revision: Option<String>,
}

impl core::fmt::Debug for Settings {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Settings")
            .field("name", &self.name)
            .field("kind", &self.kind.name)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// A change of a machine. `None` stays as it is.
pub struct Edit {
    /// The state it is made to: the one [`Keeper::kept`] answered a moment ago.
    pub revision: Option<String>,
    /// Another name.
    pub name: Option<String>,
    /// Another group. Where rights come from groups, the [`Keeper`] checks that `peer` may put a machine in this one:
    /// [`Keeper::may`] was asked about the machine alone.
    pub group: Option<Vec<String>>,
    /// Its values, whole and as its schema wants them.
    pub values: Option<Value>,
}

/// A machine to add.
pub struct New {
    /// The id it shall have.
    pub machine: Option<String>,
    /// What a person calls it.
    pub name: String,
    /// Where it belongs, outermost first. The [`Keeper`] checks that `peer` may add one there.
    pub group: Vec<String>,
    /// Its kind, one of [`Keeper::kinds`].
    pub kind: String,
    /// Its values, as the kind's schema wants them.
    pub values: Value,
}

/// Why a [`Keeper`] does not do an act. A text is for the peer and holds no credential.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum No {
    /// This gateway does not offer it.
    Unsupported,
    /// There is no such machine for this peer.
    Way(NoWay),
    /// The peer may not, for this reason: a group it has no right in.
    Denied(String),
    /// The machine is not in the state the change was made to any more.
    Changed,
    /// A machine with that id is there.
    Exists,
    /// A value does not do, for a reason its schema does not say.
    Invalid {
        /// Where it is, as `sources[db].host`.
        at: String,
        /// Why.
        why: String,
    },
    /// It failed.
    Failed(String),
}

impl From<No> for Outcome {
    fn from(no: No) -> Self {
        let (code, why) = match no {
            No::Unsupported => (
                ErrorCode::Unsupported,
                "this host does not offer that".to_owned(),
            ),
            No::Way(no) => return Self::Error(no.body()),
            No::Denied(why) => (ErrorCode::Denied, why),
            No::Changed => (
                ErrorCode::Changed,
                "the machine was changed meanwhile; read it again".to_owned(),
            ),
            No::Exists => (
                ErrorCode::Exists,
                "a machine with that id is there".to_owned(),
            ),
            No::Invalid { at, why } => return Self::Invalid(Invalid { at, why }),
            No::Failed(why) => (ErrorCode::Unavailable, why),
        };
        Self::Error(ErrorBody::new(code, why))
    }
}

/// Serves one `bohio-machine-change/1` stream.
pub(crate) fn serve(relay: &Arc<Relay>, context: &Context<'_>) {
    let Ok(Some(frame)) = relay.receive(Some(context.settings.proof_timeout)) else {
        return;
    };
    let outcome = answered(&frame, context).unwrap_or_else(|refusal| refusal);
    if let Outcome::Error(error) = &outcome {
        tracing::info!(peer = %context.peer, code = ?error.code, "a machine was not changed");
    }
    let frame = outcome.encode().or_else(|_| internal().encode());
    if let Ok(frame) = frame
        && matches!(relay.send(&frame), Err(Failure::Protocol))
        && let Ok(frame) = failed("the answer is larger than a message of this link").encode()
    {
        let _ = relay.send(&frame);
    }
}

fn internal() -> Outcome {
    failed("the gateway failed")
}

fn failed(why: &str) -> Outcome {
    Outcome::Error(ErrorBody::new(ErrorCode::Internal, why))
}

fn bad(why: &str) -> Outcome {
    Outcome::Error(ErrorBody::new(ErrorCode::BadRequest, why))
}

/// The keeper, once it said that the peer may do `act`.
struct Allowed<'a> {
    keeper: &'a dyn Keeper,
    peer: PeerId,
}

impl Allowed<'_> {
    /// What the application answers; a panic in its code is this request's error.
    fn ask<T>(&self, ask: impl FnOnce(&dyn Keeper) -> Result<T, No>) -> Result<T, Outcome> {
        asked(|| ask(self.keeper))
            .map_err(Outcome::Error)?
            .map_err(Outcome::from)
    }
}

/// `Err` holds an answer too: one that says why nothing was done.
fn answered(frame: &[u8], context: &Context<'_>) -> Result<Outcome, Outcome> {
    let act = Act::decode(frame).map_err(|error| match error {
        bohio_proto::Error::Tag(_) => No::Unsupported.into(),
        _ => bad("the request cannot be read"),
    })?;
    let gateway = context.gate.get().map_err(Outcome::Error)?;
    let keeper = asked(|| gateway.keeper())
        .map_err(Outcome::Error)?
        .ok_or_else(|| Outcome::from(No::Unsupported))?;
    let (machine, right) = match &act {
        Act::Kinds | Act::Add(_) => (None, CHANGE_MACHINES),
        Act::Read(which) => (Some(&which.machine), CHANGE_MACHINE),
        Act::Change(change) => (Some(&change.machine), CHANGE_MACHINE),
        Act::Remove(remove) => (Some(&remove.machine), CHANGE_MACHINES),
        Act::Try(trial) => match &trial.machine {
            Some(machine) => (Some(machine), CHANGE_MACHINE),
            None => (None, CHANGE_MACHINES),
        },
        Act::Access(which) => (Some(&which.machine), CHANGE_ACCESS),
        Act::Grant(grant) => (Some(&grant.machine), CHANGE_ACCESS),
        _ => return Err(No::Unsupported.into()),
    };
    if machine.is_some_and(|id| !is_id(id)) {
        return Err(No::Way(NoWay::Unknown).into());
    }
    let peer = context.peer;
    let may = asked(|| keeper.may(&peer, machine.map(String::as_str), right))
        .map_err(Outcome::Error)?
        .map_err(|no| Outcome::Error(no.body()))?;
    if !may {
        return Err(Outcome::Error(ErrorBody::new(
            ErrorCode::Denied,
            format!("this peer does not hold the right `{right}`"),
        )));
    }
    let outcome = done(&Allowed { keeper, peer }, act)?;
    if let Outcome::Done(done) = &outcome {
        tracing::info!(%peer, machine = %done.machine, right, "a gateway's machine was changed");
    }
    Ok(outcome)
}

fn done(allowed: &Allowed<'_>, act: Act) -> Result<Outcome, Outcome> {
    let peer = allowed.peer;
    Ok(match act {
        Act::Kinds => Outcome::Kinds(
            allowed
                .ask(|keeper| keeper.kinds())?
                .into_iter()
                .map(|kind| told(kind.name, &inlined(&kind.schema)?))
                .collect::<Result<_, Outcome>>()?,
        ),
        Act::Read(which) => {
            let kept = allowed.ask(|keeper| keeper.kept(&which.machine))?;
            let schema = inlined(&kept.kind.schema)?;
            let values = redact(described(&schema)?, &kept.values, KEPT).map_err(|_| internal())?;
            Outcome::Kept(Box::new(Kept {
                machine: which.machine,
                name: kept.name,
                group: kept.group,
                kind: told(kept.kind.name, &schema)?,
                values: written(values)?,
                revision: kept.revision,
            }))
        }
        Act::Change(change) => {
            let kept = allowed.ask(|keeper| keeper.kept(&change.machine))?;
            // The credentials put back are those of this state, so the change is to it and no other.
            if change.revision.is_some() && change.revision != kept.revision {
                return Err(No::Changed.into());
            }
            let values = change
                .values
                .map(|values| whole(&kept.kind.schema, &values, &kept.values))
                .transpose()?;
            let edit = Edit {
                revision: kept.revision,
                name: change.name,
                group: change.group,
                values,
            };
            let revision = allowed.ask(|keeper| keeper.change(&peer, &change.machine, edit))?;
            Outcome::Done(Done {
                machine: change.machine,
                revision,
            })
        }
        Act::Add(add) => {
            if add.machine.as_deref().is_some_and(|id| !is_id(id)) {
                return Err(bad("that cannot be a machine's id"));
            }
            let schema = schema_of(allowed, &add.kind)?;
            let new = New {
                values: whole(&schema, &add.values, &Value::null())?,
                machine: add.machine,
                name: add.name,
                group: add.group,
                kind: add.kind,
            };
            Outcome::Done(allowed.ask(|keeper| keeper.add(&peer, new))?)
        }
        Act::Remove(remove) => {
            allowed
                .ask(|keeper| keeper.remove(&peer, &remove.machine, remove.revision.as_deref()))?;
            Outcome::Done(Done {
                machine: remove.machine,
                revision: None,
            })
        }
        Act::Try(trial) => {
            let (kind, values) = match (trial.machine, trial.kind) {
                (Some(machine), _) => {
                    let kept = allowed.ask(|keeper| keeper.kept(&machine))?;
                    let values = whole(&kept.kind.schema, &trial.values, &kept.values)?;
                    (kept.kind.name, values)
                }
                (None, Some(kind)) => {
                    let schema = schema_of(allowed, &kind)?;
                    let values = whole(&schema, &trial.values, &Value::null())?;
                    (kind, values)
                }
                (None, None) => return Err(bad("neither a machine nor a kind is named")),
            };
            Outcome::Tried(allowed.ask(|keeper| keeper.attempt(&peer, &kind, values))?)
        }
        Act::Access(which) => Outcome::Access(allowed.ask(|keeper| keeper.access(&which.machine))?),
        Act::Grant(grant) => {
            let role = match &grant.role {
                None => None,
                Some(name) => {
                    Some(Role::from_name(name).ok_or_else(|| bad("there is no such role"))?)
                }
            };
            allowed.ask(|keeper| keeper.grant(&peer, &grant.machine, &grant.who, role))?;
            Outcome::Done(Done {
                machine: grant.machine,
                revision: None,
            })
        }
        _ => return Err(No::Unsupported.into()),
    })
}

fn schema_of(allowed: &Allowed<'_>, kind: &str) -> Result<Value, Outcome> {
    allowed
        .ask(|keeper| keeper.kinds())?
        .into_iter()
        .find(|described| described.name == kind)
        .map(|described| described.schema)
        .ok_or_else(|| bad("this host adds no such kind of machine"))
}

/// What a peer sent, with the credentials it left alone from `kept`, as `schema` wants it.
fn whole(schema: &Value, sent: &Document, kept: &Value) -> Result<Value, Outcome> {
    let sent = sent
        .read::<SerdeValue>()
        .map_err(|_| bad("the values cannot be read"))?;
    let schema = inlined(schema)?;
    let schema = described(&schema)?;
    let values = unredact(schema, &sent, kept, KEPT).map_err(|error| match error {
        UnredactError::Refused(all) => Outcome::Again(
            all.into_iter()
                .map(|bound| Again {
                    at: bound.key,
                    by: bound.by,
                })
                .collect(),
        ),
        _ => bad("the values cannot be read"),
    })?;
    validate_map(schema, &values).map_err(|error| {
        Outcome::Invalid(match error {
            ValidationError::BadValue { key, expected, .. } => Invalid {
                at: key,
                why: format!("expected {expected}"),
            },
            ValidationError::UnknownOption { key, .. } => Invalid {
                at: key,
                why: "there is no such setting".to_owned(),
            },
            other => Invalid {
                at: String::new(),
                why: other.to_string(),
            },
        })
    })?;
    Ok(values)
}

/// The schema with no reference in it: behind one, no mark is seen and nothing is checked.
fn inlined(schema: &Value) -> Result<Value, Outcome> {
    let schema = inline_refs(schema).map_err(|_| internal())?;
    if refers(&schema, false) {
        tracing::warn!("the schema of a kind of machine refers to itself or to another document");
        return Err(failed(
            "this kind of machine is described in a way that cannot be served",
        ));
    }
    Ok(schema)
}

/// Whether a `$ref` is in `schema`, or in one of the schemas of a map from `names` to them.
fn refers(schema: &Value, names: bool) -> bool {
    if let Some(list) = TryAsRef::<List>::try_as_ref(schema) {
        return list.iter().any(|one| refers(one, false));
    }
    let Some(map) = TryAsRef::<Map>::try_as_ref(schema) else {
        return false;
    };
    map.iter().any(|entry| match entry.key() {
        _ if names => refers(entry.value(), false),
        "$ref" => true,
        // Values, not schemas.
        "default" | "const" | "examples" | "enum" => false,
        key => refers(
            entry.value(),
            matches!(key, "properties" | "patternProperties" | "dependentSchemas"),
        ),
    })
}

fn described(schema: &Value) -> Result<SchemaRef<'_>, Outcome> {
    SchemaRef::new(schema).ok_or_else(internal)
}

fn told(name: String, schema: &Value) -> Result<Kind, Outcome> {
    Ok(Kind {
        name,
        schema: written(schema.clone())?,
    })
}

fn written(value: Value) -> Result<Document, Outcome> {
    Document::of(&SerdeValue::new(value)).map_err(|_| internal())
}

#[cfg(test)]
mod tests {
    use guatiao_serde::SerdeValue;

    use super::inlined;

    #[test]
    fn a_kind_that_holds_itself_is_not_served() {
        let served = |fields: &str| {
            let schema = format!(
                r##"{{"type": "object", "properties": {{"default": {fields}}},
                    "$defs": {{"name": {{"type": "string", "default": {{"$ref": "a value"}}}},
                        "jump": {{"type": "object", "properties": {{"via": {{"$ref": "#/$defs/jump"}}}}}}}}}}"##
            );
            let schema: SerdeValue = serde_json::from_str(&schema).expect("a schema");
            inlined(&schema).is_ok()
        };
        assert!(served(r##"{"$ref": "#/$defs/name"}"##));
        assert!(!served(r##"{"$ref": "#/$defs/jump"}"##));
        assert!(!served(r##"{"$ref": "#"}"##));
    }
}
