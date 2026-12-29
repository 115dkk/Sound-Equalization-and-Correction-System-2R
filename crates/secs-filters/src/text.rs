//! Filter-value text.

use crate::{
    FilterPlan, FilterRun, FiltersError, HZ_PLACES, Op, Options, check_text_precision,
    ensure_safe_component, fir_files, format_rate_khz, utf8_bom, validate_options, validate_run,
};
use secs_graph::emit::grouped;
use secs_graph::emit::guard::find_ops;
use secs_graph::emit::pyfmt::{format_fixed, round_ndigits};
use secs_graph::files::PreparedBundle;
use secs_graph::{ExportGraph, SAMPLE_RATE};
use secs_types::ipc::{ExportKind, filter_export_block};
use std::path::PathBuf;

fn db(value: f64) -> String {
    let rounded = round_ndigits(value, 2) + 0.0;
    format_fixed(rounded, 2, true)
}

const Q_PLACES: usize = 3;

fn text_ops(
    ops: &[Op],
    firs: &[(String, String)],
    output_rate: u32,
) -> Result<Vec<String>, FiltersError> {
    let mut lines = Vec::new();
    let mut peq = 0;
    for op in ops {
        let tag = if op.is_fixed() { " (고정)" } else { "" };
        match op {
            Op::Peq {
                frequency,
                q,
                gain_db,
                ..
            } => {
                peq += 1;
                lines.push(format!(
                    "  PEQ {peq:<3}  {:>9} Hz   Q {:>7}   {:>7} dB{tag}",
                    format_fixed(*frequency, HZ_PLACES, false),
                    format_fixed(*q, Q_PLACES, false),
                    db(*gain_db)
                ));
            }
            Op::Fir { name, taps, .. } => lines.push(format!(
                "  FIR      {} ({} 탭, {} kHz)",
                firs.iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing FIR {name}")))?
                    .1,
                grouped(secs_dsp::rate::taps_at(taps.len(), output_rate)),
                format_rate_khz(output_rate)
            )),
            Op::FirLowRate {
                name,
                taps_low,
                fs_low,
                ..
            } => lines.push(format!(
                "  FIR      {} ({} 탭, {} kHz)",
                firs.iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing FIR {name}")))?
                    .1,
                grouped(
                    (taps_low.len() as f64 * (f64::from(output_rate) / fs_low)).ceil() as usize
                ),
                format_rate_khz(output_rate)
            )),
            Op::Gain { db: value, .. } => lines.push(format!("  게인     {} dB", db(*value))),
            Op::Invert { .. } => lines.push("  극성     반전".into()),
            Op::Hp {
                frequency, kind, ..
            }
            | Op::Lp {
                frequency, kind, ..
            } => lines.push(format!(
                "  {}       {} {}   {:>9} Hz{tag}",
                if matches!(op, Op::Hp { .. }) {
                    "HP"
                } else {
                    "LP"
                },
                &kind.name()[..2],
                &kind.name()[2..],
                format_fixed(*frequency, HZ_PLACES, false)
            )),
            Op::Ap { frequency, q, .. } => lines.push(format!(
                "  올패스   {:>9} Hz   Q {:>7}   (2차)",
                format_fixed(*frequency, HZ_PLACES, false),
                format_fixed(*q, Q_PLACES, false)
            )),
            Op::Delay { ms, .. } => lines.push(format!(
                "  딜레이   {} ms ({} 샘플 @ {} kHz)",
                format_fixed(ms.max(0.), 3, false),
                secs_graph::output_delay_samples(*ms, output_rate),
                format_rate_khz(output_rate)
            )),
        }
    }
    Ok(if lines.is_empty() {
        vec!["  (없음)".into()]
    } else {
        lines
    })
}

/// Build the human-readable Korean filter-value text.
pub fn filter_text(
    plan: &FilterPlan,
    firs: &[(String, String)],
    title: &str,
    info: &[String],
) -> Result<String, FiltersError> {
    check_text_precision(plan, SAMPLE_RATE, Q_PLACES)?;
    filter_text_at(plan, firs, title, info, SAMPLE_RATE)
}

