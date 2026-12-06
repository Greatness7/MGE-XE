mod bindings;
mod document;
pub mod ffi;
mod schema;
mod validation;

#[cfg(feature = "contract-test")]
pub use bindings::RuntimeNumberRepr;
pub use document::{ConfigDocument, ConfigError, DEFAULT_DOCUMENT, FILE_NAME, OpenState};
pub use schema::*;
pub use validation::{Warning, normalize_distant_land};

#[cfg(test)]
mod tests;
