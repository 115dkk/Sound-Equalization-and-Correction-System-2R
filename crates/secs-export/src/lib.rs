#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! SECS 2's user-visible REW `.mdat` exports.

use std::collections::BTreeMap;

use secs_engine::{Design, EngineError, ExportAxis, StageResponses, input::LayoutKind};
use secs_graph::emit::grouped;
use secs_graph::emit::pyfmt::{format_fixed, format_g};
use secs_mdat::{MdatError, MeasurementInput, SourceInfo, TEMPLATE};
use secs_types::{
    calibration::{CalibrationSettings, Mode, RcBand},
    chain::{MimoPaths, SubChannel},
};

pub use secs_types::ipc::MdatScope;

const SR: u32 = secs_dsp::rate::DESIGN_RATE;
const SUB_GAIN_WARN_DB: f64 = 12.0;

pub type Sources = BTreeMap<u32, BTreeMap<String, SourceInfo>>;

/// Inputs already computed by the correction engine.
#[derive(Debug)]
pub struct ExportRun<'a> {
    pub design: &'a Design,
    pub settings: &'a CalibrationSettings,
}

/// One stored measurement, as the project's side mdat writes it.
#[derive(Clone, Debug)]
pub struct Original {
    pub position: u32,
    pub role: String,
    pub item: MeasurementInput,
}

/// MIMO support-filter realization used in exported labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimoKind {
    Iir,
    Fir,
}

impl MimoKind {
    fn name(self) -> &'static str {
        match self {
            Self::Iir => "IIR",
            Self::Fir => "FIR",
        }
    }
}

