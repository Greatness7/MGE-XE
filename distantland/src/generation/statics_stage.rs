//! Static-bundle decision and sharded publication.

use std::path::PathBuf;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::Result;
use hashbrown::HashSet;
use itertools::Itertools;
use rayon::prelude::*;
use tracing::{Span, field, info, info_span};

use crate::{
    AtlasTextureSet, CellFilter, DistantStatics, MERGE_GEOMETRY_BATCH_GROUPS, MergePlan, StaticMeshSimplifierConfig,
    StaticOverrides, SubterrainCull, UsageInfo, Vfs, apply_merge_usage, build_merge_geometry, build_merge_geometry_by_shard,
    max_shards_completed_per_batch, plan_exterior_merge_groups,
};

use super::cache::static_mesh_shard_id;
use super::metrics::{CacheMetadata, GenerationMetrics, StaticReuseMode, summarize_distant_statics};
use super::output::{STATIC_MESH_SHARD_COUNT, static_mesh_shard_relative_path};
use super::record_key::{StaticRecordKey, parse_merged};
use super::state_db::{GenerationDiff, GenerationState, OptimizedMeshBounds, StaticShardState};
use super::storage::durable::SyncClass;
use super::storage::state::{ArtifactKind, RequiredArtifact, artifact_from_written};
use super::{
    GenerationStage, OutputWriteDecision, ProgressReporter, PublicationWrites, StageContext, record_usize, run_stage,
};

mod decode;
mod plan;
mod splice;

use decode::decode_dirty_shards;
use plan::{OwnerDirt, OwnerPlanOutcome, StaticsFallbackReason, close_owner_dirt, plan_static_owners};
use splice::{build_static_assembly, owner_key_is_dirty, shard_state_of, splice_static_shards};

/// Prefer a full meshopt pass when at least this fraction of ordinary statics need optimization.
const SELECTIVE_OPTIMIZE_FULL_NUMERATOR: usize = 3;
const SELECTIVE_OPTIMIZE_FULL_DENOMINATOR: usize = 4;

/// Installed memory from which a full rebuild may queue every finished shard for the writer.
///
/// A 16 GB machine reports slightly under 16 GiB, so the line sits well below that.
const UNBOUNDED_SHARD_QUEUE_MIN_MEMORY: u64 = 12 << 30;

pub(super) type StaticMeshesWrite = JoinHandle<Result<Vec<RequiredArtifact>>>;

/// One shard on its way to the background writer: its id, output path, and packed records.
type ShardWrite = (usize, PathBuf, crate::PackedDistantStatics);

enum StaticShardPlan {
    Carry(RequiredArtifact),
    Fresh(crate::PackedDistantStatics),
}

enum StaticsPublishMode<'a> {
    Reuse {
        usage: RequiredArtifact,
        shards: Vec<RequiredArtifact>,
    },
    /// Owner-partial rebuild, with every shard already decided and usage already serialized.
    Rebuild {
        usage_bytes: Vec<u8>,
        previous_usage: Option<RequiredArtifact>,
        shards: Vec<StaticShardPlan>,
    },
    /// Full rebuild, whose merged geometry is built during publication.
    StreamedRebuild(Box<StreamedRebuild<'a>>),
}

/// What a full rebuild carries from planning into publication.
///
/// Payload writes may start only after `begin_dirty`, so the merge build waits for publication.
/// There it hands each shard to the writer as soon as the shard is complete, instead of holding
/// every merged record until all of them are built.
struct StreamedRebuild<'a> {
    /// Unpacked statics, still holding every source mesh the merge plan looks up.
    distant_statics: DistantStatics,
    merge_plan: MergePlan<'a>,
    /// Packed ordinary records, each waiting for its shard's merged records.
    ordinary_by_shard: [crate::PackedDistantStatics; STATIC_MESH_SHARD_COUNT],
    simplifier_config: StaticMeshSimplifierConfig,
    subterrain_margin: f32,
    can_carry_shards: bool,
    previous_usage: Option<RequiredArtifact>,
}

/// Complete static-bundle decision and prepared miss inputs.
pub(super) struct StaticsStagePlan<'a> {
    mode: StaticsPublishMode<'a>,
}

/// Synchronous publication results plus an optional background payload writer.
pub(super) struct StaticsPublishResult {
    pub(super) usage: RequiredArtifact,
    pub(super) shards: Vec<RequiredArtifact>,
    pub(super) writer: Option<StaticMeshesWrite>,
}

fn optimized_bounds_for<'a>(bounds: &'a [(String, OptimizedMeshBounds)], mesh_key: &str) -> Option<&'a OptimizedMeshBounds> {
    bounds
        .binary_search_by(|(key, _)| key.as_str().cmp(mesh_key))
        .ok()
        .map(|index| &bounds[index].1)
}

fn collect_dirty_cell_partners(
    usage_info: &UsageInfo<'_>,
    distant_statics: &DistantStatics,
    dirty_cells: &HashSet<super::units::MergeUnitKey>,
) -> HashSet<String> {
    let mut partners = HashSet::new();
    let Some(references) = usage_info.exterior_references() else {
        return partners;
    };
    for reference in references.values() {
        if reference.vis_index != 0
            || !dirty_cells.contains(&super::units::MergeUnitKey::new(
                reference.cell_coords().0,
                reference.cell_coords().1,
            ))
        {
            continue;
        }
        let Some(distant_static) = distant_statics.get(reference.id.as_ref()) else {
            continue;
        };
        if distant_static.static_type != crate::mge_xe::distant_statics::StaticType::StaticGrass
            && distant_static.bounding_sphere.radius * reference.scale >= 32.0
        {
            partners.insert(reference.id.to_string());
        }
    }
    partners
}

fn restore_optimized_bounds(
    distant_statics: &mut DistantStatics,
    optimized_meshes: &HashSet<String>,
    previous_bounds: &[(String, OptimizedMeshBounds)],
) {
    for (mesh_key, distant_static) in distant_statics {
        if optimized_meshes.contains(mesh_key) {
            continue;
        }
        let bounds = optimized_bounds_for(previous_bounds, mesh_key)
            .expect("selective optimize set includes every mesh missing cached bounds");
        distant_static.bounding_sphere.center = glam::Vec3::from_array(bounds.center);
        distant_static.bounding_sphere.radius = bounds.radius;
        distant_static.bounding_box.min = glam::Vec3::from_array(bounds.box_min);
        distant_static.bounding_box.max = glam::Vec3::from_array(bounds.box_max);
    }
}

fn capture_optimized_bounds(distant_statics: &DistantStatics) -> Vec<(String, OptimizedMeshBounds)> {
    distant_statics
        .iter()
        .filter(|(key, _)| parse_merged(key).is_none())
        .map(|(key, distant_static)| {
            (
                key.clone(),
                OptimizedMeshBounds {
                    center: distant_static.bounding_sphere.center.to_array(),
                    radius: distant_static.bounding_sphere.radius,
                    box_min: distant_static.bounding_box.min.to_array(),
                    box_max: distant_static.bounding_box.max.to_array(),
                },
            )
        })
        .sorted_unstable_by(|left, right| left.0.cmp(&right.0))
        .collect_vec()
}

