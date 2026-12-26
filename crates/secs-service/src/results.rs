use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use secs_engine::Design;
use secs_project::{
    Project, PyJson, calibration_from_project, measured_positions, measurement_signature,
    target_key,
};
use secs_types::calibration::CalibrationSettings;
use secs_types::chain::{MimoPaths, SignalChain};
use secs_types::ipc::{
    CalibrationSummary, ExportAvailability, ExportBlock, ExportKind, ExportWarning, MdatFileName,
    MdatScope, MimoExportDecision, MimoSummary, Notice, RateTaps, ResultsSummary,
};

use crate::cache::CachedResults;
use crate::calibration::xo_rec_key;
use crate::compute::ComputeIdentity;

#[cfg(test)]
#[path = "results_tests.rs"]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectKeys {
    pub config: String,
    pub signature: String,
    pub target: String,
}

/// IR availability without opening WAVs, using the project reader's position conversions.
pub(crate) fn measured_roles(project: &Project) -> BTreeMap<i64, BTreeSet<&str>> {
    let mut positions = BTreeMap::new();
    for entry in project.measurements.array().unwrap_or_default() {
        let position = match entry.get("pos") {
            Some(PyJson::Int(value) | PyJson::Str(value)) => value.parse().ok(),
            Some(PyJson::Float(value)) if value.is_finite() => Some(*value as i64),
            Some(PyJson::Bool(value)) => Some(i64::from(*value)),
            _ => None,
        };
        let Some(position) = position else { continue };
        if let Some(roles) = entry.get("ir").and_then(PyJson::object) {
            for (role, path) in roles {
                if matches!(path, PyJson::Str(path) if !path.is_empty()) {
                    positions
                        .entry(position)
                        .or_insert_with(BTreeSet::new)
                        .insert(role.as_str());
                }
            }
        }
    }
    positions
}

fn reference_roles<'a>(
    positions: &'a BTreeMap<i64, BTreeSet<&str>>,
) -> Option<&'a BTreeSet<&'a str>> {
    positions
        .range(0..)
        .map(|(_, roles)| roles)
        .find(|roles| roles.iter().any(|role| !role.contains(':')))
}

/// The engine keeps only configured speakers measured at the first non-biamp position.
/// Until measurements exist, check the configured subs.
pub(crate) fn active_subs<'a>(
    project: &'a Project,
    positions: &BTreeMap<i64, BTreeSet<&str>>,
) -> Vec<&'a str> {
    let reference = reference_roles(positions);
    project
        .config
        .roles()
        .into_iter()
        .filter(|role| {
            secs_types::role::role_group(role) == "sub"
                && reference.is_none_or(|roles| roles.contains(role))
        })
        .collect()
}

/// D69 changed the level, crossover and correction fits only when a measured
/// main lacks one of its subs. Service calibrations resolve an unset XO to 80 Hz.
fn has_incomplete_crossover(project: &Project, positions: &BTreeMap<i64, BTreeSet<&str>>) -> bool {
    let Some(reference) = reference_roles(positions) else {
        return false;
    };
    let subs = active_subs(project, positions);
    positions.range(0..).any(|(_, roles)| {
        subs.iter().any(|sub| !roles.contains(sub))
            && project.config.speakers.iter().any(|speaker| {
                let role = speaker.role.as_str();
                secs_types::role::role_group(role) != "sub"
                    && reference.contains(role)
                    && roles.contains(role)
            })
    })
}

