//! Using a secret without reading it: a program run with values handed to it, its output masked, and values made
//! from the system's random source.
//!
//! A value goes into the program's environment, its standard input or a file only it can read, and never into an
//! argument, a log or an error.

mod fields;
mod generate;
mod launch;
mod mask;

pub use fields::{Built, FieldSpec, Source, build_fields};
pub use generate::{DEFAULT_LENGTH, GenerateError, MAX_LENGTH, charset, generate};
pub use launch::{
    Binding, Ended, LaunchError, Program, ResolveError, Resolved, Stream, Target, launch, resolve,
};
pub(crate) use launch::{resolve_with, value_of};
pub use mask::{MASK, MIN_MASKED, Masker, Patterns};