fn remaining_unoptimized_meshes(distant_statics: &DistantStatics, optimized_meshes: &HashSet<String>) -> HashSet<String> {
    distant_statics
        .keys()
        .filter(|key| parse_merged(key).is_none() && !optimized_meshes.contains(*key))
        .cloned()
        .collect()
}

/// Records which shards this run carries and which it writes fresh.
fn record_shard_publication(cache: &mut CacheMetadata, written_shard_ids: Vec<u8>) {
    cache.static_shards.shard_count = STATIC_MESH_SHARD_COUNT;
    cache.static_shards.carried_shard_count = STATIC_MESH_SHARD_COUNT - written_shard_ids.len();
    cache.static_shards.written_shard_count = written_shard_ids.len();
    cache.static_shards.written_shard_ids = written_shard_ids;
}

/// Removes statics that no surviving placement can select, returning the removed entries.
///
/// This must run only after merged geometry has consumed its original member meshes.
///
/// The removed entries are handed back rather than dropped because the owner-partial attempt can
/// still degrade to the full rebuild after calling this, and that rebuild's merge pass looks up
/// every group member's source mesh. A merge swallows all of those meshes out of the usage table.
fn retain_referenced_statics(distant_statics: &mut DistantStatics, usage_info: &UsageInfo<'_>) -> DistantStatics {
    let referenced_ids = referenced_static_ids(usage_info);
    distant_statics
        .extract_if(.., |key, _| !referenced_ids.contains(key.as_str()))
        .collect()
}

/// Returns the id of every static that a surviving placement selects.
fn referenced_static_ids<'u>(usage_info: &'u UsageInfo<'_>) -> HashSet<&'u str> {
    usage_info
        .cells
        .values()
        .flat_map(|references| references.values())
        .map(|reference| reference.id.as_ref())
        .collect()
}

/// Packs a copy of every ordinary static a full rebuild publishes, leaving `distant_statics` whole.
///
/// These are the statics with geometry that a surviving placement still selects. Each record is
/// cloned just before it is packed, because the merge build during publication still looks up
/// every group member's source mesh in `distant_statics`.
fn pack_ordinary_statics(
    distant_statics: &DistantStatics,
    usage_info: &UsageInfo<'_>,
    vfs: &Vfs,
    door_size_multiplier: f32,
) -> crate::PackedDistantStatics {
    let referenced_ids = referenced_static_ids(usage_info);
    distant_statics
        .par_iter()
        .filter(|(key, distant_static)| !distant_static.subsets.is_empty() && referenced_ids.contains(key.as_str()))
        .map(|(key, distant_static)| {
            let packed = distant_static.clone().into_distant_static(vfs, door_size_multiplier);
            (key.clone(), packed)
        })
        .collect()
}

fn reconcile_usage_with_ordinals(
    usage_info: &mut UsageInfo<'_>,
    ordinals: &crate::usage::StaticOrdinalView,
    metrics: &mut GenerationMetrics,
) {
    usage_info.discard_unused_references(|key| ordinals.get_index_of(key).is_some());
    metrics.usage.total_reference_count_after_merge = usage_info.total_references_count();
    metrics.usage.exterior_reference_count_after_merge = usage_info.exterior_references_count();
}

/// Runs the `ConvertStatics` stage around `pack`, recording the packed result's totals.
///
/// Both publication paths convert through here. The owner-partial path packs its dirty records
/// only, while the full path packs every ordinary record, so their stage span and its four recorded
/// counts cannot drift apart.
fn convert_statics_stage(
    reporter: &mut dyn ProgressReporter,
    pack: impl FnOnce() -> crate::PackedDistantStatics,
) -> Result<crate::PackedDistantStatics> {
    run_stage(GenerationStage::ConvertStatics, reporter, || {
        let stage_span = info_span!(
            "stage.convert_statics",
            report = true,
            generated_static_count = field::Empty,
            subset_count = field::Empty,
            vertex_count = field::Empty,
            triangle_count = field::Empty,
        );
        let _stage_guard = stage_span.enter();
        let packed = pack();
        let (subset_count, vertex_count, triangle_count) = summarize_distant_statics(&packed);
        record_usize(&stage_span, "generated_static_count", packed.len());
        record_usize(&stage_span, "subset_count", subset_count);
        record_usize(&stage_span, "vertex_count", vertex_count);
        record_usize(&stage_span, "triangle_count", triangle_count);
        Ok(packed)
    })
}

impl StaticsStagePlan<'_> {
    pub(super) fn is_hit(&self) -> bool {
        matches!(self.mode, StaticsPublishMode::Reuse { .. })
    }

    pub(super) fn publication_bytes_estimate(&self, previous_size: u64) -> u64 {
        let fresh_payload = previous_size.saturating_mul(5).div_ceil(4).max(512 * 1024 * 1024);
        match &self.mode {
            StaticsPublishMode::Reuse { .. } => 0,
            StaticsPublishMode::Rebuild { usage_bytes, shards, .. } => {
                let payload = if shards.iter().any(|shard| matches!(shard, StaticShardPlan::Fresh(_))) {
                    fresh_payload
                } else {
                    0
                };
                payload.saturating_add(usage_bytes.len() as u64)
            }
            // Which shards are fresh, and the new usage size, are known only after the stream, so
            // this assumes a fresh shard and stands in the previous usage size.
            StaticsPublishMode::StreamedRebuild(streamed) => {
                let usage_size = streamed.previous_usage.as_ref().map_or(0, |usage| usage.byte_length);
                fresh_payload.saturating_add(usage_size)
            }
        }
    }
}