fn filter_text_at(
    plan: &FilterPlan,
    firs: &[(String, String)],
    title: &str,
    info: &[String],
    output_rate: u32,
) -> Result<String, FiltersError> {
    plan.check_structure()?;
    let mut lines = vec![title.into()];
    lines.extend_from_slice(info);
    lines.extend([
        String::new(),
        "필터는 위에서 아래 순서로 겁니다.".into(),
        "· PEQ = 피킹(RBJ 바이쿼드): 중심 주파수 · Q · 게인".into(),
    ]);
    if !plan.send_ops.is_empty() || !plan.subs.is_empty() {
        lines.extend(["· HP · LP: LR 24 = 링크위츠-라일리 24 dB/oct(버터워스 2차 Q 0.7071 두 개), LR 12 = 2차 Q 0.5 하나, LR 48 = 버터워스 4차 두 번, BW = 버터워스".into(), "· 올패스 = 2차 올패스: 중심 주파수 · Q".into()]);
    }
    lines.extend([
        format!(
            "· FIR = 같은 폴더의 wav({} kHz, 32비트 float 모노)",
            format_rate_khz(output_rate)
        ),
        String::new(),
        "[신호 흐름]".into(),
    ]);
    if !plan.send_ops.is_empty() {
        lines.extend([
            "  입력 → 입력 보정(PEQ → FIR) ─┬─ 메인 경로(게인 → XO PEQ → HP → 딜레이) → 메인 출력"
                .into(),
            "                                └─ 서브 센드(LP) → 서브 버스".into(),
        ]);
    } else {
        lines.push("  채널마다: 입력 → PEQ → FIR → 게인 → 딜레이 → 출력".into());
    }
    if !plan.lfe_ops.is_empty() {
        lines.push("  LFE 입력 → 게인 → LP → 서브 버스".into());
    }
    if !plan.subs.is_empty() {
        lines.push("  서브 버스: 센드 합 × 서브별 게인 · 극성 → 버스 PEQ → 고정 필터 → 올패스 → 딜레이 → 서브 출력".into());
    }
    if !plan.mimo.is_empty() {
        lines.push(
            "  MIMO 서포트: 입력 원신호(입력 보정 전) → 경로 필터 → 서포트 스피커 출력에 더함"
                .into(),
        );
    }
    let rc_only = plan.send_ops.is_empty() && plan.subs.is_empty() && plan.mimo.is_empty();
    for (role, input) in &plan.input_ops {
        lines.push(String::new());
        if rc_only {
            lines.push(format!("== {role} =="));
            let mut ops = input.clone();
            ops.extend_from_slice(find_ops(&plan.main_ops, role).ok_or_else(|| {
                FiltersError::Invalid(format!("missing main operations for input {role}"))
            })?);
            lines.extend(text_ops(&ops, firs, output_rate)?);
        } else {
            lines.extend([format!("== 메인 {role} =="), "입력 보정".into()]);
            lines.extend(text_ops(input, firs, output_rate)?);
            lines.push("메인 경로".into());
            lines.extend(text_ops(
                find_ops(&plan.main_ops, role).ok_or_else(|| {
                    FiltersError::Invalid(format!("missing main operations for input {role}"))
                })?,
                firs,
                output_rate,
            )?);
            if let Some(send) = find_ops(&plan.send_ops, role) {
                lines.push("서브 센드".into());
                lines.extend(text_ops(send, firs, output_rate)?);
            }
        }
    }
    if !plan.lfe_ops.is_empty() {
        lines.extend([String::new(), "== LFE 입력 ==".into()]);
        lines.extend(text_ops(&plan.lfe_ops, firs, output_rate)?);
    }
    for (role, feed) in &plan.subs {
        let source = if feed.sources.is_empty() {
            "(없음 — 무음)".into()
        } else {
            feed.sources
                .iter()
                .map(|item| {
                    if item == "LFE" {
                        item.clone()
                    } else {
                        format!("{item} 센드")
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        lines.extend([
            String::new(),
            format!("== 서브 {role} =="),
            format!("  입력     {source} 의 합"),
            format!("  게인     {} dB", db(feed.gain_db)),
            format!(
                "  극성     {}",
                if feed.polarity > 0 {
                    "정상"
                } else {
                    "반전"
                }
            ),
        ]);
        lines.extend(text_ops(&feed.ops, firs, output_rate)?);
    }
    for (index, path) in plan.mimo.iter().enumerate() {
        lines.extend([
            String::new(),
            format!(
                "== MIMO 서포트 {}: 입력 {} → 스피커 {} 출력에 더함 ==",
                index + 1,
                path.input,
                path.support
            ),
        ]);
        lines.extend(text_ops(&path.ops, firs, output_rate)?);
    }
    Ok(lines.join("\n") + "\n")
}

#[allow(clippy::too_many_arguments)]
fn prepare_text_at(
    plan: &FilterPlan,
    file_name: &str,
    wav_prefix: &str,
    title: &str,
    info: &[String],
    output_rate: u32,
    ctx: &secs_compute::Context,
) -> Result<PreparedBundle, FiltersError> {
    if file_name.contains(['/', '\\', '\0']) || matches!(file_name, "." | "..") {
        return Err(FiltersError::Invalid(format!(
            "unsafe text filename {file_name:?}"
        )));
    }
    let prefix = format!("{}_", ensure_safe_component(wav_prefix)?);
    ctx.cancel().check()?;
    let (firs, wavs) = fir_files(plan, &prefix, output_rate, ctx)?;
    let text = utf8_bom(&filter_text_at(plan, &firs, title, info, output_rate)?);
    ctx.cancel().check()?;
    let entry = PathBuf::from(file_name);
    let mut files = wavs
        .iter()
        .map(|(name, bytes)| (PathBuf::from(name), bytes.clone()))
        .collect::<Vec<_>>();
    files.push((entry.clone(), text));
    let mut reported = vec![entry.clone()];
    reported.extend(wavs.into_iter().map(|(name, _)| PathBuf::from(name)));
    Ok(PreparedBundle::new(files, entry, reported))
}

/// Prepares a filter-value text file and all referenced FIR WAV files in memory.
pub fn prepare_filter_text(
    graph: &ExportGraph,
    run: &FilterRun<'_>,
    options: &Options,
    ctx: &secs_compute::Context,
) -> Result<PreparedBundle, FiltersError> {
    validate_options(options, false)?;
    check_text_precision(graph.plan(), options.output_rate, Q_PLACES)?;
    if let Some(block) = filter_export_block(
        ExportKind::FilterText,
        !graph.chain().subs.is_empty(),
        graph.mimo().is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run, graph)?;
    let info = vec![
        format!(
            "만든 때 {} · 전체 지연 {} ms · {}",
            run.stamp,
            format_fixed(run.latency_ms, 1, false),
            run.rc_pieces.join(" · ")
        ),
        format!(
            "샘플레이트 {} Hz(FIR wav · 딜레이 샘플 수 기준)",
            options.output_rate
        ),
    ];
    prepare_text_at(
        graph.plan(),
        &format!("SECS 필터 {}.txt", run.label),
        &format!("secs_{}", run.mode),
        &format!("SECS 2 보정 필터 — {}", run.label),
        &info,
        options.output_rate,
        ctx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerated_delay_prints_zero_at_every_rate() {
        for rate in secs_dsp::rate::OUTPUT_RATES {
            let lines = text_ops(
                &[Op::Delay {
                    ms: -0.010,
                    fixed: false,
                }],
                &[],
                rate,
            )
            .unwrap();
            assert!(lines[0].contains("0.000 ms (0 샘플"), "{}", lines[0]);
        }
    }
}
