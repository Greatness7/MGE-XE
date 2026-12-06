//! Asset directory maps that track normalized path keys to loose-file or BSA sources.

use std::fs::{self, DirEntry, Metadata};
use std::hash::{BuildHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use indexmap::map::raw_entry_v1::RawEntryApiV1;
use rayon::prelude::*;

use distantland_foundation::IndexMap;
use tracing::warn;

mod map;
mod scan;

pub(crate) use crate::normalize::{
    NormalizedStr, NormalizedString, finish_key_hash, hash_normalized_text, is_normalized, normalize,
};
pub use map::*;
pub use scan::build_directory_map;
pub(crate) use scan::*;

#[cfg(test)]
mod tests;