/// Plans the static bundle and records its optimized bounds in `current_state`.
///
/// Shard states are recorded here too, except on a full rebuild, which builds its merged geometry
/// and records them in [`publish_statics_bundle`].
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_statics_bundle<'a>(
    ctx: &StageContext<'_>,
    generation_span: &Span,
    static_bundle_fingerprint: [u8; 32],
    current_state: &mut GenerationState,
    previous_state: Option<&GenerationState>,
    diff: &GenerationDiff,
    binding_deltas: &AtlasTextureSet<Option<crate::statics::atlas::BindingDelta>>,
    base_shards: &[Option<&RequiredArtifact>; STATIC_MESH_SHARD_COUNT],
    base_usage: Option<&RequiredArtifact>,
    overrides: &StaticOverrides,
    usage_info: &mut UsageInfo<'a>,
    mut distant_statics: DistantStatics,
    metrics: &mut GenerationMetrics,
    cache: &mut CacheMetadata,
    reporter: &mut dyn ProgressReporter,
) -> Result<StaticsStagePlan<'a>> {
    let StageContext { job, vfs, migration, .. } = *ctx;
    let force_rebuild = ctx.force_rebuild();
    let static_bundle_hit = !migration
        && !force_rebuild
        && previous_state.is_some_and(|state| state.statics_domain_digest == static_bundle_fingerprint)
        && base_shards.iter().all(Option::is_some)
        && base_usage.is_some();
    generation_span.record("static_bundle_hit", static_bundle_hit);
    cache.static_bundle_hit = static_bundle_hit;
    if static_bundle_hit {
        let state = previous_state.expect("state hit has generation state");
        cache.static_shards.reuse_mode = StaticReuseMode::CarriedBundle;
        cache.static_shards.shard_count = STATIC_MESH_SHARD_COUNT;
        cache.static_shards.carried_shard_count = STATIC_MESH_SHARD_COUNT;
        current_state.static_mesh_shards = state.static_mesh_shards.clone();
        current_state.optimized_mesh_bounds = state.optimized_mesh_bounds.clone();
        return Ok(StaticsStagePlan {
            mode: StaticsPublishMode::Reuse {
                usage: base_usage.expect("state hit has usage inventory").clone(),
                shards: base_shards
                    .iter()
                    .map(|entry| entry.expect("state hit has shard inventory").clone())
                    .collect(),
            },
        });
    }

    let environmental_fallback = if force_rebuild {
        Some(StaticsFallbackReason::ForceRebuild)
    } else if migration {
        Some(StaticsFallbackReason::Migration)
    } else if previous_state.is_none() || !diff.comparable {
        Some(StaticsFallbackReason::NoComparablePreviousState)
    } else if base_usage.is_none() || base_shards.iter().any(Option::is_none) {
        Some(StaticsFallbackReason::BaseArtifactMissing)
    } else {
        None
    };

    let cfg = job.settings.static_mesh_simplifier_config();
    let initial_static_count = distant_statics.len();
    let previous_bounds = previous_state.map_or(&[][..], |state| state.optimized_mesh_bounds.as_slice());
    let selective_keys = environmental_fallback.is_none().then(|| {
        let previous = previous_state.expect("selective optimize requires previous state");
        if current_state.statics_record_global_digest != previous.statics_record_global_digest {
            return None;
        }
        let OwnerDirt {
            dirty_meshes,
            dirty_cells,
            ..
        } = close_owner_dirt(diff, binding_deltas, &current_state.reverse, &previous.reverse).ok()?;
        let mut keys = dirty_meshes;
        keys.retain(|key| distant_statics.contains_key(key));
        keys.extend(collect_dirty_cell_partners(usage_info, &distant_statics, &dirty_cells));
        for key in distant_statics.keys() {
            if !keys.contains(key) && optimized_bounds_for(previous_bounds, key).is_none() {
                keys.insert(key.clone());
            }
        }
        Some(keys)
    });
    let selective_keys = selective_keys.flatten().filter(|keys| {
        initial_static_count != 0
            && keys.len().saturating_mul(SELECTIVE_OPTIMIZE_FULL_DENOMINATOR)
                < initial_static_count.saturating_mul(SELECTIVE_OPTIMIZE_FULL_NUMERATOR)
    });
    let selective_optimize = selective_keys.is_some();
    let mut optimized_meshes = selective_keys.unwrap_or_else(|| distant_statics.keys().cloned().collect());
    run_stage(GenerationStage::OptimizeMeshes, reporter, || {
        let _stage_guard = info_span!(
            "stage.optimize_meshes",
            report = true,
            selective = selective_optimize,
            optimized_count = optimized_meshes.len() as u64,
            skipped_count = initial_static_count.saturating_sub(optimized_meshes.len()) as u64,
        )
        .entered();
        if selective_optimize {
            crate::statics::model::optimize_statics_keys(&mut distant_statics, &optimized_meshes, cfg);
            restore_optimized_bounds(&mut distant_statics, &optimized_meshes, previous_bounds);
        } else {
            crate::statics::model::optimize_statics(&mut distant_statics, cfg);
        }
        Ok(())
    })?;
    {
        let span = info_span!(
            "statics.size_filter",
            report = true,
            requested_mesh_count = distant_statics.len() as u64,
            generated_static_count = field::Empty,
        );
        let _guard = span.enter();
        distant_statics.retain(|_, distant_static| {
            crate::passes_static_min_radius(
                distant_static,
                job.settings.min_static_size,
                job.settings.door_size_multiplier,
            )
        });
        record_usize(&span, "generated_static_count", distant_statics.len());
    }
    let mut optimized_mesh_bounds = capture_optimized_bounds(&distant_statics);
    // Merged geometry below the rendered ground is never visible, so it is trimmed during the
    // merge. The terrain mesh is simplified against an absolute error budget, so that budget is
    // the slack the cull must leave below the sampled LAND heights.
    let subterrain_margin = job.settings.terrain_detail.target_error();
    let merge_plan = plan_exterior_merge_groups(&distant_statics, usage_info, job.settings.merge_group_radius);
    let planned_merged_keys = merge_plan.merged_record_keys().collect_vec();
    cache.static_shards.merge_groups_planned = merge_plan.group_count();
    apply_merge_usage(&merge_plan, usage_info);
    usage_info.sort_for_deterministic_output();

    let owner_outcome = environmental_fallback.map_or_else(
        || {
            let previous = previous_state.expect("owner planning requires previous state");
            plan_static_owners(
                diff,
                binding_deltas,
                &current_state.reverse,
                &previous.reverse,
                &previous.static_mesh_shards,
                &planned_merged_keys,
                &current_state.statics_record_global_digest,
                &previous.statics_record_global_digest,
            )
        },
        OwnerPlanOutcome::Fallback,
    );

    // The owner-partial attempt either returns a finished plan or yields the reason it degraded to
    // the full rebuild below. A `break 'partial` is a degradation; `?` is a genuine failure.
    let mut merged_away_statics = DistantStatics::default();
    let fallback_reason: Option<StaticsFallbackReason> = match owner_outcome {
        OwnerPlanOutcome::Fallback(reason) => Some(reason),
        OwnerPlanOutcome::Plan(owners) => 'partial: {
            // Reaching a plan at all establishes that a previous state exists.
            let previous = previous_state.expect("owner plan requires previous state");
            cache.static_shards.dirty_cell_count = owners.dirty_cells.len();
            let decode_span = info_span!(
                "statics.shard_decode_splice",
                report = true,
                dirty_shard_count = owners.dirty_shards.len() as u64,
                prior_bytes_read = field::Empty,
            );
            let decode_guard = decode_span.enter();
            let decoded = match decode_dirty_shards(
                &ctx.output_paths.static_mesh_shard_paths,
                base_shards,
                &owners.dirty_shards,
                &previous.static_mesh_shards,
            ) {
                Ok(decoded) => decoded,
                Err(reason) => break 'partial Some(reason),
            };
            decode_span.record("prior_bytes_read", decoded.bytes_read);
            cache.static_shards.decoded_shard_count = owners.dirty_shards.len();
            drop(decode_guard);

            let dirty_cells = owners.dirty_cells.iter().map(|cell| (cell.x, cell.y)).collect();
            // Merge geometry runs outside every `run_stage` call, so without its own `stage.*`
            // span the merge LOD builds, subterrain culling, and packing never reach the reported timeline.
            let merge_span = merge_geometry_span();
            let (partial_merge_metrics, merged_statics) = {
                let _guard = merge_span.enter();
                let built = build_merge_geometry(
                    &merge_plan,
                    &CellFilter::Dirty(dirty_cells),
                    &distant_statics,
                    cfg,
                    Some(SubterrainCull::new(&usage_info.terrain_cells, subterrain_margin)),
                    vfs,
                    job.settings.door_size_multiplier,
                );
                record_merged_pack_metrics(&merge_span, built.1.len(), summarize_distant_statics(&built.1));
                built
            };
            cache.static_shards.merge_groups_geometry_built = partial_merge_metrics.group_count;
            merged_away_statics = retain_referenced_statics(&mut distant_statics, usage_info);

            // The merged records this pass built are already packed, so the assembly is told which
            // keys they were instead of reading them back out of `distant_statics`.
            let merged_keys = merged_statics.keys().map(|key| StaticRecordKey::parse(key)).collect_vec();
            let assembly = match build_static_assembly(
                &owners,
                &distant_statics,
                &merged_keys,
                &planned_merged_keys,
                &previous.static_mesh_shards,
            ) {
                Ok(assembly) => assembly,
                Err(reason) => break 'partial Some(reason),
            };

            // This must stay a clone, not an `extract_if` move: `splice_static_shards` below can
            // still `break 'partial` into the full rebuild, whose merge build at publication
            // looks every planned member up in `distant_statics`
            // (`debug_assert!` then `.unwrap()`). The only restore on that path,
            // `distant_statics.extend(merged_away_statics)`, puts back records trimmed by
            // `retain_referenced_statics` - not dirty surviving records. Moving these out would
            // panic the fallback in release.
            let dirty_statics: DistantStatics = distant_statics
                .iter()
                .filter(|(key, distant_static)| !distant_static.subsets.is_empty() && owner_key_is_dirty(key, &owners))
                .map(|(key, distant_static)| (key.clone(), distant_static.clone()))
                .collect();
            let mut fresh_records = convert_statics_stage(reporter, || {
                finalize_distant_statics(dirty_statics, vfs, job.settings.door_size_multiplier)
            })?;
            // Every group built above sits in a dirty cell by construction, so all of these records
            // are dirty by `owner_key_is_dirty`, as the clone above was. Order does
            // not matter: `splice_static_shards` re-sorts each shard by key bytes.
            fresh_records.extend(merged_statics);

            let spliced = match splice_static_shards(
                &owners,
                assembly,
                decoded,
                fresh_records,
                &previous.static_mesh_shards,
                base_shards,
            ) {
                Ok(spliced) => spliced,
                Err(reason) => break 'partial Some(reason),
            };

            reconcile_usage_with_ordinals(usage_info, &spliced.ordinals, metrics);
            let usage_bytes = crate::usage::serialize_usage_data(
                usage_info,
                &spliced.ordinals,
                &overrides.dynamic_vis,
                job.settings.min_static_size,
            )?;
            cache.static_shards.reuse_mode = StaticReuseMode::OwnerPartial;
            let written_shard_ids = spliced
                .shards
                .iter()
                .enumerate()
                .filter_map(|(shard_id, shard)| matches!(shard, StaticShardPlan::Fresh(_)).then_some(shard_id as u8))
                .collect_vec();
            record_shard_publication(cache, written_shard_ids);
            metrics.statics.merge_simplification = partial_merge_metrics;
            metrics.statics.after_merge_static_count = spliced.ordinals.len();
            current_state.static_mesh_shards = spliced.static_mesh_shards;
            current_state.optimized_mesh_bounds = optimized_mesh_bounds;
            return Ok(StaticsStagePlan {
                mode: StaticsPublishMode::Rebuild {
                    usage_bytes,
                    previous_usage: base_usage.cloned(),
                    shards: spliced.shards,
                },
            });
        }
    };

    // A degraded owner-partial attempt already trimmed the meshes its merge swallowed, so put them
    // back before the full merge build looks them up again at publication. Map order does not
    // matter here: publication sorts each shard's records by key bytes, and `pack_ordinary_statics`
    // skips these same entries because no surviving placement selects them.
    distant_statics.extend(merged_away_statics);

    let prior_shard_bytes_are_trusted = !matches!(
        fallback_reason,
        Some(
            StaticsFallbackReason::ShardUnreadable
                | StaticsFallbackReason::ShardHashMismatch
                | StaticsFallbackReason::ShardHeaderInvalid
                | StaticsFallbackReason::ShardCountMismatch
                | StaticsFallbackReason::ShardDecodeFailed
        )
    );
    cache.static_shards.reuse_fallback_reason = fallback_reason.map(|reason| reason.code().to_owned());
    cache.static_shards.reuse_mode = if force_rebuild {
        StaticReuseMode::ForcedFull
    } else {
        StaticReuseMode::FullRebuild
    };
    if selective_optimize {
        let remaining_meshes = remaining_unoptimized_meshes(&distant_statics, &optimized_meshes);
        if !remaining_meshes.is_empty() {
            let _guard = info_span!(
                "statics.optimize_remaining",
                report = true,
                optimized_count = remaining_meshes.len() as u64,
            )
            .entered();
            crate::statics::model::optimize_statics_keys(&mut distant_statics, &remaining_meshes, cfg);
            optimized_meshes.extend(remaining_meshes);
        }
        optimized_mesh_bounds = capture_optimized_bounds(&distant_statics);
    }
    // Every planned member's source mesh must still be present when publication builds the merge:
    // a degraded owner-partial attempt trims the meshes its merge swallowed, and the restore above
    // is what keeps those lookups total. Nothing from here on removes an entry.
    debug_assert!(
        merge_plan.member_ids().all(|id| distant_statics.contains_key(id)),
        "merge plan member missing from statics map"
    );

    let ordinary_statics = convert_statics_stage(reporter, || {
        pack_ordinary_statics(&distant_statics, usage_info, vfs, job.settings.door_size_multiplier)
    })?;
    let mut ordinary_by_shard: [crate::PackedDistantStatics; STATIC_MESH_SHARD_COUNT] =
        std::array::from_fn(|_| crate::PackedDistantStatics::default());
    for (key, packed) in ordinary_statics {
        ordinary_by_shard[static_mesh_shard_id(&key)].insert(key, packed);
    }

    current_state.optimized_mesh_bounds = optimized_mesh_bounds;
    Ok(StaticsStagePlan {
        mode: StaticsPublishMode::StreamedRebuild(Box::new(StreamedRebuild {
            distant_statics,
            merge_plan,
            ordinary_by_shard,
            simplifier_config: cfg,
            subterrain_margin,
            can_carry_shards: !force_rebuild && !migration && prior_shard_bytes_are_trusted,
            previous_usage: base_usage.cloned(),
        })),
    })
}

