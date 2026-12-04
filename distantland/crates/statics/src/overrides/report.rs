use hashbrown::{HashMap, HashSet};
use itertools::Itertools;
use tracing::{info, warn};

use super::StaticOverrides;

#[derive(Default)]
pub(super) struct OverrideSource {
    pub label: String,
    pub plugin_metadata: bool,
    pub mesh_keys: HashSet<String>,
}

/// Source information for the merged mesh overrides.
pub struct OverrideReport {
    pub(super) sources: Vec<OverrideSource>,
    pub(super) winners: HashMap<String, usize>,
}

impl OverrideReport {
    /// Logs source match counts, the winning override for each matched mesh, and unmatched plugin keys.
    ///
    /// `matched_meshes` contains normalized keys for meshes resolved from object definitions in the load order.
    pub fn log(&self, overrides: &StaticOverrides, matched_meshes: &HashSet<&str>) {
        for source in &self.sources {
            if source.mesh_keys.is_empty() {
                continue;
            }
            let matched = source
                .mesh_keys
                .iter()
                .filter(|key| matched_meshes.contains(key.as_str()))
                .count();
            info!(
                source = %source.label,
                keys = source.mesh_keys.len(),
                matched,
                "Mesh override source"
            );
            if source.plugin_metadata {
                for key in source.mesh_keys.iter().sorted() {
                    if !matched_meshes.contains(key.as_str()) {
                        warn!(mesh = %key, source = %source.label, "Mesh override matches no mesh in the load order");
                    }
                }
            }
        }

        for &mesh in matched_meshes.iter().sorted() {
            if let Some(source) = self.winners.get(mesh).and_then(|&index| self.sources.get(index))
                && let Some(settings) = overrides.mesh_overrides.get(mesh)
            {
                info!(mesh, source = %source.label, ?settings, "Matched mesh override");
            }
        }
    }
}
