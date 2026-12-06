//! Inventory path grammar and related path services.
//!
//! Paths are relative to `distantland`, use backslashes, are lower-case ASCII, and never contain
//! absolute or parent-directory components. This module also owns distantland-relative resolution
//! and recognition of output names left behind by older builds.

use std::path::{Path, PathBuf};

use itertools::Itertools;

const MAX_PATH_BYTES: usize = 64;
const ATLAS_PREFIX: &str = "statics\\textures\\_mge_xe_atlas";
const ATLAS_ALPHA_PREFIX: &str = "statics\\textures\\_mge_xe_atlas_alpha";

/// Relative paths of the five terrain companion DDS outputs.
pub const TERRAIN_DDS_PATHS: [&str; 5] = [
    "terrain_atlas.dds",
    "terrain_blend_patterns.dds",
    "terrain_material.dds",
    "terrain_material_flags.dds",
    "terrain_patch_albedo.dds",
];

/// Returns the id encoded by a static-shard path for this build.
pub fn parse_static_shard(path: &str) -> Option<usize> {
    if !common_path_rules(path) {
        return None;
    }
    let digits = path.strip_prefix("statics\\static_meshes_")?;
    if digits.len() != crate::output::STATIC_MESH_SHARD_ID_WIDTH || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let shard_id = digits.parse::<usize>().ok()?;
    (shard_id < crate::output::STATIC_MESH_SHARD_COUNT).then_some(shard_id)
}

/// Returns the atlas page encoded by a page path.
pub fn parse_atlas_page(path: &str) -> Option<u32> {
    if !common_path_rules(path) {
        return None;
    }
    // `strip_prefix(P) == Some(".dds")` is exactly `path == format!("{P}.dds")`, without building
    // the two constant spellings on every candidate path.
    if path.strip_prefix(ATLAS_PREFIX) == Some(".dds") || path.strip_prefix(ATLAS_ALPHA_PREFIX) == Some(".dds") {
        return Some(0);
    }
    parse_numbered_atlas_page(path, ATLAS_ALPHA_PREFIX).or_else(|| parse_numbered_atlas_page(path, ATLAS_PREFIX))
}

/// Returns whether `path` satisfies the common bounded, lower-case ASCII representation rules.
pub fn common_path_rules(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && path.is_ascii()
        && path.bytes().all(|byte| !byte.is_ascii_uppercase())
}

/// Resolves a distantland-relative path with the backslash path grammar.
pub fn resolve_relative(root: &Path, relative: &str) -> PathBuf {
    let mut resolved = root.to_path_buf();
    for component in relative.split('\\') {
        resolved.push(component);
    }
    resolved
}

/// Renders an absolute output path in the distantland-relative inventory grammar.
///
/// Returns `None` when `path` lies outside `root`, which for an authoritative write means the
/// writer escaped the output tree entirely.
pub fn inventory_relative(root: &Path, path: &Path) -> Option<String> {
    let relative = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .join("\\");
    (!relative.is_empty()).then_some(relative)
}

fn parse_numbered_atlas_page(path: &str, prefix: &str) -> Option<u32> {
    let digits = path.strip_prefix(prefix)?.strip_prefix('_')?.strip_suffix(".dds")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let page = digits.parse::<u32>().ok()?;
    (page > 0).then_some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_shard_paths_use_the_build_count_and_width() {
        for shard_id in 0..crate::output::STATIC_MESH_SHARD_COUNT {
            let file_name = crate::output::static_mesh_shard_file_name(shard_id);
            let relative_path = format!("statics\\{file_name}");
            assert_eq!(parse_static_shard(&relative_path), Some(shard_id));
        }

        let out_of_range = format!(
            "statics\\static_meshes_{:0width$}",
            crate::output::STATIC_MESH_SHARD_COUNT,
            width = crate::output::STATIC_MESH_SHARD_ID_WIDTH,
        );
        assert_eq!(parse_static_shard(&out_of_range), None);
    }

    #[test]
    fn atlas_page_zero_and_numbered() {
        assert_eq!(parse_atlas_page("statics\\textures\\_mge_xe_atlas.dds"), Some(0));
        assert_eq!(parse_atlas_page("statics\\textures\\_mge_xe_atlas_1.dds"), Some(1));
        assert_eq!(parse_atlas_page("statics\\textures\\_mge_xe_atlas_alpha.dds"), Some(0));
        assert_eq!(parse_atlas_page("statics\\textures\\_mge_xe_atlas_01.dds"), None);
    }

    #[test]
    fn resolve_relative_splits_on_backslash() {
        let root = Path::new("distantland");
        assert_eq!(
            resolve_relative(root, "statics\\usage.data"),
            PathBuf::from("distantland").join("statics").join("usage.data")
        );
        assert_eq!(
            resolve_relative(root, "version"),
            PathBuf::from("distantland").join("version")
        );
    }

    #[test]
    fn inventory_relative_uses_the_backslash_grammar() {
        let root = Path::new("out").join("distantland");
        assert_eq!(
            inventory_relative(&root, &root.join("statics").join("usage.data")).as_deref(),
            Some("statics\\usage.data")
        );
        assert_eq!(inventory_relative(&root, &root.join("version")).as_deref(), Some("version"));
        assert_eq!(inventory_relative(&root, &root), None);
        assert_eq!(
            inventory_relative(&root, Path::new("elsewhere").join("version").as_path()),
            None
        );
    }
}