/// Publishes the static bundle. Unchanged `usage.data` and unchanged shards carry over; everything
/// else is written, the shards on a background thread whose handle the result returns.
///
/// A full rebuild builds its merged geometry here, after the caller's `begin_dirty`, so it can hand
/// each finished shard to the writer while later shards are still being built. Its shard states,
/// merge metrics, and usage are therefore recorded here rather than in [`prepare_statics_bundle`].
///
/// The shard writer starts before `usage.data` is written in every mode. The GUI's progress bar
/// shows `WriteStaticMeshes` first, so the other order would step it backwards.
#[allow(clippy::too_many_arguments)]
pub(super) fn publish_statics_bundle(
    plan: StaticsStagePlan<'_>,
    ctx: &StageContext<'_>,
    writes: &PublicationWrites,
    current_state: &mut GenerationState,
    previous_state: Option<&GenerationState>,
    base_shards: &[Option<&RequiredArtifact>; STATIC_MESH_SHARD_COUNT],
    overrides: &StaticOverrides,
    usage_info: &mut UsageInfo<'_>,
    metrics: &mut GenerationMetrics,
    cache: &mut CacheMetadata,
    reporter: &mut dyn ProgressReporter,
) -> Result<StaticsPublishResult> {
    let output = ctx.output_paths;
    match plan.mode {
        StaticsPublishMode::Reuse { usage, shards } => {
            cache.writes.usage_data = Some(OutputWriteDecision::SkippedUnchanged);
            cache.writes.static_meshes = Some(OutputWriteDecision::SkippedUnchanged);
            Ok(StaticsPublishResult {
                usage,
                shards,
                writer: None,
            })
        }
        StaticsPublishMode::Rebuild {
            usage_bytes,
            previous_usage,
            shards,
        } => {
            let mut carried = Vec::with_capacity(STATIC_MESH_SHARD_COUNT);
            let mut fresh = Vec::new();
            for (shard_id, shard) in shards.into_iter().enumerate() {
                match shard {
                    StaticShardPlan::Carry(entry) => carried.push(entry),
                    StaticShardPlan::Fresh(packed) => {
                        fresh.push((shard_id, output.static_mesh_shard_paths[shard_id].clone(), packed));
                    }
                }
            }

            // Every shard is already resident, so the writer takes the whole list at once rather
            // than through a bounded queue that would only block this thread.
            let writer = if fresh.is_empty() {
                cache.writes.static_meshes = Some(OutputWriteDecision::SkippedUnchanged);
                None
            } else {
                let handle = run_stage(GenerationStage::WriteStaticMeshes, reporter, || {
                    Ok(spawn_static_shard_writer(fresh, writes.clone()))
                })?;
                Some(handle)
            };

            let usage = match publish_usage(&usage_bytes, previous_usage, ctx, writes, cache, reporter) {
                Ok(usage) => usage,
                Err(error) => {
                    // An error never unwinds past an in-flight write. The usage error is the one
                    // to report, so the writer's own result is dropped.
                    if let Some(handle) = writer {
                        let _ = handle.join();
                    }
                    return Err(error);
                }
            };
            Ok(StaticsPublishResult {
                usage,
                shards: carried,
                writer,
            })
        }
        StaticsPublishMode::StreamedRebuild(streamed) => {
            let mut stream = None;
            let published = publish_streamed_rebuild(
                *streamed,
                ctx,
                writes,
                current_state,
                previous_state,
                base_shards,
                overrides,
                usage_info,
                metrics,
                cache,
                reporter,
                &mut stream,
            );
            match published {
                Ok((usage, carried)) => Ok(StaticsPublishResult {
                    usage,
                    shards: carried,
                    writer: stream.map(ShardStream::finish),
                }),
                Err(error) => Err(match stream {
                    Some(stream) => stream.abandon(error),
                    None => error,
                }),
            }
        }
    }
}

