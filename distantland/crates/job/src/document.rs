//! Tolerant TOML loading, serialization, and comment annotation of generation job documents.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::job::{GenerationJob, GenerationJobWarning, GenerationSettings, default_auto_sync_plugins};
use crate::tolerant::{
    PathSegment, deserialize, deserialize_ignored, display_path, dotted_segments, error_segments, remove_bad_value,
};

/// Current embedded generation job schema version.
pub const GENERATION_JOB_FILE_VERSION: u32 = 3;

/// Root table owned by the distant-land generator in `mgeXE.toml`.
pub const GENERATION_JOB_NAMESPACE: &str = "generation";

const fn current_generation_job_version() -> u32 {
    GENERATION_JOB_FILE_VERSION
}

/// A generation job loaded from parseable TOML, plus recoverable schema warnings.
#[derive(Clone, Debug)]
pub struct GenerationJobLoad {
    /// Effective job after invalid values have fallen back to defaults.
    pub job: GenerationJob,
    /// Problems encountered while loading the job.
    pub warnings: Vec<GenerationJobWarning>,
    /// Whether the source document contained the owned `[generation]` namespace.
    pub namespace_present: bool,
}

#[derive(Debug, Default, Deserialize)]
struct MgeConfigFile {
    #[serde(default)]
    generation: Option<GenerationJobFile>,
}

#[derive(Serialize)]
struct MgeConfigJob<'a> {
    generation: GenerationJobFileRef<'a>,
}

/// Borrowing serialization mirror of [`GenerationJobFile`].
///
/// Job fields are mirrored so additions to [`crate::job::GenerationJob`] remain compile-time visible here.
#[derive(Serialize)]
struct GenerationJobFileRef<'a> {
    version: u32,
    morrowind_ini: &'a Option<PathBuf>,
    data_dirs: &'a Option<Vec<PathBuf>>,
    plugins: &'a Option<Vec<PathBuf>>,
    grass_plugins: &'a Option<Vec<PathBuf>>,
    output_root: &'a Option<PathBuf>,
    auto_sync_plugins: bool,
    settings: &'a GenerationSettings,
}

impl<'a> GenerationJobFileRef<'a> {
    /// Borrows `job`'s fields at the job table's top level, stamped with the current version.
    ///
    /// The exhaustive destructuring is intentional: adding a field to [`crate::job::GenerationJob`] must fail
    /// compilation until the field is mirrored here.
    fn new(job: &'a GenerationJob) -> Self {
        let GenerationJob {
            morrowind_ini,
            data_dirs,
            plugins,
            grass_plugins,
            output_root,
            auto_sync_plugins,
            settings,
        } = job;
        Self {
            version: GENERATION_JOB_FILE_VERSION,
            morrowind_ini,
            data_dirs,
            plugins,
            grass_plugins,
            output_root,
            auto_sync_plugins: *auto_sync_plugins,
            settings,
        }
    }
}

/// Versioned wrapper used when loading or writing job files.
///
/// The job's fields live directly in this table rather than under a nested `job` key. They are
/// mirrored here by hand rather than flattened from [`GenerationJob`], so a new job field fails to
/// compile until it is listed in `into_job` and in `GenerationJobFileRef`.
#[derive(Clone, Debug, Deserialize)]
pub struct GenerationJobFile {
    /// Job file schema version. Mismatches warn and normalize on the next save.
    #[serde(default = "current_generation_job_version")]
    pub version: u32,
    /// See [`crate::job::GenerationJob::morrowind_ini`].
    #[serde(default)]
    pub morrowind_ini: Option<PathBuf>,
    /// See [`crate::job::GenerationJob::data_dirs`].
    #[serde(default)]
    pub data_dirs: Option<Vec<PathBuf>>,
    /// See [`crate::job::GenerationJob::plugins`].
    #[serde(default)]
    pub plugins: Option<Vec<PathBuf>>,
    /// See [`crate::job::GenerationJob::grass_plugins`].
    #[serde(default)]
    pub grass_plugins: Option<Vec<PathBuf>>,
    /// See [`crate::job::GenerationJob::output_root`].
    #[serde(default)]
    pub output_root: Option<PathBuf>,
    /// See [`crate::job::GenerationJob::auto_sync_plugins`].
    ///
    /// Field-level `default` rather than the struct's, because this one is not `false`: a v3 file
    /// written before the key existed must deserialize as opted in, matching a fresh job.
    #[serde(default = "default_auto_sync_plugins")]
    pub auto_sync_plugins: bool,
    /// See [`crate::job::GenerationJob::settings`].
    #[serde(default)]
    pub settings: GenerationSettings,
}

