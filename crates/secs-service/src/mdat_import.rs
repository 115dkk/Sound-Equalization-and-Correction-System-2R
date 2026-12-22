//! Port of wizard/step5_measure.py and mdat_loader.py (SECS 2, GPL-3.0-only).
use crate::measure::{MeasureError, MeasurementSettings, plan_for};
use crate::measurement_file::{self, FileRow, ImportedIr, MeasurementReader};
use secs_project::{MeasurementStore, PyJson};
use secs_types::role::{role_code, role_from_title};
use std::{collections::BTreeSet, path::Path};

pub fn split_position(title: &str) -> (String, i64) {
    let text = title.trim();
    let digit_start = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digit_start < text.len()
        && let Ok(pos) = text[digit_start..].parse::<i64>()
    {
        let prefix = &text[..digit_start];
        if let Some(base) = prefix.strip_suffix(['P', 'p']) {
            let base = base
                .trim_end_matches(|c: char| c.is_whitespace() || c == '_' || c == '-')
                .trim();
            if !base.is_empty() {
                return (base.into(), pos.max(1));
            }
        }
        if prefix.ends_with(char::is_whitespace) {
            let base = prefix.trim();
            if role_from_title(base, None).is_some() {
                return (base.into(), pos.max(1));
            }
        }
    }
    (text.into(), 1)
}
pub fn match_role(title: &str, roles: &[String], used: &BTreeSet<String>) -> Option<String> {
    let text = title.trim().to_uppercase();
    let base = roles
        .iter()
        .map(|r| r.split(':').next().unwrap().to_uppercase())
        .filter(|base| {
            text.strip_prefix(base)
                .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
        })
        .max_by_key(String::len)?;
    let candidates = roles
        .iter()
        .filter(|r| r.split(':').next().unwrap().to_uppercase() == base)
        .collect::<Vec<_>>();
    let tokens = text[base.len()..]
        .split(|c: char| !c.is_ascii_uppercase() && !c.is_ascii_digit())
        .collect::<Vec<_>>();
    candidates
        .iter()
        .find(|r| {
            r.split(':').nth(1).is_some_and(|band| {
                !band.is_empty() && tokens.contains(&band.to_uppercase().as_str())
            })
        })
        .or_else(|| candidates.iter().find(|r| !used.contains(r.as_str())))
        .or_else(|| candidates.first())
        .map(|r| (*r).clone())
}
pub fn suggest_assignment(titles: &[String], roles: &[String]) -> Vec<Option<String>> {
    let wanted = roles.iter().map(String::as_str).collect::<Vec<_>>();
    let mut used = BTreeSet::new();
    titles
        .iter()
        .map(|title| {
            let base = role_from_title(title, Some(&wanted))?;
            let role = roles
                .iter()
                .find(|r| r.split(':').next() == Some(base) && !used.contains(r.as_str()))?
                .clone();
            used.insert(role.clone());
            Some(role)
        })
        .collect()
}
pub fn auto_assign(
    titles: &[String],
    roles: &[String],
    flags: &[Option<bool>],
) -> Vec<Option<String>> {
    let mut suggested = suggest_assignment(titles, roles);
    if suggested.iter().any(Option::is_some) {
        let free = roles
            .iter()
            .filter(|r| !suggested.contains(&Some((*r).clone())) && is_sub(r))
            .cloned()
            .collect::<Vec<_>>();
        let loose = suggested
            .iter()
            .enumerate()
            .filter(|(i, r)| r.is_none() && flags.get(*i) == Some(&Some(true)))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        if !loose.is_empty() && loose.len() <= free.len() {
            for (i, r) in loose.into_iter().zip(free) {
                suggested[i] = Some(r);
            }
        }
        return suggested;
    }
    let mut used = BTreeSet::new();
    titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let role = match_role(title, roles, &used).or_else(|| {
                roles
                    .iter()
                    .find(|r| {
                        !used.contains(r.as_str())
                            && flags
                                .get(i)
                                .copied()
                                .flatten()
                                .is_none_or(|flag| is_sub(r) == flag)
                    })
                    .cloned()
            })?;
            if !used.insert(role.clone()) {
                return None;
            }
            Some(role)
        })
        .collect()
}
/// Whether `title` names a subwoofer by a word and something other than a
/// number, such as "SUB L" or "서브 우" (docs/DEVIATIONS.md F26). Upstream
/// reads a sub from a title only with a number ("SUB 2"), and otherwise
/// leaves the row to the spectral check, which a sub played with its low-pass
/// off fails; the row then stays unassigned (forum report 2026-11-08).
fn titled_as_sub(title: &str) -> bool {
    let mut words = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    words.next().is_some_and(|first| {
        ["SUB", "SW", "LFE", "SUBWOOFER", "서브", "서브우퍼"]
            .contains(&first.to_uppercase().as_str())
    }) && words.next().is_some()
}
fn is_sub(role: &str) -> bool {
    role.split(':')
        .next()
        .unwrap()
        .to_uppercase()
        .starts_with("SW")
}