/// Builds a full rebuild's merged geometry shard by shard, sending each fresh shard to the
/// background writer as soon as it is complete, then publishes `usage.data`. Returns the usage
/// entry and the carried shards.
///
/// The writer starts on the first fresh shard and is stored in `stream`, so the caller can stop it
/// when this fails. No writer starts when every shard carries.
#[allow(clippy::too_many_arguments)]
fn publish_streamed_rebuild(
    streamed: StreamedRebuild<'_>,
    ctx: &StageContext<'_>,
    writes: &PublicationWrites,
    current_state: &mut GenerationState,
    previous_state: Option<&GenerationState>,
    base_shards: &[Option<&RequiredArtifact>; STATIC_MESH_SHARD_COUNT],
    overrides: &StaticOverrides,
    usage_info: &mut UsageInfo<'_>,
    metrics: &mut GenerationMetrics,
    cache: &mut CacheMetadata,
    reporter: &mut dyn ProgressReporter,
    stream: &mut Option<ShardStream>,
) -> Result<(RequiredArtifact, Vec<RequiredArtifact>)> {
    let StreamedRebuild {
        distant_statics,
        merge_plan,
        mut ordinary_by_shard,
        simplifier_config,
        subterrain_margin,
        can_carry_shards,
        previous_usage,
    } = streamed;
    let settings = &ctx.job.settings;
    let queue_capacity = shard_queue_capacity(&merge_plan);

    let mut ordered_keys = Vec::new();
    let mut static_mesh_shards: [StaticShardState; STATIC_MESH_SHARD_COUNT] =
        std::array::from_fn(|_| StaticShardState::default());
    let mut carried = Vec::with_capacity(STATIC_MESH_SHARD_COUNT);
    let mut written_shard_ids = Vec::new();

    let merge_metrics = run_stage(GenerationStage::WriteStaticMeshes, reporter, || {
        // Besides the merge, this span covers shard fingerprinting and any wait for queue space.
        let merge_span = merge_geometry_span();
        let _guard = merge_span.enter();

        let mut merged_static_count = 0;
        let mut merged_counts = (0, 0, 0);
        let merge_metrics = build_merge_geometry_by_shard(
            &merge_plan,
            static_mesh_shard_id,
            STATIC_MESH_SHARD_COUNT,
            MERGE_GEOMETRY_BATCH_GROUPS,
            &distant_statics,
            simplifier_config,
            Some(SubterrainCull::new(&usage_info.terrain_cells, subterrain_margin)),
            ctx.vfs,
            settings.door_size_multiplier,
            |shard_id, merged| -> Result<()> {
                // Tally the merged half before it joins the shard's ordinary records.
                let (subset_count, vertex_count, triangle_count) = summarize_distant_statics(&merged);
                merged_static_count += merged.len();
                merged_counts.0 += subset_count;
                merged_counts.1 += vertex_count;
                merged_counts.2 += triangle_count;

                let mut shard = std::mem::take(&mut ordinary_by_shard[shard_id]);
                shard.extend(merged);
                // Shards arrive in id order, so sorting each by key bytes reproduces the global
                // shard-major/key-byte order that usage ordinals index.
                shard.sort_unstable_by(|left, _, right, _| left.as_bytes().cmp(right.as_bytes()));
                ordered_keys.extend(shard.keys().cloned());

                let records = shard.keys().map(|key| StaticRecordKey::parse(key)).collect();
                let shard_state = shard_state_of(shard_id, &shard, records)?;
                // Compare (and thus borrow) `shard_state` before moving it into the shard-state array.
                let carry = can_carry_shards
                    && previous_state.is_some_and(|state| state.static_mesh_shards[shard_id] == shard_state)
                    && base_shards[shard_id].is_some();
                if carry {
                    carried.push(base_shards[shard_id].expect("checked shard inventory").clone());
                } else {
                    let path = ctx.output_paths.static_mesh_shard_paths[shard_id].clone();
                    let writer = stream.get_or_insert_with(|| ShardStream::spawn(queue_capacity, writes.clone()));
                    writer.send((shard_id, path, shard))?;
                    written_shard_ids.push(shard_id as u8);
                }
                static_mesh_shards[shard_id] = shard_state;
                Ok(())
            },
        )?;
        record_merged_pack_metrics(&merge_span, merged_static_count, merged_counts);
        Ok(merge_metrics)
    })?;
    // Free the merge inputs before usage serialization and the atlas render, so neither carries
    // them. Before the merge moved into publication, both ran after these were gone.
    drop(distant_statics);
    drop(merge_plan);

    cache.static_shards.merge_groups_geometry_built = merge_metrics.group_count;
    metrics.statics.merge_simplification = merge_metrics;
    metrics.statics.after_merge_static_count = ordered_keys.len();
    record_shard_publication(cache, written_shard_ids);
    if stream.is_none() {
        cache.writes.static_meshes = Some(OutputWriteDecision::SkippedUnchanged);
    }
    current_state.static_mesh_shards = static_mesh_shards;

    let ordinals = crate::usage::StaticOrdinalView::from_ordered_keys(ordered_keys);
    reconcile_usage_with_ordinals(usage_info, &ordinals, metrics);
    let usage_bytes =
        crate::usage::serialize_usage_data(usage_info, &ordinals, &overrides.dynamic_vis, settings.min_static_size)?;
    let usage = publish_usage(&usage_bytes, previous_usage, ctx, writes, cache, reporter)?;
    Ok((usage, carried))
}