impl GenerationJobFile {
    /// Returns the generation request described by this file, discarding the version.
    pub fn into_job(self) -> GenerationJob {
        let Self {
            version: _,
            morrowind_ini,
            data_dirs,
            plugins,
            grass_plugins,
            output_root,
            auto_sync_plugins,
            settings,
        } = self;
        GenerationJob {
            morrowind_ini,
            data_dirs,
            plugins,
            grass_plugins,
            output_root,
            auto_sync_plugins,
            settings,
        }
    }
}

/// Loads a versioned generation job file without rebasing relative paths.
///
/// Relative paths in the returned job retain Rust/OS process-current-directory semantics.
/// Call `resolve_generation_job_paths` when a host wants job-file-directory semantics.
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not valid TOML. Recoverable
/// schema problems are logged and use local defaults.
pub fn load_generation_job_file(path: &Path) -> Result<GenerationJob> {
    let loaded = load_generation_job_file_with_warnings(path)?;
    for warning in &loaded.warnings {
        tracing::warn!(path = %warning.path, "generation job setting ignored: {}", warning.message);
    }
    Ok(loaded.job)
}

/// Loads a generation job while retaining recoverable schema diagnostics.
///
/// TOML syntax errors remain fatal. Unknown keys and invalid values inside the
/// owned namespace are ignored locally so the rest of the job remains usable.
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not valid TOML.
pub fn load_generation_job_file_with_warnings(path: &Path) -> Result<GenerationJobLoad> {
    let source =
        fs::read_to_string(path).with_context(|| format!("Failed to read generation job file {}", path.display()))?;
    let mut document: toml_edit::DocumentMut = source
        .parse()
        .with_context(|| format!("Failed to parse generation job file {}", path.display()))?;
    let declared_version = document
        .get(GENERATION_JOB_NAMESPACE)
        .and_then(toml_edit::Item::as_table)
        .and_then(|table| table.get("version"))
        .and_then(toml_edit::Item::as_integer)
        .and_then(|version| u32::try_from(version).ok());
    let namespace_present = document.get(GENERATION_JOB_NAMESPACE).is_some();
    let mut warnings = Vec::new();
    let mut reset_namespace = false;

    let job_file = loop {
        match deserialize::<MgeConfigFile>(&document) {
            Ok(config) => {
                let Some(job_file) = config.generation else {
                    return Ok(GenerationJobLoad {
                        job: GenerationJob::default(),
                        warnings,
                        namespace_present,
                    });
                };
                let Some(issue) = job_file.settings.validation_issues().into_iter().next() else {
                    break job_file;
                };
                let path = format!("{GENERATION_JOB_NAMESPACE}.settings.{}", issue.path);
                let segments = dotted_segments(&path);
                if remove_bad_value(&mut document, &segments) {
                    warnings.push(GenerationJobWarning {
                        path,
                        message: format!("{}; using the default", issue.message),
                    });
                    continue;
                }
            }
            Err(error) => {
                let segments = error_segments(error.path());
                if !segments.is_empty() && remove_bad_value(&mut document, &segments) {
                    warnings.push(GenerationJobWarning {
                        path: display_path(&segments),
                        message: format!("{}; using the default", error.inner()),
                    });
                    continue;
                }
            }
        }

        if reset_namespace {
            return Ok(GenerationJobLoad {
                job: GenerationJob::default(),
                warnings,
                namespace_present,
            });
        }
        reset_namespace = true;
        document.remove(GENERATION_JOB_NAMESPACE);
        warnings.push(GenerationJobWarning {
            path: GENERATION_JOB_NAMESPACE.into(),
            message: "generation settings could not be decoded; using defaults".into(),
        });
    };

    let (_, ignored) =
        deserialize_ignored::<MgeConfigFile>(&document).context("Failed to inspect ignored generation job keys")?;
    for segments in ignored {
        if !matches!(segments.first(), Some(PathSegment::Key(root)) if root == GENERATION_JOB_NAMESPACE)
            || segments.len() == 1
        {
            continue;
        }
        warnings.push(GenerationJobWarning {
            path: display_path(&segments),
            message: "unknown key was ignored and will be removed when saved".into(),
        });
    }
    if let Some(version) = declared_version
        && version != GENERATION_JOB_FILE_VERSION
    {
        warnings.push(GenerationJobWarning {
            path: format!("{GENERATION_JOB_NAMESPACE}.version"),
            message: format!(
                "version {version} differs from this build's version {GENERATION_JOB_FILE_VERSION}; saving will write {GENERATION_JOB_FILE_VERSION}"
            ),
        });
    }

    Ok(GenerationJobLoad {
        job: job_file.into_job(),
        warnings,
        namespace_present,
    })
}