/// Real-input spectrum power for the upstream two-band classifier, using the
/// shared DSP FFT with the same power-of-two padding as the former local copy.
pub fn looks_like_sub(samples: &[f64], sample_rate: i64) -> bool {
    if samples.len() < 64 || samples.iter().all(|x| *x == 0.0) || sample_rate <= 0 {
        return false;
    }
    let n = samples.len().max(8192).next_power_of_two();
    let mut padded = vec![0.0; n];
    padded[..samples.len()].copy_from_slice(samples);
    let spectrum = secs_dsp::fft::rfft(&padded);
    let (mut low, mut high, mut nl, mut nh) = (0.0, 0.0, 0, 0);
    for (i, value) in spectrum.iter().enumerate() {
        let f = i as f64 * sample_rate as f64 / n as f64;
        let power = value.norm_sqr();
        if (20.0..100.0).contains(&f) {
            low += power;
            nl += 1;
        }
        if (500.0..5000.0).contains(&f) {
            high += power;
            nh += 1;
        }
    }
    nl > 0
        && nh > 0
        && 10.0 * ((high / f64::from(nh) + 1e-30) / (low / f64::from(nl) + 1e-30)).log10() < -30.0
}

#[deprecated(
    since = "0.23.0",
    note = "no caller; removed in the next minor (audit #186 TD-219)"
)]
pub fn problems(assignment: &[Option<String>], positions: &[i64]) -> String {
    let chosen = assignment
        .iter()
        .zip(positions)
        .filter_map(|(r, p)| r.as_ref().filter(|r| !r.is_empty()).map(|r| (*p, r)))
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let mut doubles = BTreeSet::new();
    for item in &chosen {
        if !seen.insert(*item) {
            doubles.insert(*item);
        }
    }
    if !doubles.is_empty() {
        let several = chosen.iter().map(|(p, _)| p).collect::<BTreeSet<_>>().len() > 1;
        let names = doubles
            .iter()
            .map(|(p, r)| {
                if several {
                    format!("{} P{p}", role_code(r))
                } else {
                    role_code(r).into()
                }
            })
            .collect::<Vec<String>>();
        return format!("같은 역할이 두 번 배정됐습니다: {}", names.join(", "));
    }
    if chosen.is_empty() {
        return "불러올 측정이 없습니다. 하나 이상 역할을 고르세요.".into();
    }
    String::new()
}
/// Presentation-neutral twin of the upstream assignment-dialog validation.
pub fn problem_notices(
    assignment: &[Option<String>],
    positions: &[i64],
) -> Vec<secs_types::ipc::Notice> {
    let mut seen = BTreeSet::new();
    let mut doubles = BTreeSet::new();
    for (role, pos) in assignment.iter().zip(positions) {
        if let Some(role) = role.as_ref().filter(|r| !r.is_empty())
            && !seen.insert((*pos, role.clone()))
        {
            doubles.insert((*pos, role.clone()));
        }
    }
    if !doubles.is_empty() {
        return vec![secs_types::ipc::Notice {
            code: "mdat_duplicate_roles".into(),
            params: [(
                "roles".into(),
                serde_json::to_string(&doubles).expect("role pairs serialize"),
            )]
            .into(),
        }];
    }
    if seen.is_empty() {
        return vec![secs_types::ipc::Notice {
            code: "mdat_nothing_selected".into(),
            params: Default::default(),
        }];
    }
    vec![]
}

