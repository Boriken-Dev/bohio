//! How the records are filled in by a person.

use guatiao::schema::{FieldRef, SchemaRef};
use guatiao::value::TryAsMut;
use guatiao::{Alloc, FromValue, List, Map, Schema, ToValue, Value, ValueError};
use guatiao_intake::{Screen, for_schema};

use crate::{Connection, Folder, Host, Kind, Profile, Source};

/// What a form is drawn from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RecordForm {
    /// The JSON Schema of the fields.
    pub schema: Value,
    /// Their sections and hints.
    pub form: Value,
}

/// What a person does not type: ids, what a source said, and secrets, which only a store of secrets takes.
const NOT_TYPED: &[&str] = &["id", "secrets", "source", "found"];

impl RecordForm {
    /// The form of `T`.
    ///
    /// # Errors
    ///
    /// When `T` does not describe itself.
    pub fn of<T: Schema + Screen>() -> Result<Self, ValueError> {
        Ok(Self {
            schema: T::schema()?,
            form: T::form(Alloc::rust())?,
        })
    }

    /// The form of the settings `schema` describes, without the fields `hidden` names.
    ///
    /// # Errors
    ///
    /// When it does not describe an object.
    pub fn of_settings(
        schema: &Value,
        hidden: impl Fn(&FieldRef<'_>) -> bool,
    ) -> Result<Self, ValueError> {
        let mut schema = schema.clone();
        let names: Vec<String> = SchemaRef::new(&schema)
            .map(|schema| {
                let fields = schema.fields();
                fields.filter(hidden).map(|f| f.key().to_owned()).collect()
            })
            .unwrap_or_default();
        without(&mut schema, &names);
        let form = SchemaRef::new(&schema).map(|schema| for_schema(schema, Alloc::rust()));
        let form = form.unwrap_or_else(|| Ok(Map::new().into()))?;
        Ok(Self { schema, form })
    }

    /// The form of a kind of record, without the fields a person does not type.
    ///
    /// # Errors
    ///
    /// When the kind does not describe itself.
    pub fn of_kind(kind: Kind) -> Result<Self, ValueError> {
        let mut it = match kind {
            Kind::Folder => Self::of::<Folder>(),
            Kind::Host => Self::of::<Host>(),
            Kind::Connection => Self::of::<Connection>(),
            Kind::Profile => Self::of::<Profile>(),
            Kind::Source => Self::of::<Source>(),
        }?;
        without(&mut it.schema, NOT_TYPED);
        Ok(it)
    }
}

/// Takes the fields `names` out of `schema`.
fn without<S: AsRef<str>>(schema: &mut Value, names: &[S]) {
    let Some(schema) = map_of(schema) else {
        return;
    };
    if let Some(fields) = schema.get_mut("properties").and_then(map_of) {
        for name in names {
            fields.discard(name.as_ref());
        }
    }
    if let Some(required) = schema.remove("required") {
        let mut left = List::new();
        for name in Vec::<String>::from_value(&required).unwrap_or_default() {
            if !names.iter().any(|gone| gone.as_ref() == name) {
                left.push(name);
            }
        }
        schema.set("required", left);
    }
}

fn map_of(value: &mut Value) -> Option<&mut Map> {
    TryAsMut::<Map>::try_as_mut(value)
}

#[cfg(test)]
mod tests {
    use guatiao::schema::SchemaRef;
    use guatiao_intake::{FormRef, check, layout};

    use super::*;

    #[test]
    fn every_kind_has_a_form_that_fits_it_without_what_nobody_types() {
        for kind in [
            Kind::Folder,
            Kind::Host,
            Kind::Connection,
            Kind::Profile,
            Kind::Source,
        ] {
            let it = RecordForm::of_kind(kind).unwrap();
            let schema = SchemaRef::new(&it.schema).unwrap();
            let form = FormRef::new(&it.form).unwrap();
            check(schema, form).unwrap();
            let shown = layout(schema, form);
            let fields: Vec<_> = shown
                .iter()
                .flat_map(|group| &group.fields)
                .map(|placed| placed.field.key().to_owned())
                .collect();
            assert_eq!(fields.first().map(String::as_str), Some("name"), "{kind:?}");
            assert!(fields.iter().any(|field| field == "options"), "{kind:?}");
            for name in NOT_TYPED {
                assert!(!fields.iter().any(|field| field == name), "{kind:?} {name}");
            }
        }
    }
}