/// MIMO paths and already-applied design-grid responses.
#[derive(Debug)]
pub struct MimoResponses {
    pub kind: MimoKind,
    pub fsiso: f64,
    pub cap_text: String,
    pub paths: MimoPaths,
    pub applied: Vec<(String, Vec<secs_engine::C>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SubWarning {
    NarrowBand {
        role: String,
        hp_hz: f64,
        lp_hz: f64,
    },
    HighGain {
        role: String,
        gain_db: f64,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error(transparent)]
    Mdat(#[from] MdatError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("operating-system randomness failed: {0}")]
    Random(String),
    #[error("there are no stored measurements to export")]
    NoMeasurements,
    #[error("calibration must run before export")]
    NoResult,
    #[error("missing export response for {0}")]
    MissingResponse(String),
}

impl From<getrandom::Error> for ExportError {
    fn from(error: getrandom::Error) -> Self {
        Self::Random(error.to_string())
    }
}

fn chain_text(run: &ExportRun<'_>) -> String {
    let config = run.design.config();
    let peq = config.peq_bands.unwrap_or(16);
    // The fitted budget; mode_decay puts its cuts beside it (ADR 0025), so
    // the per-channel count printed later can be larger.
    let peq = if config.mode_decay {
        format!("{peq} + 울림 컷")
    } else {
        peq.to_string()
    };
    if config.taps > 0 {
        format!("PEQ {peq} + FIR {}", grouped(config.taps))
    } else {
        format!("PEQ {peq}")
    }
}

fn sub_mode_text(mode: &str) -> String {
    if mode == "fixed" {
        "고정".into()
    } else if let Some(rest) = mode.strip_prefix("bundle:") {
        let mut parts = rest.split(':');
        let bundle = parts.next().unwrap_or_default();
        let place = match parts.next() {
            Some("dba-front") => " DBA 앞",
            Some("dba-rear") => " DBA 뒤",
            Some("multi") => " 멀티",
            _ => "",
        };
        format!("Group {bundle}{place}")
    } else {
        "자동".into()
    }
}

fn band_type_text(name: &str) -> String {
    let split = name.len().min(2);
    format!("{} {}", &name[..split], &name[split..])
}

fn sub_filter_text(sub: &SubChannel) -> String {
    let mut parts = Vec::new();
    if sub.hp_hz != 0.0 {
        parts.push(format!(
            "HP {} Hz {}",
            format_g(sub.hp_hz, false),
            band_type_text(sub.hp_type.name())
        ));
    }
    if sub.lp_hz != 0.0 {
        parts.push(format!(
            "LP {} Hz {}",
            format_g(sub.lp_hz, false),
            band_type_text(sub.lp_type.name())
        ));
    }
    parts.extend(sub.peq.iter().map(|&(hz, q, gain)| {
        format!(
            "PEQ {} Hz Q {} {} dB",
            format_fixed(hz, 0, false),
            format_fixed(q, 2, false),
            format_fixed(gain, 1, true)
        )
    }));
    parts.join(" ")
}

fn sub_value_text(sub: &SubChannel) -> String {
    let mut out = format!(
        "{} {} {} dB {} ms {}",
        sub.role,
        sub_mode_text(&sub.mode),
        format_fixed(sub.gain_db, 2, true),
        format_fixed(sub.delay_ms, 2, false),
        if sub.polarity > 0 { "정상" } else { "반전" }
    );
    for &(hz, q) in &sub.allpass {
        out.push_str(&format!(
            " AP {} Hz Q {}",
            format_fixed(hz, 0, false),
            format_fixed(q, 2, false)
        ));
    }
    let filters = sub_filter_text(sub);
    if !filters.is_empty() {
        out.push(' ');
        out.push_str(&filters);
    }
    out
}

pub fn layout_lines(run: &ExportRun<'_>) -> Vec<String> {
    let mut layouts: Vec<_> = run.design.layouts().collect();
    layouts.sort_by(|a, b| a.0.cmp(b.0));
    layouts
        .into_iter()
        .map(|(name, info)| match info.kind {
            LayoutKind::Dba => format!(
                "Group {name} DBA: 앞 {}, 뒤 {} 반전 +{} ms(자동 {} 보정 {}), 같은 필터 PEQ {}",
                info.front.join("·"),
                info.rear.join("·"),
                format_fixed(info.rear_ms, 2, false),
                format_fixed(info.auto_ms.unwrap_or(0.0), 2, false),
                format_fixed(info.trim_ms, 2, true),
                info.peq.len()
            ),
            LayoutKind::Multi => format!(
                "Group {name} 멀티서브: {}, 같은 필터 PEQ {}",
                info.members.join("·"),
                info.peq.len()
            ),
        })
        .collect()
}

pub fn sub_values_text(run: &ExportRun<'_>) -> String {
    layout_lines(run)
        .into_iter()
        .chain(run.design.sub_channels().map(sub_value_text))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn rc_pieces(run: &ExportRun<'_>) -> Vec<String> {
    let mut pieces = rc_pieces_with_evidence(
        run.design.rc_hi(),
        run.design.rc_auto,
        run.design.schroeder_hz,
        run.settings.room_volume_m3,
        false,
        &run.settings.rc_bands,
        &run.design.notes,
    );
    pieces.extend(lf_correction_pieces(run.settings));
    pieces
}

/// Builds the upstream RC note fragments from cached scalar values, and one
/// for the extra correction bands (ADR 0024) when there are any.
pub fn rc_pieces_from_values(
    rc_hi: f64,
    rc_auto: bool,
    schroeder_hz: Option<f64>,
    room_volume_m3: Option<f64>,
    legacy_fallback: bool,
    rc_bands: &[RcBand],
) -> Vec<String> {
    rc_pieces_with_evidence(
        rc_hi,
        rc_auto,
        schroeder_hz,
        room_volume_m3,
        legacy_fallback,
        rc_bands,
        &[],
    )
}

/// [`rc_pieces_from_values`] with the basis, factor and evidence of the run's
/// own `RcLimit` note (ADR 0021). Without one, or with the strict basis at
/// factor 1, the text is the upstream one.
pub fn rc_pieces_with_evidence(
    rc_hi: f64,
    rc_auto: bool,
    schroeder_hz: Option<f64>,
    room_volume_m3: Option<f64>,
    legacy_fallback: bool,
    rc_bands: &[RcBand],
    notes: &[secs_types::notes::Note],
) -> Vec<String> {
    use secs_types::{calibration::RcHiBasis, notes::Note};
    let (basis, factor, band_hz, positions) = notes
        .iter()
        .find_map(|note| match note {
            Note::RcLimit {
                basis,
                factor,
                band_hz,
                positions,
                ..
            } => Some((*basis, *factor, *band_hz, *positions)),
            _ => None,
        })
        .unwrap_or((RcHiBasis::Strict, 1, None, None));
    let agreement = basis == RcHiBasis::Agreement;
    // The value the engine took the limit from, before the factor and the cap.
    let value = match (schroeder_hz, band_hz) {
        (Some(strict), Some(band)) => Some(strict.max(band)),
        (strict, band) => strict.or(band),
    };
    let hz = format_fixed(rc_hi, 0, false);
    let head = if !rc_auto {
        format!("RC 상한 {hz} Hz (수동)")
    } else if agreement {
        let positions = positions.map_or_else(|| "위치".into(), |n| format!("위치 {n}곳"));
        format!("RC 상한 {hz} Hz ({positions} 일치도)")
    } else if let Some(value) = value {
        let source = match (basis, band_hz) {
            (RcHiBasis::Lenient, Some(band)) if band >= value => "너그러운 슈뢰더, 대역",
            (RcHiBasis::Lenient, _) => "너그러운 슈뢰더, 엄격한 값",
            _ => "슈뢰더",
        };
        let times = if factor > 1 {
            format!(" × {factor}")
        } else {
            String::new()
        };
        format!(
            "RC 상한 {hz} Hz ({source} {} Hz{times})",
            format_fixed(value, 0, false)
        )
    } else if legacy_fallback {
        format!("RC 상한 {hz} Hz (자동)")
    } else {
        format!("RC 상한 {hz} Hz (기본값)")
    };
    let mut out = vec![head];
    // The room volume decides only the two Schroeder bases.
    if rc_auto && !agreement {
        match room_volume_m3.filter(|v| *v != 0.0) {
            Some(volume) => {
                out.push(format!(
                    "자동: 룸 볼륨 {} m³",
                    format_fixed(volume, 0, false)
                ));
                if value.is_some_and(|v| v * f64::from(factor) > rc_hi + 0.5) {
                    out.push(format!("자동 상한 최대 {hz} Hz"));
                }
            }
            None => out.push("자동: 룸 볼륨 없음".into()),
        }
    }
    if let Some(piece) = rc_bands_piece(rc_bands) {
        out.push(piece);
    }
    out
}

fn rc_bands_piece(rc_bands: &[RcBand]) -> Option<String> {
    (!rc_bands.is_empty()).then(|| {
        format!(
            "RC 추가 구간 {} Hz",
            rc_bands
                .iter()
                .map(|band| format!(
                    "{}–{}",
                    format_fixed(band.lo_hz, 0, false),
                    format_fixed(band.hi_hz, 0, false)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// Export-text pieces for the optional LF and HF corrections. Zero mode has
/// no FIR, so the engine skips `lf_align` and `hf_phase` there and the text does too.
pub fn lf_correction_pieces(settings: &CalibrationSettings) -> Vec<String> {
    let mut pieces = Vec::new();
    if settings.lf_align && settings.mode != Mode::Zero {
        pieces.push("저음 도착 맞춤".into());
    }
    if settings.mode_decay {
        pieces.push("방 울림 줄임".into());
    }
    if settings.hf_phase && settings.mode != Mode::Zero {
        pieces.push("고역 위상 맞춤".into());
    }
    pieces
}

pub fn sub_filter_warnings(settings: &CalibrationSettings, roles: &[String]) -> Vec<SubWarning> {
    roles
        .iter()
        .filter_map(|role| {
            let entry = settings
                .subs_manual
                .iter()
                .find(|(r, _)| r == role)
                .map(|(_, e)| e)?;
            (entry.hp_hz != 0.0 && entry.lp_hz != 0.0 && entry.lp_hz < 2.0 * entry.hp_hz).then(
                || SubWarning::NarrowBand {
                    role: role.clone(),
                    hp_hz: entry.hp_hz,
                    lp_hz: entry.lp_hz,
                },
            )
        })
        .collect()
}

pub fn sub_gain_warnings(design: &Design) -> Vec<SubWarning> {
    design
        .signal_chain()
        .subs
        .iter()
        .filter(|sub| sub.gain_db > SUB_GAIN_WARN_DB)
        .map(|sub| SubWarning::HighGain {
            role: sub.role.clone(),
            gain_db: sub.gain_db,
        })
        .collect()
}

fn item(
    design: &Design,
    title: String,
    notes: String,
    spectrum: &[secs_engine::C],
    axis: ExportAxis,
) -> MeasurementInput {
    let (samples, t0) = design.export_ir(spectrum, axis);
    MeasurementInput {
        title,
        notes,
        sample_rate_hz: SR,
        samples: samples.into_iter().map(f64::from).collect(),
        start_time_s: t0,
        spl_offset_db: None,
        source_info: None,
        computed: false,
    }
}

fn stages(
    design: &Design,
    view: &secs_engine::ExportView,
    role: &str,
    position: u32,
) -> Result<StageResponses, ExportError> {
    design
        .stage_in(view, role, position)
        .ok_or_else(|| ExportError::MissingResponse(role.into()))
}

fn stage_items_with_mimo(
    run: &ExportRun<'_>,
    mimo: Option<&MimoResponses>,
    label: Option<&str>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    let view = run.design.export_view()?;
    let position = run.design.main_position();
    let subs: Vec<_> = run
        .design
        .sub_roles()
        .filter_map(|role| view.spectra.get(position, role))
        .collect();
    let label = label.map_or_else(|| run.settings.label(), str::to_owned);
    let mut items = Vec::new();
    for (index, main) in run.design.main_channels().enumerate() {
        let seq = index + 1;
        let raw = view
            .spectra
            .get(position, &main.role)
            .ok_or_else(|| ExportError::MissingResponse(main.role.clone()))?;
        let stages = stages(run.design, &view, &main.role, position)?;
        let prefix = format!("SECS 보정 설계 · {label} · 청취 위치 {position} · 계산값 — ");
        items.push(item(
            run.design,
            format!("{seq:02}_{}_1 보정 전 메인", main.role),
            format!("{prefix}메인 스피커 원 응답(2 s 창, 필터 없음)"),
            raw,
            ExportAxis::Measurement,
        ));
        if !subs.is_empty() {
            let mut sum = vec![secs_engine::C::new(0.0, 0.0); raw.len()];
            for spectrum in &subs {
                for (out, value) in sum.iter_mut().zip(spectrum.iter()) {
                    *out += value;
                }
            }
            let tail = if view.has_sub_filters {
                "서브 원 응답의 단순 합(정렬 없음 — 서브 고정 출력 필터만)"
            } else {
                "서브 원 응답의 단순 합(정렬 없음·필터 없음)"
            };
            items.push(item(
                run.design,
                format!("{seq:02}_{}_1 보정 전 서브", main.role),
                format!("{prefix}{tail}"),
                &sum,
                ExportAxis::Measurement,
            ));
        }
        add_xo_items(run, &mut items, seq, main.role.as_str(), &prefix, &stages);
        let mut correction_pieces = lf_correction_pieces(run.settings);
        if let Some(piece) = rc_bands_piece(&run.settings.rc_bands) {
            correction_pieces.insert(0, piece);
        }
        let correction_pieces = if correction_pieces.is_empty() {
            String::new()
        } else {
            format!(" · {}", correction_pieces.join(" · "))
        };
        items.push(item(
            run.design,
            format!("{seq:02}_{}_3 합 후 보정", main.role),
            format!(
                "{prefix}2차: 탑+서브 합에 입력 보정({}) · 전체 지연 {} ms(시작 시각에서 뺌) · RC 상한 {} Hz{correction_pieces}",
                chain_text(run),
                format_fixed(run.design.latency_ms(), 1, false),
                format_fixed(run.design.rc_hi(), 0, false)
            ),
            &stages.output,
            ExportAxis::Corrected,
        ));
        if let Some(mimo) = mimo {
            let supports: Vec<_> = mimo
                .paths
                .paths
                .iter()
                .filter(|path| path.input == main.role)
                .collect();
            if !supports.is_empty() {
                let response = mimo
                    .applied
                    .iter()
                    .find(|(role, _)| role == &main.role)
                    .map(|(_, response)| response.as_slice())
                    .ok_or_else(|| ExportError::MissingResponse(main.role.clone()))?;
                let description = supports
                    .iter()
                    .map(|path| match &path.filter {
                        secs_types::chain::MimoFilter::Fir { .. }
                        | secs_types::chain::MimoFilter::FirLowRate { .. } => format!(
                            "{} FIR {}탭",
                            path.support,
                            grouped(path.filter.fir_len_48k())
                        ),
                        secs_types::chain::MimoFilter::Iir {
                            gain_db,
                            delay_ms,
                            polarity,
                            peq,
                            allpass,
                        } => format!(
                            "{} {} dB {} ms {} PEQ {} AP {}",
                            path.support,
                            format_fixed(*gain_db, 1, false),
                            format_fixed(*delay_ms, 1, false),
                            if *polarity > 0 { "+" } else { "-" },
                            peq.len(),
                            allpass.len()
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                items.push(item(
                    run.design,
                    format!("{seq:02}_{}_4 MIMO 적용({})", main.role, mimo.kind.name()),
                    format!(
                        "{prefix}MIMO {} 서포트 {}개(Fsiso {} Hz{}) — {description}",
                        mimo.kind.name(),
                        supports.len(),
                        format_g(mimo.fsiso, false),
                        mimo.cap_text
                    ),
                    response,
                    ExportAxis::Corrected,
                ));
            }
        }
    }
    Ok(items)
}

fn add_xo_items(
    run: &ExportRun<'_>,
    items: &mut Vec<MeasurementInput>,
    seq: usize,
    role: &str,
    prefix: &str,
    stages: &StageResponses,
) {
    let Some(xo) = run
        .design
        .main_channels()
        .find(|m| m.role == role)
        .and_then(|m| m.xo_hz)
        .filter(|v| *v != 0.0)
    else {
        return;
    };
    items.push(item(
        run.design,
        format!("{seq:02}_{role}_2 XO 타겟 메인"),
        format!(
            "{prefix}1차: 게인·딜레이·출력 PEQ(음향 XO 타겟)·전기 HP {} Hz",
            format_g(xo, false)
        ),
        &stages.top_xo,
        ExportAxis::Measurement,
    ));
    if let Some(sub) = &stages.sub_xo {
        items.push(item(
            run.design,
            format!("{seq:02}_{role}_2 XO 타겟 서브"),
            format!(
                "{prefix}1차: BA(게인·지연·극성)·서브 버스 PEQ·전기 LP — {}",
                sub_values_text(run)
            ),
            sub,
            ExportAxis::Measurement,
        ));
    }
}

pub fn stage_items(
    run: &ExportRun<'_>,
    label: Option<&str>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    stage_items_with_mimo(run, None, label)
}

pub fn stage_items_mimo(
    run: &ExportRun<'_>,
    mimo: &MimoResponses,
    label: Option<&str>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    stage_items_with_mimo(run, Some(mimo), label)
}

fn before_after_items_with_mimo(
    run: &ExportRun<'_>,
    mimo: Option<&MimoResponses>,
    sources: Option<&Sources>,
    originals: Option<&[Original]>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    let view = run.design.export_view()?;
    let position = run.design.main_position();
    let label = run.settings.label();
    let source_env = sources.and_then(|sources| sources.get(&position));
    let mut items = Vec::new();
    // Roles whose measurement at the listening position is in the file.
    let mut included = Vec::new();
    let mut seq = 0;
    for main in run.design.main_channels() {
        seq += 1;
        if let Some(measured) = run.design.measured(position, &main.role) {
            included.push(main.role.as_str());
            items.push(measured_item(
                seq,
                &main.role,
                position,
                measured,
                "",
                source_env.and_then(|sources| sources.get(&main.role)),
                originals,
            ));
        }
        let final_response = stages(run.design, &view, &main.role, position)?.output;
        let fir_taps = run.design.fir(&main.role).map_or(0, <[f64]>::len);
        let fir = if fir_taps > 1 {
            format!("FIR {}탭", grouped(fir_taps))
        } else {
            "FIR 없음".into()
        };
        let mut notes = format!(
            "SECS 보정 설계 · {label} · 청취 위치 {position} · 계산값 — 채널 보정(PEQ {}개 · {fir}) + 서브 합, 전체 지연 {} ms(시작 시각에서 뺌) · {}",
            main.input_peq.len(),
            format_fixed(run.design.latency_ms(), 1, false),
            rc_pieces(run).join(" · ")
        );
        if run.design.sub_roles().next().is_some() && main.xo_hz.is_some_and(|v| v != 0.0) {
            notes.push_str(" · 서브: ");
            notes.push_str(&sub_values_text(run));
        }
        let mut corrected = item(
            run.design,
            format!("{seq:02}_{}_2 보정 후 {label}", main.role),
            notes,
            &final_response,
            ExportAxis::Corrected,
        );
        corrected.source_info = source_env
            .and_then(|sources| sources.get(&main.role))
            .cloned();
        corrected.computed = true;
        if originals.is_some() {
            clear_curves(&mut corrected);
        }
        items.push(corrected);
        if let Some(mimo) = mimo {
            let support_count = mimo
                .paths
                .paths
                .iter()
                .filter(|path| path.input == main.role)
                .count();
            if support_count != 0 {
                let response = mimo
                    .applied
                    .iter()
                    .find(|(role, _)| role == &main.role)
                    .map(|(_, response)| response.as_slice())
                    .ok_or_else(|| ExportError::MissingResponse(main.role.clone()))?;
                let mut corrected = item(
                    run.design,
                    format!(
                        "{seq:02}_{}_3 보정 후 + MIMO({})",
                        main.role,
                        mimo.kind.name()
                    ),
                    format!(
                        "SECS 보정 설계 · {label} · 청취 위치 {position} · 계산값 — MIMO {} 서포트 {support_count}개 (Fsiso {} Hz{})",
                        mimo.kind.name(),
                        format_g(mimo.fsiso, false),
                        mimo.cap_text
                    ),
                    response,
                    ExportAxis::Corrected,
                );
                corrected.computed = originals.is_some();
                items.push(corrected);
            }
        }
    }
    for sub in run.design.sub_channels() {
        if let Some(measured) = run.design.measured(position, &sub.role) {
            included.push(sub.role.as_str());
            seq += 1;
            items.push(measured_item(
                seq,
                &sub.role,
                position,
                measured,
                &format!(" · DSP 값: {}", sub_value_text(sub)),
                source_env.and_then(|sources| sources.get(&sub.role)),
                originals,
            ));
        }
    }
    if let Some(originals) = originals {
        items.extend(
            originals
                .iter()
                // A speaker taken out of the configuration is not in the
                // design but keeps its measurements (F19).
                .filter(|original| {
                    original.position != position || !included.contains(&original.role.as_str())
                })
                .map(|original| original.item.clone()),
        );
    }
    Ok(items)
}

fn measured_item(
    seq: usize,
    role: &str,
    position: u32,
    measured: &secs_engine::Measurement,
    note: &str,
    source_info: Option<&SourceInfo>,
    originals: Option<&[Original]>,
) -> MeasurementInput {
    let mut item = MeasurementInput {
        title: format!("{seq:02}_{role}_1 보정 전(원 측정)"),
        notes: format!("SECS · 청취 위치 {position} · 원 측정 그대로(필터 없음){note}"),
        sample_rate_hz: measured.sample_rate,
        samples: (0..measured.samples.len())
            .map(|index| f64::from(measured.samples.at(index) as f32))
            .collect(),
        start_time_s: measured.t0,
        spl_offset_db: None,
        source_info: source_info.cloned(),
        computed: false,
    };
    let Some(originals) = originals else {
        return item;
    };
    if let Some(original) = originals
        .iter()
        .find(|original| original.position == position && original.role == role)
    {
        let title = item.title;
        let notes = item.notes;
        item = original.item.clone();
        item.title = title;
        item.notes = notes;
        item.computed = false;
    } else {
        clear_curves(&mut item);
    }
    item
}

fn clear_curves(item: &mut MeasurementInput) {
    if let Some(source_info) = &mut item.source_info {
        source_info.cal.clear();
    }
}

pub fn before_after_items(
    run: &ExportRun<'_>,
    sources: Option<&Sources>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    before_after_items_with_mimo(run, None, sources, None)
}

pub fn before_after_items_mimo(
    run: &ExportRun<'_>,
    mimo: &MimoResponses,
    sources: Option<&Sources>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    before_after_items_with_mimo(run, Some(mimo), sources, None)
}

/// Returns the REW mdat file name for the selected contents.
pub fn rew_mdat_filename(scope: MdatScope, label: &str) -> String {
    match scope {
        MdatScope::All => format!("SECS 원 측정+보정 결과 {label}.mdat"),
        MdatScope::Measurements => "SECS 원 측정.mdat".into(),
        MdatScope::Results => format!("SECS 보정 결과 {label}.mdat"),
    }
}

/// Builds the REW mdat items for the selected contents.
pub fn rew_mdat_items(
    run: Option<&ExportRun<'_>>,
    scope: MdatScope,
    originals: &[Original],
    mimo: Option<&MimoResponses>,
    sources: Option<&Sources>,
) -> Result<Vec<MeasurementInput>, ExportError> {
    if scope == MdatScope::Measurements {
        if originals.is_empty() {
            return Err(ExportError::NoMeasurements);
        }
        return Ok(originals
            .iter()
            .map(|original| original.item.clone())
            .collect());
    }
    let run = run.ok_or(ExportError::NoResult)?;
    let mut items = before_after_items_with_mimo(run, mimo, sources, Some(originals))?;
    if scope == MdatScope::Results {
        items.retain(|item| item.computed);
    }
    Ok(items)
}

/// Returns the staged REW mdat file name for a calibration label.
pub fn staged_mdat_filename(label: &str) -> String {
    format!("SECS 보정 설계 {label}.mdat")
}

/// Builds one REW mdat from prepared items without writing a file.
///
/// UUIDs are obtained before serialization so an injected source cannot fail
/// after the builder has started. The context reports the mdat builder's work.
/// `spl_offset_db` is the project's median REW SPL offset
/// (`secs_project::project_spl_offset`).
pub fn mdat_items_to_bytes(
    items: &[MeasurementInput],
    spl_offset_db: Option<f64>,
    now_ms: i64,
    uuid: &mut dyn FnMut() -> Result<u128, ExportError>,
    ctx: &secs_compute::Context,
) -> Result<Vec<u8>, ExportError> {
    let uuids = (0..items.len())
        .map(|_| uuid())
        .collect::<Result<Vec<_>, _>>()?;
    let mut uuids = uuids.into_iter();
    Ok(secs_mdat::build(
        items,
        TEMPLATE,
        spl_offset_db,
        now_ms,
        &mut || {
            uuids
                .next()
                .expect("one pre-generated UUID per validated measurement")
        },
        ctx,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc_pieces_use_agreement_and_lenient_evidence() {
        use secs_types::{calibration::RcHiBasis, notes::Note};
        let pieces = |basis, factor, hz, schroeder_hz, band_hz| {
            let note = Note::RcLimit {
                hz,
                auto: true,
                schroeder_hz,
                basis,
                factor,
                band_hz,
                band_t60_s: None,
                positions: (basis == RcHiBasis::Agreement).then_some(3),
            };
            rc_pieces_with_evidence(hz, true, schroeder_hz, Some(60.), false, &[], &[note])
        };
        assert_eq!(
            pieces(RcHiBasis::Agreement, 2, 210., None, None),
            ["RC 상한 210 Hz (위치 3곳 일치도)"]
        );
        // The cap scales with the factor (ADR 0021): 315 Hz x 2 is below 1 kHz.
        assert_eq!(
            pieces(RcHiBasis::Lenient, 2, 630., Some(200.), Some(315.)),
            [
                "RC 상한 630 Hz (너그러운 슈뢰더, 대역 315 Hz × 2)",
                "자동: 룸 볼륨 60 m³",
            ]
        );
        assert_eq!(
            pieces(RcHiBasis::Strict, 2, 1000., Some(550.), None),
            [
                "RC 상한 1000 Hz (슈뢰더 550 Hz × 2)",
                "자동: 룸 볼륨 60 m³",
                "자동 상한 최대 1000 Hz",
            ]
        );
        assert_eq!(
            pieces(RcHiBasis::Lenient, 2, 400., Some(154.), Some(200.)),
            [
                "RC 상한 400 Hz (너그러운 슈뢰더, 대역 200 Hz × 2)",
                "자동: 룸 볼륨 60 m³",
            ]
        );
        // The strict value is the higher one, so the band is not its reason.
        assert_eq!(
            pieces(RcHiBasis::Lenient, 1, 240., Some(240.), Some(125.))[0],
            "RC 상한 240 Hz (너그러운 슈뢰더, 엄격한 값 240 Hz)"
        );
        // The default basis at factor 1 keeps the upstream text.
        assert_eq!(
            pieces(RcHiBasis::Strict, 1, 240., Some(240.), None),
            rc_pieces_from_values(240., true, Some(240.), Some(60.), false, &[])
        );
    }

    #[test]
    fn rc_pieces_from_values_preserves_live_and_legacy_wording() {
        assert_eq!(
            rc_pieces_from_values(300.0, true, None, None, false, &[]),
            ["RC 상한 300 Hz (기본값)", "자동: 룸 볼륨 없음"]
        );
        assert_eq!(
            rc_pieces_from_values(300.0, true, None, None, true, &[]),
            ["RC 상한 300 Hz (자동)", "자동: 룸 볼륨 없음"]
        );
        assert_eq!(
            rc_pieces_from_values(300.0, false, None, Some(80.0), true, &[]),
            ["RC 상한 300 Hz (수동)"]
        );
        assert_eq!(
            rc_pieces_from_values(300.0, true, Some(420.0), Some(80.0), false, &[]),
            [
                "RC 상한 300 Hz (슈뢰더 420 Hz)",
                "자동: 룸 볼륨 80 m³",
                "자동 상한 최대 300 Hz",
            ]
        );
        assert_eq!(
            rc_pieces_from_values(
                300.0,
                false,
                None,
                None,
                false,
                &[
                    RcBand {
                        lo_hz: 1_000.0,
                        hi_hz: 2_000.0,
                    },
                    RcBand {
                        lo_hz: 15_000.0,
                        hi_hz: 20_000.0,
                    },
                ],
            ),
            [
                "RC 상한 300 Hz (수동)",
                "RC 추가 구간 1000–2000, 15000–20000 Hz"
            ]
        );
        let settings = CalibrationSettings {
            lf_align: true,
            mode_decay: true,
            hf_phase: true,
            ..Default::default()
        };
        assert_eq!(
            lf_correction_pieces(&settings),
            ["저음 도착 맞춤", "방 울림 줄임", "고역 위상 맞춤"]
        );
        let zero = CalibrationSettings {
            mode: Mode::Zero,
            ..settings
        };
        assert_eq!(lf_correction_pieces(&zero), ["방 울림 줄임"]);
    }

    #[test]
    fn warning_edges() {
        let mut settings = CalibrationSettings::default();
        let entry = secs_types::calibration::SubEntry {
            hp_hz: 30.0,
            lp_hz: 50.0,
            ..secs_types::calibration::SubEntry::default()
        };
        settings.subs_manual.push(("SW1".into(), entry));
        assert_eq!(
            sub_filter_warnings(&settings, &["SW1".into()]),
            vec![SubWarning::NarrowBand {
                role: "SW1".into(),
                hp_hz: 30.0,
                lp_hz: 50.0,
            }]
        );
    }
}