#[derive(Debug, Clone)]
pub struct MdatMeasurement {
    pub info: secs_mdat::MeasurementInfo,
    pub title_base: String,
    pub position: i64,
    pub role: Option<String>,
    pub looks_like_sub: Option<bool>,
}
#[derive(Debug, Clone)]
pub struct MdatScan {
    pub measurements: Vec<MdatMeasurement>,
    pub problems: String,
}

/// Reads and classifies `path` like upstream `load_mdat` does before its
/// dialog: positions from the titles (or `position`, or `current` when no
/// title names one) and roles suggested per position.
pub fn scan_for(
    path: &Path,
    roles: &[String],
    position: Option<i64>,
    current_position: i64,
) -> Result<MdatScan, MeasureError> {
    Ok(MdatReader::read(path, roles, position, current_position)?.scan)
}

type MdatIr = Option<(Vec<f64>, i64)>;

#[allow(deprecated)]
fn scan_loaded(
    loaded: &secs_mdat::LoadedMdatProject,
    roles: &[String],
    position: Option<i64>,
    current: i64,
) -> (MdatScan, Vec<MdatIr>) {
    let irs = loaded
        .measurements
        .iter()
        .map(|info| loaded.ir_provider.get_ir(&info.uuid))
        .collect::<Vec<_>>();
    let mut measurements = loaded
        .measurements
        .iter()
        .zip(&irs)
        .map(|(info, ir)| {
            let (base, pos) = split_position(&info.title);
            let flag = ir
                .as_ref()
                .map(|(samples, rate)| looks_like_sub(samples, *rate));
            MdatMeasurement {
                info: info.clone(),
                title_base: base,
                position: pos,
                role: None,
                looks_like_sub: flag,
            }
        })
        .collect::<Vec<_>>();
    let has_tags = measurements
        .iter()
        .any(|m| m.title_base != m.info.title.trim());
    for m in &mut measurements {
        if let Some(p) = position {
            m.position = p;
        } else if !has_tags {
            m.position = current.max(1);
        }
    }
    for pos in measurements
        .iter()
        .map(|m| m.position)
        .collect::<BTreeSet<_>>()
    {
        let indices = measurements
            .iter()
            .enumerate()
            .filter(|(_, m)| m.position == pos)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let titles = indices
            .iter()
            .map(|i| measurements[*i].title_base.clone())
            .collect::<Vec<_>>();
        let flags = indices
            .iter()
            .map(|i| {
                let m = &measurements[*i];
                if titled_as_sub(&m.title_base) {
                    Some(true)
                } else {
                    m.looks_like_sub
                }
            })
            .collect::<Vec<_>>();
        for (i, r) in indices.into_iter().zip(auto_assign(&titles, roles, &flags)) {
            measurements[i].role = r;
        }
    }
    let problem = problems(
        &measurements
            .iter()
            .map(|m| m.role.clone())
            .collect::<Vec<_>>(),
        &measurements.iter().map(|m| m.position).collect::<Vec<_>>(),
    );
    (
        MdatScan {
            measurements,
            problems: problem,
        },
        irs,
    )
}
pub use crate::measurement_file::Assignment;

/// An mdat file parsed and classified once, as the import flow's reader.
#[derive(Debug)]
pub(crate) struct MdatReader {
    scan: MdatScan,
    rows: Vec<FileRow>,
    /// As the file and the project keep them, in half the memory of
    /// [`MdatIr`]: a scanned reader outlives its scan.
    irs: Vec<Option<(Vec<f32>, i64)>>,
}