impl ProjectKeys {
    /// `config_key`와 이를 포함하는 `run_key`, `xo_rec_key`는 `SpeakerConfig`와
    /// `XoSettings`의 `Debug` 표현을 사용합니다. 필드를 추가하면 업그레이드 뒤
    /// 저장된 결과와 크로스오버 추천은 모두 낡음이 됩니다. 이는 유지보수자가 승인한
    /// 정책입니다(감사 #186 TD-166, 2026-11-06). 캐시를 무효화하지 않아야 하는
    /// 변경에서는 두 구조체의 `Debug` 출력을 그대로 유지하십시오.
    pub(crate) fn of(project: &Project) -> Self {
        let identities = match &project.measurements {
            secs_project::PyJson::Array(entries) => entries
                .iter()
                .map(|entry| match entry {
                    secs_project::PyJson::Object(fields) => fields
                        .iter()
                        .find(|(key, _)| key == "uuid")
                        .map(|(_, value)| value),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            _ => vec![],
        };
        let base = format!("{:?}:{identities:?}", measurement_signature(project));
        let positions = measured_roles(project);
        let calibration = project
            .measurement_calibration
            .iter()
            .filter_map(|((position, role), fingerprint)| {
                positions
                    .get(position)
                    .is_some_and(|roles| roles.contains(role.as_str()))
                    .then_some((*position, role.as_str(), *fingerprint))
            })
            .collect::<Vec<_>>();
        let mut signature = if calibration.is_empty() {
            base
        } else {
            format!("{base}:cal{calibration:?}")
        };
        // Preserve complete projects' cache keys. Older incomplete runs must be
        // recalculated before REW can replay them with the current seat policy.
        if has_incomplete_crossover(project, &positions) {
            signature.push_str(":complete-crossover-v1");
        }
        Self {
            config: format!("{:?}:{:?}", project.config, project.xo),
            signature,
            target: format!("{:?}", target_key(project)),
        }
    }

    pub(crate) fn run(&self, settings: &CalibrationSettings) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            self.signature,
            self.target,
            settings.engine_key(),
            self.config
        )
    }
}

#[derive(Debug)]
pub(crate) struct CalibrationRun {
    pub summary: CalibrationSummary,
    pub settings: CalibrationSettings,
    pub signature: String,
    pub target_key: String,
    pub config_key: String,
    pub run_key: String,
    /// Positions the engine used; MIMO needs three (upstream `mimo_available`
    /// counts the run's positions, not the recorded ones).
    positions: usize,
    design: CalibrationDesign,
}

#[derive(Debug)]
enum CalibrationDesign {
    Computed(Arc<Design>),
    #[cfg(test)]
    MetadataOnly(Box<SignalChain>),
}

impl CalibrationRun {
    pub(crate) fn new(
        summary: CalibrationSummary,
        settings: CalibrationSettings,
        signature: String,
        target_key: String,
        config_key: String,
        run_key: String,
        design: Arc<Design>,
    ) -> Self {
        Self {
            summary,
            settings,
            signature,
            target_key,
            config_key,
            run_key,
            positions: design.positions().count(),
            design: CalibrationDesign::Computed(design),
        }
    }

    pub(crate) fn design(&self) -> &Design {
        match &self.design {
            CalibrationDesign::Computed(design) => design,
            #[cfg(test)]
            CalibrationDesign::MetadataOnly(_) => panic!("metadata-only calibration has no design"),
        }
    }

    fn signal_chain(&self) -> &SignalChain {
        match &self.design {
            CalibrationDesign::Computed(design) => design.signal_chain(),
            #[cfg(test)]
            CalibrationDesign::MetadataOnly(chain) => chain,
        }
    }

    pub(crate) fn shared_design(&self) -> Arc<Design> {
        match &self.design {
            CalibrationDesign::Computed(design) => design.clone(),
            #[cfg(test)]
            CalibrationDesign::MetadataOnly(_) => panic!("metadata-only calibration has no design"),
        }
    }

    #[cfg(test)]
    fn metadata_only(
        summary: CalibrationSummary,
        settings: CalibrationSettings,
        signature: String,
        target_key: String,
        config_key: String,
        run_key: String,
        positions: usize,
    ) -> Self {
        Self {
            summary,
            settings,
            signature,
            target_key,
            config_key,
            run_key,
            positions,
            design: CalibrationDesign::MetadataOnly(Box::new(tests::empty_chain())),
        }
    }
}

#[derive(Debug)]
pub(crate) struct MimoResult {
    pub summary: MimoSummary,
    pub settings_key: String,
    pub compute_key: ComputeIdentity,
    pub calibration_key: String,
    pub run: secs_engine::MimoRun,
}

/// The results of the open project: runs computed in this session and cached
/// results carried by the project, with one rule set for staleness and MIMO
/// inclusion (ADR 0009, 0012).
#[derive(Debug, Default)]
pub(crate) struct ResultBook {
    calibration: Option<CalibrationRun>,
    /// The last subs-only run; a full run clears it.
    subs: Option<CalibrationRun>,
    mimo: Option<MimoResult>,
    cached: Option<CachedResults>,
    design_ids: DesignIds,
}