/// Serializes a generation job as the owned namespace of a full `mgeXE.toml` document.
///
/// The document is annotated with a one-line comment above each key so the generator's table
/// matches the house style of the rest of `mgeXE.toml`. The host splices this table into the
/// live document verbatim, so the formatting chosen here is what reaches disk.
///
/// # Errors
///
/// Returns an error if TOML serialization fails.
pub fn serialize_generation_job_document(job: &GenerationJob) -> Result<String> {
    let rendered = toml::to_string_pretty(&MgeConfigJob {
        generation: GenerationJobFileRef::new(job),
    })?;
    let mut document: toml_edit::DocumentMut = rendered.parse().context("Serialized generation job is not valid TOML")?;
    annotate_generation_job_document(&mut document);
    Ok(document.to_string())
}

/// One-line explanations emitted above each key of the `[generation]` table.
const GENERATION_KEY_COMMENTS: &[(&str, &str)] = &[
    ("version", "Generation format version. Updated automatically on save."),
    (
        "morrowind_ini",
        "Path to Morrowind.ini. Omit to use the default installation.",
    ),
    (
        "data_dirs",
        "Extra data folders searched after Data Files. Later entries win.",
    ),
    ("plugins", "Plugin load order used for generation, kept in this exact order."),
    ("grass_plugins", "Generator-only grass plugins, outside the game load order."),
    (
        "output_root",
        "Base data folder. The generator writes output under distantland\\ inside it.",
    ),
    (
        "auto_sync_plugins",
        "Re-read the active plugin list from Morrowind.ini on every run.",
    ),
];

/// One-line explanations emitted above each key of `[generation.settings]`.
const SETTINGS_KEY_COMMENTS: &[(&str, &str)] = &[
    (
        "min_static_size",
        "Minimum bounding-sphere radius in game units for a static to be included.",
    ),
    (
        "max_static_texture_long_axis",
        "Maximum longer edge in texels for statics. Raise only for stacked atlases.",
    ),
    (
        "max_static_texture_short_axis",
        "Maximum shorter edge in texels for static textures and stacked atlas tiles.",
    ),
    (
        "max_static_atlas_size",
        "Maximum static atlas page size in texels, power of two.",
    ),
    (
        "grass_density",
        "Fraction of generated grass instances to keep, from 0.0 to 1.0.",
    ),
    (
        "force_rebuild",
        "Rebuild all distant-land files even when existing output is current.",
    ),
    (
        "use_override_list",
        "Apply the static override files listed in override_files.",
    ),
    ("override_files", "Override .ovr, .txt, or TOML files applied in order."),
    (
        "use_plugin_metadata",
        "Load mod-provided -metadata.toml files for active plugins.",
    ),
    ("include_activators", "Include activator objects in distant statics."),
    (
        "include_misc",
        "Include containers, lights, and misc objects. Doors are always included.",
    ),
    (
        "include_behaves_like_exterior",
        "Include interior cells flagged to behave like exteriors.",
    ),
    ("include_interiors_with_water", "Include interior cells that contain water."),
    ("include_large_interiors", "Include large interior cells in distant statics."),
    (
        "exclude_script_disable_targets",
        "Exclude persistent references that a script disables with SomeId->Disable.",
    ),
    (
        "generate_terrain",
        "Generate distant terrain meshes and textures alongside statics.",
    ),
    (
        "max_terrain_texture_size",
        "Maximum width and height of a single terrain tile texture, in texels.",
    ),
    (
        "max_terrain_atlas_size",
        "Maximum width and height of the terrain texture atlas, in texels.",
    ),
    (
        "max_terrain_control_texture_size",
        "Maximum width and height of terrain control maps, in texels.",
    ),
    (
        "max_terrain_control_texture_bytes",
        "Maximum estimated memory size in bytes for terrain control maps.",
    ),
    (
        "terrain_detail",
        "Terrain detail. Accepts ultra_high, very_high, high, medium, or low.",
    ),
    (
        "terrain_mesh_smoothed_normal_weight",
        "Weight of smoothed normals when simplifying terrain.",
    ),
    (
        "terrain_mesh_color_weight",
        "Weight of vertex colors when simplifying terrain.",
    ),
    (
        "static_mesh_target_error",
        "Relative geometric error limit for static mesh simplification.",
    ),
    (
        "static_mesh_normal_weight",
        "Weight of vertex normals when simplifying statics.",
    ),
    (
        "static_mesh_color_weight",
        "Weight of vertex colors when simplifying statics.",
    ),
    (
        "static_mesh_merge_error_multiplier",
        "Extra error multiplier for merged static groups. Set 1.0 to disable.",
    ),
    (
        "door_size_multiplier",
        "Multiplies door size so distant doors stay visible with their buildings.",
    ),
    (
        "merge_group_radius",
        "Maximum radius in game units for merging nearby statics into one batch.",
    ),
    ("texture_dedupe_mode", "Texture deduplication mode. Accepts off or exact."),
    (
        "deep_water_static_cull_depth",
        "Depth below water in game units past which to skip non-grass statics.",
    ),
    ("static_texture_sizing", "Downscaling settings for static textures."),
];