/// Chooses how many finished shards a full rebuild may queue ahead of the shard writer.
///
/// With [`UNBOUNDED_SHARD_QUEUE_MIN_MEMORY`] or more installed, every shard may queue, so the merge
/// never waits on the disk. Smaller machines queue only as many shards as one merge batch completes,
/// so packed shards waiting on a slow disk stay near one batch's worth instead of growing toward the
/// whole bundle. The merge may then run at disk speed. Output does not depend on the capacity.
fn shard_queue_capacity(merge_plan: &MergePlan<'_>) -> usize {
    let installed_memory = distantland_diagnostics::memory::installed_physical_memory();
    let capacity = match installed_memory {
        Some(bytes) if bytes >= UNBOUNDED_SHARD_QUEUE_MIN_MEMORY => STATIC_MESH_SHARD_COUNT,
        // A plan with almost no merge groups still gets two slots.
        _ => max_shards_completed_per_batch(merge_plan, static_mesh_shard_id, MERGE_GEOMETRY_BATCH_GROUPS).max(2),
    };
    info!(capacity, installed_memory_bytes = ?installed_memory, "Static shard queue capacity");
    capacity
}

/// The background writer of a streamed full rebuild, and the bounded queue that feeds it.
struct ShardStream {
    sender: SyncSender<ShardWrite>,
    handle: StaticMeshesWrite,
    /// Whether a send found the writer gone, in which case its own error explains the failure.
    writer_stopped: bool,
}

impl ShardStream {
    fn spawn(capacity: usize, writes: PublicationWrites) -> Self {
        let (sender, receiver) = sync_channel(capacity);
        Self {
            sender,
            handle: spawn_static_shard_writer(receiver, writes),
            writer_stopped: false,
        }
    }

    /// Queues `shard` for writing, blocking while the queue is full.
    fn send(&mut self, shard: ShardWrite) -> Result<()> {
        if self.sender.send(shard).is_err() {
            self.writer_stopped = true;
            anyhow::bail!("static shard writer stopped before every shard was sent");
        }
        Ok(())
    }

    /// Closes the queue, so the writer finishes once it has written what is queued.
    fn finish(self) -> StaticMeshesWrite {
        drop(self.sender);
        self.handle
    }

    /// Stops the writer after publication failed with `error`, and returns the error to report.
    ///
    /// The writer is joined, because a detached one would keep writing shard files after the
    /// writer session releases `.writer.lock`. The queue closes first, because until then the
    /// serializer waits on it and the join would never return. When a send found the writer gone,
    /// the writer's own error is the cause and replaces `error`.
    fn abandon(self, error: anyhow::Error) -> anyhow::Error {
        let writer_stopped = self.writer_stopped;
        let writer_result = self.finish().join();
        if !writer_stopped {
            return error;
        }
        match writer_result {
            Ok(Err(writer_error)) => writer_error,
            Err(_) => anyhow::anyhow!("static shard writer thread panicked"),
            Ok(Ok(_)) => error,
        }
    }
}