impl MdatReader {
    /// Reads `path` (256 MiB limit) and classifies its rows (see [`scan_for`]).
    pub(crate) fn read(
        path: &Path,
        roles: &[String],
        position: Option<i64>,
        current: i64,
    ) -> Result<Self, MeasureError> {
        let bytes = measurement_file::read(path, "mdat", measurement_file::MDAT_FILE_LIMIT)?;
        // The parser's own graph and array budgets apply on top.
        let loaded = secs_mdat::load_mdat_project(&bytes, &Default::default())
            .map_err(|e| MeasureError::Input(e.to_string()))?;
        let (scan, irs) = scan_loaded(&loaded, roles, position, current);
        let rows = scan
            .measurements
            .iter()
            .map(|m| FileRow {
                title: m.info.title.clone(),
                position: m.position,
                role: m.role.clone(),
                looks_like_sub: m.looks_like_sub,
                position_tagged: m.title_base != m.info.title.trim(),
            })
            .collect();
        let irs = irs
            .into_iter()
            .map(|ir| ir.map(|(ir, rate)| (ir.into_iter().map(|v| v as f32).collect(), rate)))
            .collect();
        Ok(Self { scan, rows, irs })
    }
}

impl MeasurementReader for MdatReader {
    fn rows(&self) -> &[FileRow] {
        &self.rows
    }

    fn take(&self, row: usize) -> Result<ImportedIr, MeasureError> {
        let info = &self
            .scan
            .measurements
            .get(row)
            .ok_or_else(|| MeasureError::Input("mdat measurement row does not exist".into()))?
            .info;
        let (ir, rate) = self
            .irs
            .get(row)
            .and_then(Option::as_ref)
            .ok_or_else(|| MeasureError::Input("mdat measurement has no IR".into()))?;
        Ok(ImportedIr {
            samples: ir.clone(),
            sample_rate: crate::measure::positive(*rate, "sample rate")?,
            t0_s: info.start_time_s,
            uuid: info.uuid.clone(),
            source_info: Some(info.source_info.clone()),
        })
    }
}

/// Upstream `load_mdat(path, assignment, position)` without its dialog:
/// `assignment` is per row in file order (missing rows are skipped, as
/// upstream pads it with `None`); without one every row takes its
/// suggested role and position.
#[deprecated(since = "0.23.0", note = "use measurement_file::import")]
pub fn import(
    store: &mut MeasurementStore,
    path: &Path,
    assignment: Option<&[Assignment]>,
    position: Option<i64>,
) -> Result<usize, MeasureError> {
    let plan = plan_for(store.project(), &MeasurementSettings::default());
    let current = store
        .pending_positions(&plan.positions, &plan.roles)
        .first()
        .copied()
        .unwrap_or(1);
    let reader = MdatReader::read(path, &plan.roles, position, current)?;
    let assignments = reader
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| match assignment {
            Some(assignment) => assignment.get(i).cloned().unwrap_or(Assignment {
                role: None,
                position: None,
            }),
            None => Assignment {
                role: row.role.clone(),
                position: Some(row.position),
            },
        })
        .collect::<Vec<_>>();
    measurement_file::import(
        store,
        &reader,
        &measurement_file::file_name(path),
        &assignments,
    )
}

#[deprecated(
    since = "0.23.0",
    note = "no caller; removed in the next minor (audit #186 TD-219)"
)]
pub fn mdat_sources(store: &MeasurementStore) -> std::collections::BTreeMap<i64, String> {
    let mut out = std::collections::BTreeMap::new();
    if let PyJson::Array(entries) = &store.project().measurements {
        for entry in entries {
            let pos = match entry.get("pos") {
                Some(PyJson::Int(v)) => v.parse::<i64>().unwrap_or(-1),
                _ => -1,
            };
            if pos <= 0 {
                continue;
            }
            let Some(irs) = entry.get("ir").and_then(PyJson::object) else {
                continue;
            };
            let mut names = Vec::new();
            for (role, path) in irs {
                if path.str().is_none_or(str::is_empty) {
                    continue;
                }
                let name = entry
                    .get("source")
                    .and_then(|s| s.get(role))
                    .and_then(PyJson::str)
                    .unwrap_or("");
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            if names.is_empty() {
                continue;
            }
            out.insert(
                pos,
                if names.iter().all(|s| s.is_empty()) {
                    String::new()
                } else {
                    names
                        .iter()
                        .map(|s| if s.is_empty() { "직접 측정" } else { s })
                        .collect::<Vec<_>>()
                        .join(" + ")
                },
            );
        }
    }
    out
}