/// The ID of the design these results export, without and with MIMO. One ID
/// serializes and hashes every FIR of the design, and the export screen asks
/// for it every few seconds. Which of the two holds follows the project's
/// settings; the designs themselves change only when a result is replaced.
#[derive(Debug, Default)]
struct DesignIds {
    calibration: OnceCell<String>,
    with_mimo: OnceCell<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum RunView<'a> {
    Live {
        run: &'a CalibrationRun,
        stale_reason: Option<&'static str>,
    },
    Cached {
        cache: &'a CachedResults,
        stale_reason: Option<&'static str>,
    },
}

impl RunView<'_> {
    pub(crate) fn stale(self) -> bool {
        match self {
            Self::Live { stale_reason, .. } | Self::Cached { stale_reason, .. } => {
                stale_reason.is_some()
            }
        }
    }

    fn summary(self) -> CalibrationSummary {
        match self {
            Self::Live { run, stale_reason } => {
                let mut summary = run.summary.clone();
                summary.stale_reason = stale_reason.map(str::to_owned);
                summary.stale = stale_reason.is_some();
                summary
            }
            Self::Cached {
                cache,
                stale_reason,
            } => {
                let mut summary = cache.calibration.clone();
                summary.cached = true;
                summary.stale_reason = stale_reason.map(str::to_owned);
                summary.stale = stale_reason.is_some();
                summary
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum MimoView<'a> {
    Live(&'a MimoResult),
    Cached(&'a CachedResults),
}

impl<'a> MimoView<'a> {
    pub(crate) fn paths(self) -> Option<&'a MimoPaths> {
        match self {
            Self::Live(result) => Some(&result.run.paths),
            Self::Cached(cache) => cache.mimo_paths.as_ref(),
        }
    }

    /// The responses with the paths applied, which the cache does not keep.
    pub(crate) fn applied(self) -> Option<&'a Vec<(String, Vec<secs_engine::C>)>> {
        match self {
            Self::Live(result) => Some(&result.run.applied),
            Self::Cached(_) => None,
        }
    }

    /// How the paths were computed.
    pub(crate) fn compute(self) -> Option<&'a secs_types::compute::ComputeReport> {
        match self {
            Self::Live(result) => Some(&result.summary.compute),
            Self::Cached(cache) => cache.mimo.as_ref().map(|summary| &summary.compute),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MimoVerdict<'a> {
    pub decision: MimoExportDecision,
    pub result: Option<MimoView<'a>>,
    stale: bool,
}

impl<'a> MimoVerdict<'a> {
    /// The result the graphs and result lines draw: upstream `show_mimo`
    /// (MIMO on, computed on the current calibration, three positions),
    /// which does not need support paths.
    pub(crate) fn shown(self) -> Option<MimoView<'a>> {
        matches!(
            self.decision,
            MimoExportDecision::Included | MimoExportDecision::NoSupports
        )
        .then_some(self.result)
        .flatten()
    }

    /// The result an export writes: shown, with support paths.
    pub(crate) fn exported(self) -> Option<MimoView<'a>> {
        (self.decision == MimoExportDecision::Included)
            .then_some(self.result)
            .flatten()
    }
}

/// Sum after rounding each FIR path, just as the export writers materialize it.
pub(crate) fn mimo_taps_by_rate(paths: &MimoPaths, fir: bool) -> Vec<RateTaps> {
    if !fir {
        return Vec::new();
    }
    secs_types::rules::OUTPUT_RATES
        .into_iter()
        .map(|rate| RateTaps {
            rate,
            taps: paths
                .paths
                .iter()
                .map(|path| secs_dsp::rate::taps_at(path.filter.fir_len_48k(), rate))
                .sum(),
        })
        .collect()
}

impl ResultBook {
    pub(crate) fn inputs_unchanged_since(
        &self,
        keys: &ProjectKeys,
        settings: &CalibrationSettings,
    ) -> bool {
        let expected = keys.run(settings);
        self.calibration
            .as_ref()
            .is_some_and(|run| run.run_key == expected)
            || (self.calibration.is_none()
                && self
                    .cached
                    .as_ref()
                    .and_then(|cache| cache.run_key.as_ref())
                    == Some(&expected))
    }

    pub(crate) fn from_cache(cached: Option<CachedResults>) -> Self {
        Self {
            cached,
            ..Self::default()
        }
    }

    /// What `results`, the curves, the export and the CLI read.
    pub(crate) fn summary(&self, project: &Project, compute: &ComputeIdentity) -> ResultsSummary {
        let mut calibration = self.calibration(project).map(RunView::summary);
        // Adapter notes belong to the opened file, not the cached design. This
        // also covers an already cached result and drops the note on reopen.
        if let Some(summary) = &mut calibration {
            let adapter_notes = project
                .had_input_hp()
                .then_some(secs_types::notes::Note::InputHpRemoved);
            summary.notes.extend(adapter_notes);
        }
        let verdict = self.mimo(project, compute);
        let mimo = verdict.result.map(|view| {
            let mut summary = match view {
                MimoView::Live(result) => result.summary.clone(),
                MimoView::Cached(cache) => {
                    cache.mimo.clone().expect("cached MIMO view has summary")
                }
            };
            // Older caches lack the rate table; the stored paths are authoritative.
            summary.fir_taps_by_rate = match view {
                MimoView::Live(result) => mimo_taps_by_rate(&result.run.paths, result.run.fir),
                MimoView::Cached(cache) => cache
                    .mimo_paths
                    .as_ref()
                    .map(|paths| mimo_taps_by_rate(paths, summary.kind == "fir"))
                    .unwrap_or_default(),
            };
            summary.stale = verdict.stale;
            summary
        });
        let settings = calibration_from_project(project);
        let xo_rec_stale = !settings.xo_rec.is_empty()
            && !settings.xo_rec_key.is_empty()
            && settings.xo_rec_key != xo_rec_key(project, &settings);
        let label = self
            .live_calibration()
            .map_or(&settings, |run| &run.settings)
            .label();
        let exports = crate::export_folder::export_kinds()
            .map(|(kind, _)| {
                let block = self.export_block(project, compute, kind);
                ExportAvailability {
                    kind,
                    block,
                    warning: (block.is_none()
                        && verdict.decision == MimoExportDecision::NoSupports)
                        .then_some(ExportWarning::MimoWithoutSupports),
                }
            })
            .collect();
        let mdat_file_names = [MdatScope::All, MdatScope::Measurements, MdatScope::Results]
            .into_iter()
            .map(|scope| MdatFileName {
                scope,
                name: secs_export::rew_mdat_filename(scope, &label),
            })
            .collect();
        ResultsSummary {
            calibration,
            mimo,
            mimo_export: verdict.decision,
            mimo_shown: verdict.shown().is_some(),
            exports,
            mdat_file_names,
            xo_rec_stale,
        }
    }

    /// The scope check shared by `results` and `start_export`. Measurements-only
    /// mdat bypasses the design scope check at the caller.
    pub(crate) fn export_block(
        &self,
        project: &Project,
        compute: &ComputeIdentity,
        kind: ExportKind,
    ) -> Option<ExportBlock> {
        let calibration = self.calibration(project)?;
        let (has_subs, stale_cache) = match calibration {
            RunView::Live { run, .. } => (!run.signal_chain().subs.is_empty(), false),
            RunView::Cached { cache, .. } => (
                !cache.calibration_chain.subs.is_empty(),
                calibration.stale(),
            ),
        };
        secs_types::ipc::export_block(
            kind,
            has_subs,
            self.mimo(project, compute).exported().is_some(),
            stale_cache,
        )
    }

    /// The ID of the design a filter export writes now; `None` without a
    /// calibration.
    pub(crate) fn design_id(
        &self,
        project: &Project,
        compute: &ComputeIdentity,
    ) -> Result<Option<String>, serde_json::Error> {
        let chain = match (&self.calibration, &self.cached) {
            (Some(run), _) => run.signal_chain(),
            (None, Some(cache)) => &cache.calibration_chain,
            (None, None) => return Ok(None),
        };
        let mimo = self
            .mimo(project, compute)
            .exported()
            .and_then(MimoView::paths);
        let known = if mimo.is_some() {
            &self.design_ids.with_mimo
        } else {
            &self.design_ids.calibration
        };
        if known.get().is_none() {
            let _ = known.set(crate::design_export::design_id(chain, mimo)?);
        }
        Ok(known.get().cloned())
    }

    /// The run an export or graph uses: live when there is one, otherwise the
    /// cached one, with its staleness reason.
    pub(crate) fn calibration(&self, project: &Project) -> Option<RunView<'_>> {
        if let Some(run) = self.calibration.as_ref() {
            return Some(RunView::Live {
                run,
                stale_reason: calibration_stale_reason(run, project),
            });
        }
        self.cached.as_ref().map(|cache| RunView::Cached {
            cache,
            stale_reason: cached_stale_reason(cache, project),
        })
    }

    /// Whether MIMO is shown and exported, and if not, why.
    pub(crate) fn mimo(&self, project: &Project, compute: &ComputeIdentity) -> MimoVerdict<'_> {
        let settings = calibration_from_project(project);
        let result = self.mimo_view();
        let calibration = self.calibration(project);
        let stale = result.is_some_and(|result| match result {
            MimoView::Live(mimo) => {
                calibration.is_none_or(RunView::stale)
                    || self
                        .calibration
                        .as_ref()
                        .is_none_or(|run| run.run_key != mimo.calibration_key)
                    || settings.mimo_key() != mimo.settings_key
                    || !compute.matches_run(&mimo.compute_key, &mimo.summary.compute)
            }
            MimoView::Cached(cache) => {
                calibration.is_none_or(RunView::stale)
                    || cache.mimo_key.as_deref() != Some(settings.mimo_key().as_str())
                    || cache.run_key.is_none()
                    || cache.mimo_calibration_key.as_deref() != cache.run_key.as_deref()
                    || cache.engine_key != settings.engine_key()
                    || cache.mimo.as_ref().is_none_or(|mimo| {
                        !compute.matches_cached_run(
                            &cache.mimo_compute_key,
                            mimo,
                            cache.mimo_paths.as_ref(),
                        )
                    })
            }
        });
        let supports = result.map_or(0, |result| match result {
            MimoView::Live(mimo) => mimo.run.paths.paths.len(),
            MimoView::Cached(cache) => cache
                .mimo_paths
                .as_ref()
                .map_or(0, |paths| paths.paths.len()),
        });
        let decision = if !settings.mimo_on {
            MimoExportDecision::Off
        } else if self
            .calibration
            .as_ref()
            .map_or_else(|| measured_positions(project).len(), |run| run.positions)
            < secs_types::rules::MIMO_MIN_POSITIONS
        {
            MimoExportDecision::TooFewPositions
        } else if result.is_none() {
            MimoExportDecision::None
        } else if stale {
            MimoExportDecision::Stale
        } else if supports == 0 {
            MimoExportDecision::NoSupports
        } else {
            MimoExportDecision::Included
        };
        MimoVerdict {
            decision,
            result,
            stale,
        }
    }

    fn mimo_view(&self) -> Option<MimoView<'_>> {
        if self.calibration.is_some() {
            self.mimo.as_ref().map(MimoView::Live)
        } else {
            self.cached
                .as_ref()
                .filter(|cache| cache.mimo.is_some())
                .map(MimoView::Cached)
        }
    }

    pub(crate) fn commit_calibration(&mut self, run: CalibrationRun, subs_only: bool) {
        self.design_ids = DesignIds::default();
        if subs_only {
            self.subs = Some(run);
        } else {
            self.calibration = Some(run);
            self.subs = None;
        }
    }

    pub(crate) fn commit_mimo(&mut self, result: MimoResult) {
        self.design_ids = DesignIds::default();
        self.mimo = Some(result);
    }

    /// The cache to write, captured while the session is locked and serialized
    /// after that lock is released.
    pub(crate) fn cache_snapshot(&self) -> Option<CachedResults> {
        let calibration = self.calibration.as_ref()?;
        Some(CachedResults {
            calibration: CalibrationSummary {
                notices: cached_notices(&calibration.summary.notices),
                ..calibration.summary.clone()
            },
            calibration_chain: calibration.design().signal_chain().clone(),
            mimo: self.mimo.as_ref().map(|result| MimoSummary {
                notices: cached_notices(&result.summary.notices),
                ..result.summary.clone()
            }),
            measurement_signature: calibration.signature.clone(),
            target_key: calibration.target_key.clone(),
            engine_key: calibration.settings.engine_key(),
            run_key: Some(calibration.run_key.clone()),
            config_key: Some(calibration.config_key.clone()),
            mimo_key: self.mimo.as_ref().map(|result| result.settings_key.clone()),
            mimo_calibration_key: self
                .mimo
                .as_ref()
                .map(|result| result.calibration_key.clone()),
            labels: crate::cache::CachedRunLabels {
                sample_rate_policy: calibration.settings.sample_rate_policy,
                mode: match calibration.settings.mode {
                    secs_types::calibration::Mode::Zero => "zero",
                    secs_types::calibration::Mode::Mixed => "mixed",
                    secs_types::calibration::Mode::Linear => "linear",
                    secs_types::calibration::Mode::Ultra => "ultra",
                }
                .into(),
                ultra_ms: calibration.settings.ultra_ms,
                latency_ms: calibration.design().latency_ms(),
                rc_hi_hz: calibration.design().rc_hi(),
                rc_bands: calibration.settings.rc_bands.clone(),
                lf_align: calibration.settings.lf_align,
                mode_decay: calibration.settings.mode_decay,
                hf_phase: calibration.settings.hf_phase,
                mimo_max_supports: calibration.settings.mimo_max_supports.max(0) as usize,
            },
            mimo_paths: self.mimo.as_ref().map(|result| result.run.paths.clone()),
            mimo_compute_key: self
                .mimo
                .as_ref()
                .map(|result| result.compute_key.clone())
                .unwrap_or_default(),
        })
    }

    pub(crate) fn live_calibration(&self) -> Option<&CalibrationRun> {
        self.calibration.as_ref()
    }

    pub(crate) fn subs(&self) -> Option<&CalibrationRun> {
        self.subs.as_ref()
    }

    pub(crate) fn replace_cache(&mut self, cached: CachedResults) {
        self.design_ids = DesignIds::default();
        self.cached = Some(cached);
    }

    pub(crate) fn all_notes_mut(&mut self) -> impl Iterator<Item = &mut Vec<Notice>> {
        [
            self.calibration
                .as_mut()
                .map(|run| &mut run.summary.notices),
            self.subs.as_mut().map(|run| &mut run.summary.notices),
            self.mimo.as_mut().map(|result| &mut result.summary.notices),
        ]
        .into_iter()
        .flatten()
    }

    pub(crate) fn owner_notes_mut(&mut self, owner: CacheOwner) -> Option<&mut Vec<Notice>> {
        match owner {
            CacheOwner::Calibration => self
                .calibration
                .as_mut()
                .map(|run| &mut run.summary.notices),
            CacheOwner::Subs => self.subs.as_mut().map(|run| &mut run.summary.notices),
            CacheOwner::Mimo => self.mimo.as_mut().map(|result| &mut result.summary.notices),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CacheOwner {
    Calibration,
    Subs,
    Mimo,
}

pub(crate) fn calibration_stale(run: &CalibrationRun, project: &Project) -> bool {
    calibration_stale_reason(run, project).is_some()
}

fn calibration_stale_reason(run: &CalibrationRun, project: &Project) -> Option<&'static str> {
    stale_reason(
        &run.signature,
        &run.settings.engine_key(),
        &run.target_key,
        Some(&run.config_key),
        project,
    )
}

pub(crate) fn cached_stale_reason(
    cached: &CachedResults,
    project: &Project,
) -> Option<&'static str> {
    stale_reason(
        &cached.measurement_signature,
        &cached.engine_key,
        &cached.target_key,
        cached.config_key.as_deref(),
        project,
    )
}

fn stale_reason(
    signature: &str,
    engine_key: &str,
    target_key: &str,
    config_key_at_run: Option<&str>,
    project: &Project,
) -> Option<&'static str> {
    let keys = ProjectKeys::of(project);
    if signature != keys.signature {
        Some("measurements")
    } else if config_key_at_run.is_none_or(|key| key != keys.config) {
        Some("config")
    } else if engine_key != calibration_from_project(project).engine_key() {
        Some("settings")
    } else if target_key != keys.target {
        Some("target")
    } else {
        None
    }
}

fn cached_notices(notices: &[Notice]) -> Vec<Notice> {
    notices
        .iter()
        .filter(|notice| notice.code != "cache_save_failed")
        .cloned()
        .collect()
}