/// Spawns the background static-shard writer over `shards`, which may be a prepared list or the
/// receiving end of a queue that a producer is still filling.
///
/// The `io.write_static_meshes_async` span counts the subsets, vertices, and triangles of the shards
/// this writer wrote.
fn spawn_static_shard_writer(
    shards: impl IntoIterator<Item = ShardWrite> + Send + 'static,
    writes: PublicationWrites,
) -> StaticMeshesWrite {
    std::thread::spawn(move || {
        let outer_span = info_span!(
            "io.write_static_meshes_async",
            report = true,
            written_shard_count = field::Empty,
            subset_count = field::Empty,
            vertex_count = field::Empty,
            triangle_count = field::Empty,
        );
        let _outer_guard = outer_span.enter();

        // A rendezvous channel keeps only the shard being written and the next shard
        // being serialized resident while still overlapping the two operations.
        let (serialized_tx, serialized_rx) = std::sync::mpsc::sync_channel(0);
        let serializer_span = info_span!(
            parent: &outer_span,
            "io.serialize_static_meshes_pipeline",
            report = true,
        );
        let serializer = std::thread::spawn(move || -> Result<(usize, usize, usize)> {
            let _guard = serializer_span.enter();
            let mut written_counts = (0, 0, 0);
            for (shard_id, path, packed) in shards {
                let serialize_started = Instant::now();
                let bytes = crate::statics::serialize_static_meshes(&packed)?;
                let serialization_us = u64::try_from(serialize_started.elapsed().as_micros()).unwrap_or(u64::MAX);
                let (subset_count, vertex_count, triangle_count) = summarize_distant_statics(&packed);
                written_counts.0 += subset_count;
                written_counts.1 += vertex_count;
                written_counts.2 += triangle_count;
                // Free the records before waiting on the writer, so only the bytes stay resident.
                drop(packed);
                serialized_tx
                    .send((shard_id, path, bytes, serialization_us))
                    .map_err(|_| anyhow::anyhow!("static shard writer stopped before serialization completed"))?;
            }
            Ok(written_counts)
        });

        let write_result: Result<Vec<RequiredArtifact>> = (|| {
            let mut artifacts = Vec::new();
            for (shard_id, path, bytes, serialization_us) in serialized_rx {
                let span = info_span!(
                    "io.write_static_mesh_shard",
                    report = true,
                    shard_id = shard_id as u64,
                    path = field::display(path.display()),
                    serialization_us,
                );
                let _guard = span.enter();
                let written = writes.write_durable(&path, bytes, SyncClass::Payload)?;
                artifacts.push(artifact_from_written(
                    ArtifactKind::StaticShard,
                    static_mesh_shard_relative_path(shard_id),
                    written.byte_length,
                    written.content_blake3,
                ));
            }
            Ok(artifacts)
        })();

        let serializer_result = serializer
            .join()
            .map_err(|_| anyhow::anyhow!("static shard serializer thread panicked"))
            .and_then(|result| result);
        match (write_result, serializer_result) {
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
            (Ok(artifacts), Ok((subset_count, vertex_count, triangle_count))) => {
                record_usize(&outer_span, "written_shard_count", artifacts.len());
                record_usize(&outer_span, "subset_count", subset_count);
                record_usize(&outer_span, "vertex_count", vertex_count);
                record_usize(&outer_span, "triangle_count", triangle_count);
                Ok(artifacts)
            }
        }
    })
}

/// Writes `usage.data` unless the previous artifact already holds these exact bytes, and returns
/// the inventory entry either way.
fn publish_usage(
    usage_bytes: &[u8],
    previous_usage: Option<RequiredArtifact>,
    ctx: &StageContext<'_>,
    writes: &PublicationWrites,
    cache: &mut CacheMetadata,
    reporter: &mut dyn ProgressReporter,
) -> Result<RequiredArtifact> {
    let usage_hash = *blake3::hash(usage_bytes).as_bytes();
    let usage = if !ctx.force_rebuild()
        && previous_usage
            .as_ref()
            .is_some_and(|entry| entry.byte_length == usage_bytes.len() as u64 && entry.content_blake3 == usage_hash)
    {
        cache.writes.usage_data = Some(OutputWriteDecision::SkippedUnchanged);
        previous_usage.expect("checked previous usage")
    } else {
        let written = run_stage(GenerationStage::WriteUsageData, reporter, || {
            let _stage_guard = info_span!("stage.write_usage_data", report = true).entered();
            Ok(writes.write_durable(&ctx.output_paths.usage_data_path, usage_bytes, SyncClass::SmallArtifact)?)
        })?;
        cache.writes.usage_data = Some(OutputWriteDecision::Written);
        artifact_from_written(
            ArtifactKind::Usage,
            "statics\\usage.data",
            written.byte_length,
            written.content_blake3,
        )
    };
    Ok(usage)
}

/// Opens the merge-geometry stage span, including the fields describing what it packed.
fn merge_geometry_span() -> Span {
    info_span!(
        "stage.build_merge_geometry",
        report = true,
        packed_merged_static_count = field::Empty,
        packed_merged_subset_count = field::Empty,
        packed_merged_vertex_count = field::Empty,
        packed_merged_triangle_count = field::Empty,
    )
}

/// Records what the merge build packed onto its own stage span.
///
/// Merged records are packed inside the merge pass and never reach `stage.convert_statics`, so
/// that stage's counts describe ordinary statics alone. Reporting the merged half here keeps the
/// two spans summing to the whole rather than leaving merged geometry unaccounted for.
fn record_merged_pack_metrics(
    span: &Span,
    merged_static_count: usize,
    (subset_count, vertex_count, triangle_count): (usize, usize, usize),
) {
    record_usize(span, "packed_merged_static_count", merged_static_count);
    record_usize(span, "packed_merged_subset_count", subset_count);
    record_usize(span, "packed_merged_vertex_count", vertex_count);
    record_usize(span, "packed_merged_triangle_count", triangle_count);
}

/// Orders packed statics shard-major, then by key bytes, for stable runtime ordinals.
///
/// A streamed full rebuild produces the same order without this, by emitting shards in id order
/// and sorting each one by key bytes.
fn sort_packed_statics(distant_statics: &mut crate::PackedDistantStatics) {
    distant_statics.sort_unstable_by(|left_key, _, right_key, _| {
        static_mesh_shard_id(left_key)
            .cmp(&static_mesh_shard_id(right_key))
            .then_with(|| left_key.as_bytes().cmp(right_key.as_bytes()))
    });
}

