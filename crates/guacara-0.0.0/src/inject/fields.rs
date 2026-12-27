//! The fields of a write, made from other secrets, generated values, public text or a value the caller holds.

use guacara_api::guatiao::Secret;
use guacara_api::{Caller, Field, Reference};

use super::generate::{GenerateError, generate};
use super::launch::ResolveError;
use crate::{Guacara, field_of};

/// Where a field's value comes from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Source {
    /// Another secret, read inside this process and never shown.
    Reference(Reference),
    /// A new random value of this length from this character set (see [`generate`]).
    Generate {
        /// Its length; [`DEFAULT_LENGTH`](super::DEFAULT_LENGTH) when absent.
        length: Option<usize>,
        /// Its character set; letters and digits when absent.
        charset: Option<String>,
    },
    /// Text that is not a secret: the field is marked public.
    Public(String),
    /// A value the caller already holds.
    Value(Secret<String>),
}

/// One field to write.
#[derive(Debug, Clone)]
pub struct FieldSpec {
    /// The field's name.
    pub name: String,
    /// Where its value comes from.
    pub source: Source,
}

/// The fields a set of specs made.
#[derive(Debug, Default)]
pub struct Built {
    /// The fields, in the order of the specs.
    pub fields: Vec<Field>,
    /// The names and values that were generated, for a caller that may show them.
    pub generated: Vec<(String, Secret<String>)>,
}

/// Makes the fields of a write. A reference is read through `guacara` with the unlocking rules of
/// [`Guacara::resolve`] and stops the call when it is not done, naming it and never a value.
///
/// # Errors
///
/// [`ResolveError`]: `Invalid` for a name used twice or empty, or a value that cannot be generated; `NotDone` and
/// `Failed` for a reference that gave no value.
pub fn build_fields(
    guacara: &Guacara,
    specs: &[FieldSpec],
    caller: &Caller,
) -> Result<Built, ResolveError> {
    let mut seen: Vec<&str> = Vec::new();
    for spec in specs {
        if spec.name.is_empty() {
            return Err(ResolveError::Invalid("a field name is empty".to_owned()));
        }
        if seen.contains(&spec.name.as_str()) {
            return Err(ResolveError::Invalid(format!(
                "the field {} is given twice",
                spec.name
            )));
        }
        seen.push(&spec.name);
    }
    let mut built = Built::default();
    for spec in specs {
        let field = match &spec.source {
            Source::Value(value) => {
                let mut field = Field::new(&spec.name, String::new());
                field.value = value.clone();
                field
            }
            Source::Public(text) => {
                let mut field = Field::new(&spec.name, text.clone());
                field.public = true;
                field
            }
            Source::Generate { length, charset } => {
                let value =
                    generate(*length, charset.as_deref()).map_err(|error: GenerateError| {
                        ResolveError::Invalid(format!("field {}: {error}", spec.name))
                    })?;
                built.generated.push((spec.name.clone(), value.clone()));
                let mut field = Field::new(&spec.name, String::new());
                field.value = value;
                field
            }
            Source::Reference(reference) => {
                let failed = |error| ResolveError::Failed {
                    reference: reference.clone(),
                    error: Box::new(error),
                };
                let read = guacara.resolve(reference, caller).map_err(failed)?;
                if !read.outcome.is_done() {
                    return Err(ResolveError::NotDone {
                        reference: reference.clone(),
                        outcome: read.outcome.clone(),
                        why: read.why.clone(),
                        needs_person: read.needs_person,
                    });
                }
                let source = field_of(&read, reference).map_err(failed)?;
                let mut field = Field::new(&spec.name, String::new());
                field.value = source.value.clone();
                field.kind.clone_from(&source.kind);
                field.encoding.clone_from(&source.encoding);
                field
            }
        };
        built.fields.push(field);
    }
    Ok(built)
}