/// One-line explanations emitted above each key of the `static_texture_sizing` table.
const STATIC_TEXTURE_SIZING_KEY_COMMENTS: &[(&str, &str)] = &[
    (
        "mode",
        "Texture downscaling mode. Accepts off, report, downscale_opaque, or downscale.",
    ),
    (
        "protected_density",
        "Minimum texel density in texels per game unit to preserve when downscaling.",
    ),
    (
        "min_texture_size",
        "Smallest longest edge in texels after downscaling. Never enlarges sources.",
    ),
    (
        "max_mip_reduction",
        "Maximum number of mip halvings during downscaling, from 0 to 6.",
    ),
];

/// Writes the per-key comments into an already-serialized job document.
fn annotate_generation_job_document(document: &mut toml_edit::DocumentMut) {
    let Some(generation) = document[GENERATION_JOB_NAMESPACE].as_table_mut() else {
        return;
    };
    annotate_table(generation, GENERATION_KEY_COMMENTS);

    let Some(settings) = generation["settings"].as_table_mut() else {
        return;
    };
    settings
        .decor_mut()
        .set_prefix("\n# Settings for distant-land generation.\n");
    annotate_table(settings, SETTINGS_KEY_COMMENTS);

    // Trails the other settings as its own sub-table because it is the last field of
    // `GenerationSettings`; an inline table here would carry no line comments.
    if let Some(sizing) = settings["static_texture_sizing"].as_table_mut() {
        sizing
            .decor_mut()
            .set_prefix("\n# Downscaling settings for static textures.\n");
        annotate_table(sizing, STATIC_TEXTURE_SIZING_KEY_COMMENTS);
    }
}

/// Prefixes each key of `table` with its `# ` comment, preserving existing separation.
///
/// Keys absent from `comments` are left undecorated; `every_emitted_key_has_a_comment` fails if
/// the generator emits such a key.
fn annotate_table(table: &mut toml_edit::Table, comments: &[(&str, &str)]) {
    for (mut key, item) in table.iter_mut() {
        // A sub-table renders from its own header decor; decorating the key here would splice
        // the comment into the middle of the `[a.b]` header instead.
        if item.is_table() || item.is_array_of_tables() {
            continue;
        }
        let Some((_, comment)) = comments.iter().find(|(name, _)| *name == key.get()) else {
            continue;
        };
        let decor = key.leaf_decor_mut();
        let existing = decor.prefix().and_then(toml_edit::RawString::as_str).unwrap_or("").to_owned();
        decor.set_prefix(format!("{existing}# {comment}\n"));
    }
}