/// Converts intermediate statics into final shard-major/key order for stable runtime ordinals.
pub(super) fn finalize_distant_statics(
    distant_statics: DistantStatics,
    vfs: &Vfs,
    door_size_multiplier: f32,
) -> crate::PackedDistantStatics {
    let span = info_span!(
        "statics.pack_records",
        report = true,
        source_static_count = distant_statics.len() as u64,
        packed_static_count = field::Empty
    );
    let _guard = span.enter();
    let mut distant_statics: crate::PackedDistantStatics = distant_statics
        .into_par_iter()
        .map(|(key, value)| (key, value.into_distant_static(vfs, door_size_multiplier)))
        .collect();
    sort_packed_statics(&mut distant_statics);
    record_usize(&span, "packed_static_count", distant_statics.len());
    distant_statics
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::mge_xe::distant_statics::StaticType;
    use crate::{DistantReference, StableRefKey};
    use glam::Vec3;

    fn bounded_static(radius: f32, static_type: StaticType) -> crate::DistantStatic {
        crate::DistantStatic {
            bounding_sphere: tes3::nif::NiBound {
                center: Vec3::splat(radius),
                radius,
            },
            bounding_box: crate::mge_xe::distant_statics::BoundingBox {
                min: Vec3::splat(-radius),
                max: Vec3::splat(radius),
            },
            static_type,
            ..crate::DistantStatic::default()
        }
    }

    const DEFAULT_DOOR_SIZE_MULTIPLIER: f32 = 2.0;

    fn empty_vfs() -> crate::Vfs {
        crate::Vfs {
            ini_path: std::path::PathBuf::from("Morrowind.ini"),
            data_dirs: vec![],
            active_plugins: vec![],
            archives: vec![],
            maps: crate::vfs::directory_map::DirectoryMaps::default(),
        }
    }

    fn reference(id: &'static str) -> DistantReference<'static> {
        DistantReference {
            id: Cow::Borrowed(id),
            deleted: false,
            persistent: false,
            translation: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: 1.0,
            vis_index: 0,
        }
    }

    #[test]
    fn dirty_cell_partner_collection_matches_pre_optimize_eligibility() {
        let mut usage = UsageInfo::default();
        for (index, id, translation, vis_index) in [
            (1, "partner.nif", Vec3::ZERO, 0),
            (2, "grass.nif", Vec3::ZERO, 0),
            (3, "tiny.nif", Vec3::ZERO, 0),
            (4, "dynamic.nif", Vec3::ZERO, 1),
            (5, "other_cell.nif", Vec3::new(8192.0, 0.0, 0.0), 0),
        ] {
            usage.exterior_references_mut().insert(
                StableRefKey::test(index),
                DistantReference {
                    id: Cow::Borrowed(id),
                    deleted: false,
                    persistent: false,
                    translation,
                    rotation: Vec3::ZERO,
                    scale: 1.0,
                    vis_index,
                },
            );
        }
        let distant_statics = DistantStatics::from_iter([
            ("partner.nif".to_owned(), bounded_static(32.0, StaticType::StaticAuto)),
            ("grass.nif".to_owned(), bounded_static(40.0, StaticType::StaticGrass)),
            ("tiny.nif".to_owned(), bounded_static(31.0, StaticType::StaticAuto)),
            ("dynamic.nif".to_owned(), bounded_static(40.0, StaticType::StaticAuto)),
            ("other_cell.nif".to_owned(), bounded_static(40.0, StaticType::StaticAuto)),
        ]);

        assert_eq!(
            collect_dirty_cell_partners(
                &usage,
                &distant_statics,
                &HashSet::from([super::super::units::MergeUnitKey::new(0, 0)]),
            ),
            HashSet::from(["partner.nif".to_owned()])
        );
    }

    #[test]
    fn retains_only_statics_selected_by_surviving_placements() {
        let mut usage = UsageInfo::default();
        usage
            .exterior_references_mut()
            .insert(StableRefKey::test(1), reference("exterior.nif"));
        usage.cells.insert(
            "Interior".to_owned(),
            [(StableRefKey::test(2), reference("interior.nif"))].into_iter().collect(),
        );
        let mut statics = DistantStatics::from_iter([
            ("exterior.nif".to_owned(), crate::DistantStatic::default()),
            ("interior.nif".to_owned(), crate::DistantStatic::default()),
            ("unplaced.nif".to_owned(), crate::DistantStatic::default()),
        ]);

        let removed = retain_referenced_statics(&mut statics, &usage);

        assert_eq!(
            statics.keys().map(String::as_str).collect_vec(),
            ["exterior.nif", "interior.nif"]
        );
        assert_eq!(removed.keys().map(String::as_str).collect_vec(), ["unplaced.nif"]);
    }

    /// A degraded owner-partial attempt leaves the trimmed member meshes restorable, so the full
    /// rebuild's merge pass can still resolve every group member it planned.
    #[test]
    fn restored_merge_members_survive_a_fallback_to_the_full_merge() {
        let mut usage = UsageInfo::default();
        for (index, id, translation) in [(1, "left.nif", Vec3::ZERO), (2, "right.nif", Vec3::new(256.0, 0.0, 0.0))] {
            usage.exterior_references_mut().insert(
                StableRefKey::test(index),
                DistantReference {
                    translation,
                    ..reference(id)
                },
            );
        }
        let mut statics = DistantStatics::from_iter([
            ("left.nif".to_owned(), bounded_static(40.0, StaticType::StaticAuto)),
            ("right.nif".to_owned(), bounded_static(40.0, StaticType::StaticAuto)),
        ]);

        let plan = plan_exterior_merge_groups(&statics, &usage, 8192.0);
        assert_eq!(plan.group_count(), 1);
        apply_merge_usage(&plan, &mut usage);

        // The merge swallowed both members' placements, so the partial path's trim empties the map.
        let removed = retain_referenced_statics(&mut statics, &usage);
        assert!(statics.is_empty());

        statics.extend(removed);
        // Without the restore this lookup of each planned member's source mesh panics. These
        // members carry no subsets, so the merged record is empty and never reaches the packed
        // map; the member tally is what proves both lookups resolved.
        let (metrics, _) = build_merge_geometry(
            &plan,
            &CellFilter::All,
            &statics,
            crate::StaticMeshSimplifierConfig::default(),
            None,
            &empty_vfs(),
            DEFAULT_DOOR_SIZE_MULTIPLIER,
        );
        assert_eq!(metrics.member_count, 2);
    }

    #[test]
    fn final_ordinal_reconciliation_removes_dangling_references() {
        let mut usage = UsageInfo::default();
        for (index, id) in [(1, "placed.nif"), (2, "missing.nif")] {
            usage
                .exterior_references_mut()
                .insert(StableRefKey::test(index), reference(id));
        }
        let ordinals = crate::usage::StaticOrdinalView::from_ordered_keys(["placed.nif".to_owned()]);
        let mut metrics = GenerationMetrics::default();

        reconcile_usage_with_ordinals(&mut usage, &ordinals, &mut metrics);

        assert_eq!(usage.exterior_references_count(), 1);
        assert_eq!(metrics.usage.total_reference_count_after_merge, 1);
        assert_eq!(metrics.usage.exterior_reference_count_after_merge, 1);
    }

    #[test]
    fn cached_bounds_restore_clean_meshes_and_capture_sorted_ordinary_entries() {
        let mut distant_statics = DistantStatics::from_iter([
            ("z_dirty.nif".to_owned(), bounded_static(2.0, StaticType::StaticAuto)),
            ("a_clean.nif".to_owned(), bounded_static(1.0, StaticType::StaticAuto)),
            (
                "CELL (0, 0) GROUP (0)".to_owned(),
                bounded_static(3.0, StaticType::StaticAuto),
            ),
        ]);
        let previous = vec![(
            "a_clean.nif".to_owned(),
            OptimizedMeshBounds {
                center: [10.0; 3],
                radius: 10.0,
                box_min: [-10.0; 3],
                box_max: [10.0; 3],
            },
        )];
        assert_eq!(
            remaining_unoptimized_meshes(&distant_statics, &HashSet::from(["z_dirty.nif".to_owned()])),
            HashSet::from(["a_clean.nif".to_owned()])
        );
        restore_optimized_bounds(
            &mut distant_statics,
            &HashSet::from(["z_dirty.nif".to_owned(), "CELL (0, 0) GROUP (0)".to_owned()]),
            &previous,
        );

        assert_eq!(distant_statics["a_clean.nif"].bounding_sphere.radius, 10.0);
        assert_eq!(distant_statics["z_dirty.nif"].bounding_sphere.radius, 2.0);
        assert_eq!(
            capture_optimized_bounds(&distant_statics)
                .into_iter()
                .map(|(key, _)| key)
                .collect_vec(),
            ["a_clean.nif", "z_dirty.nif"]
        );
    }
}
