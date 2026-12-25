//! Convolution bundle: one impulse response and CSV per path, routing, ReaScript and guide.

use crate::render::{self, RenderedPath};
use crate::{FilterRun, FiltersError, Options, validate_options, validate_run};
use secs_dsp::Complex64;
use secs_graph::ExportGraph;
use secs_graph::emit::pyfmt::format_fixed;
use secs_graph::files::{PreparedBundle, wav_bytes};
use secs_types::ipc::{ExportKind, filter_export_block};
use std::path::PathBuf;

/// Complete convolution bundle application guide filename.
pub const CONVOLUTION_GUIDE: &str = "컨볼루션 적용 방법.txt";

/// Maximum impulse-response length of a convolution export.
pub const CONVOLUTION_MAX_LEN: usize = 1 << 20;

#[derive(serde::Serialize)]
struct ConvolutionRouting<'a> {
    schema: u32,
    sample_rate: u32,
    length: usize,
    format: &'static str,
    headroom_db: f64,
    inputs: &'a [String],
    outputs: &'a [String],
    paths: Vec<ConvolutionRoute>,
}

#[derive(serde::Serialize)]
struct ConvolutionRoute {
    input: String,
    output: String,
    wav: String,
    csv: String,
    peak_gain_db: f64,
    delay_ms: f64,
}

fn convolution_grid(rate: u32) -> Vec<f64> {
    let end = f64::from(rate) / 2.0;
    let mut frequencies = Vec::new();
    let mut index = 0_u32;
    loop {
        let frequency = 10.0 * 2_f64.powf(f64::from(index) / 48.0);
        if frequency >= end {
            break;
        }
        frequencies.push(frequency);
        index += 1;
    }
    frequencies.push(end);
    frequencies
}

/// Kept out of line: inlined into the closure of [`encode_path`]'s map, this
/// loop took a quarter more CPU time (docs/perf/convolution-export.md).
#[inline(never)]
fn exact_dtft_cancellable(
    samples: &[f64],
    frequency: f64,
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<Complex64, FiltersError> {
    let step = Complex64::from_polar(
        1.0,
        -2.0 * std::f64::consts::PI * frequency / f64::from(rate),
    );
    let mut phase = Complex64::new(1.0, 0.0);
    let mut response = Complex64::new(0.0, 0.0);
    for (index, &sample) in samples.iter().enumerate() {
        if index.is_multiple_of(4096) {
            ctx.cancel().check()?;
        }
        response += phase * sample;
        phase *= step;
    }
    Ok(response)
}

fn convolution_csv(
    samples: &[f64],
    frequencies: &[f64],
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<(String, f64), FiltersError> {
    let mut text = String::from("frequency_hz,magnitude_db,phase_deg\n");
    let mut peak = 0.0_f64;
    for &frequency in frequencies {
        let response = exact_dtft_cancellable(samples, frequency, rate, ctx)?;
        let magnitude = response.norm();
        if (20.0..=20_000.0).contains(&frequency) {
            peak = peak.max(magnitude);
        }
        let magnitude_db = if magnitude == 0.0 {
            -200.0
        } else {
            20.0 * magnitude.log10()
        };
        let mut phase = if magnitude == 0.0 {
            0.0
        } else {
            response.arg().to_degrees()
        };
        if phase <= -180.0 {
            phase += 360.0;
        }
        text.push_str(&format!(
            "{frequency},{magnitude_db:.6},{:.3}\n",
            phase + 0.0
        ));
    }
    Ok((text, peak))
}

fn convolution_guide(
    rate: u32,
    length: usize,
    headroom_db: f64,
    paths: &[ConvolutionRoute],
    extra_rates: &[u32],
) -> String {
    let headroom = format_fixed(headroom_db, 1, false);
    let mut outputs = std::collections::BTreeSet::new();
    let summed = paths.iter().any(|path| !outputs.insert(&path.output));
    let lfe = paths.iter().any(|path| path.input == "LFE");
    let mut guidance =
        format!("헤드룸: 클리핑을 막으려고 모든 파일에 {headroom} dB 감쇠를 넣었습니다.");
    if summed {
        guidance.push_str(" 입력 하나를 기준으로 정한 값입니다. 여러 입력이 한 출력에 합쳐지면 레벨이 더 높아질 수 있습니다.");
    } else if !lfe {
        guidance.push_str(" 컨볼버에서 따로 줄이지 않아도 됩니다.");
    }
    if lfe {
        guidance.push_str(
            " LFE는 헤드룸 계산에 넣지 않았습니다. 소리가 찢어지면 컨볼버의 레벨을 더 낮추십시오.",
        );
    }
    let mut lines = vec![
        "SECS 2R 컨볼루션 IR".to_owned(),
        String::new(),
        "이 폴더의 WAV는 보정 필터 전체(FIR, PEQ, 크로스오버, 올패스, 게인, 극성, 딜레이)를 입력과 출력 쌍마다 하나로 합친 임펄스 응답입니다.".to_owned(),
        format!("형식: {rate} Hz, 32비트 float, 모노. 모든 파일의 길이는 {length} 샘플로 같습니다."),
        guidance,
        String::new(),
        "거는 법".to_owned(),
        "- 아래 표의 한 줄은 입력 채널 하나를 그 WAV로 컨볼루션해 출력 채널 하나로 보내는 연결입니다.".to_owned(),
        "- 같은 출력으로 가는 줄이 여럿이면 결과를 더하십시오(서브 합산, LFE, MIMO 서포트).".to_owned(),
        "- 입력과 출력의 이름이 같고 그 출력으로 가는 줄이 하나뿐이면 그 WAV 하나만 거십시오.".to_owned(),
        format!("- 재생 장치와 컨볼버의 샘플레이트를 {rate} Hz로 맞추십시오."),
        String::new(),
        "입력 → 출력 | 파일 | 최대 이득 | 지연".to_owned(),
    ];
    lines.extend(paths.iter().map(|path| {
        format!(
            "{} → {} | {} | {} dB | {} ms",
            path.input,
            path.output,
            path.wav,
            format_fixed(path.peak_gain_db, 1, true),
            format_fixed(path.delay_ms, 3, false)
        )
    }));
    if !extra_rates.is_empty() {
        lines.extend([
            String::new(),
            format!(
                "추가 샘플레이트 폴더: {}",
                extra_rates
                    .iter()
                    .map(|rate| format!("{rate}Hz/"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ]);
    }
    lines.extend([
        String::new(),
        "같은 이름의 .csv에는 줄마다 주파수 응답(Hz, dB, 위상)이 있습니다. 기계가 읽는 표는 routing.json입니다.".to_owned(),
        String::new(),
        "REAPER에서는 secs2r_reaper.lua로 보정 트랙과 출력을 한 번에 연결합니다. Actions → Show action list → New action → Load ReaScript에서 이 파일을 불러온 뒤, 원본 트랙을 선택하고 실행하십시오. 원본의 채널 순서는 내보낸 입력 순서와 같아야 합니다. 원본의 마스터/상위 폴더 보내기는 꺼지고, 보정 신호만 출력합니다. 같은 원본을 선택해 다시 실행하면 이전 보정 트랙을 바꿉니다. WAV와 스크립트는 같은 폴더에 두십시오.".to_owned(),
    ]);
    lines.join("\r\n") + "\r\n"
}

/// Quote UTF-8 for Lua without JSON-only escapes such as `\uXXXX`.
fn lua_string(value: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            ch if ch.is_control() => {
                for byte in ch.to_string().bytes() {
                    quoted.push_str(&format!("\\{byte:03}"));
                }
            }
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

/// The routing table, not a second graph traversal, is the source of both exports.
fn convolution_reaper(routing: &ConvolutionRouting<'_>, design_name: Option<&str>) -> String {
    let name = design_name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("보정");
    let mut script = format!(
        "local design_name = {}\nlocal sample_rate = {}\nlocal input_channels = {}\nlocal output_channels = {}\nlocal paths = {{\n",
        lua_string(name),
        routing.sample_rate,
        routing.inputs.len().max(2).next_multiple_of(2),
        routing.outputs.len().max(2).next_multiple_of(2),
    );
    for path in &routing.paths {
        let input = routing
            .inputs
            .iter()
            .position(|input| input == &path.input)
            .expect("rendered input")
            + 1;
        let output = routing
            .outputs
            .iter()
            .position(|output| output == &path.output)
            .expect("rendered output")
            + 1;
        script.push_str(&format!(
            "  {{input = {input}, output = {output}, wav = {}, name = {}}},\n",
            lua_string(&path.wav),
            lua_string(&format!("{} → {}", path.input, path.output)),
        ));
    }
    script.push_str("}\n\n");
    // Git's Windows checkout may use CRLF; bundle bytes must not depend on it.
    script.push_str(&include_str!("convolution_reaper.lua").replace("\r\n", "\n"));
    script
}

/// One path's routing entry with its WAV and CSV bytes.
fn encode_path(
    path: &RenderedPath,
    attenuation: f64,
    frequencies: &[f64],
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<(ConvolutionRoute, Vec<u8>, Vec<u8>), FiltersError> {
    let stem = format!("{}_to_{}", path.input, path.output);
    let written = path
        .response
        .iter()
        .map(|sample| f64::from((*sample * attenuation) as f32))
        .collect::<Vec<_>>();
    let (csv_text, written_peak) = convolution_csv(&written, frequencies, rate, ctx)?;
    let peak = written_peak / attenuation;
    let peak_gain_db = if peak == 0.0 {
        -200.0
    } else {
        20.0 * peak.log10()
    };
    let wav = wav_bytes(&written, rate)
        .map_err(|error| FiltersError::Invalid(format!("{stem}: {error}")))?;
    let route = ConvolutionRoute {
        input: path.input.clone(),
        output: path.output.clone(),
        wav: format!("{stem}.wav"),
        csv: format!("{stem}.csv"),
        peak_gain_db,
        delay_ms: path.delay_ms,
    };
    Ok((route, wav, csv_text.into_bytes()))
}

/// Prepares complete per-path convolution WAV, CSV, routing, ReaScript and
/// guide files in memory. The optional display name is quoted as Lua data.
pub fn prepare_convolution(
    graph: &ExportGraph,
    run: &FilterRun<'_>,
    options: &Options,
    design_name: Option<&str>,
    ctx: &secs_compute::Context,
) -> Result<PreparedBundle, FiltersError> {
    validate_options(options, true)?;
    for &rate in std::iter::once(&options.output_rate).chain(&options.extra_rates) {
        graph.plan().check_output_rate(rate)?;
    }
    if let Some(block) = filter_export_block(
        ExportKind::Convolution,
        !graph.chain().subs.is_empty(),
        graph.mimo().is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run, graph)?;
    let plan = graph.plan();
    let headroom_db = secs_graph::headroom_db_half_db(plan)?;
    let attenuation = 10_f64.powf(-headroom_db / 20.0);
    let rates = u64::try_from(1 + options.extra_rates.len())
        .expect("the resident output-rate list length fits in u64");
    let pairs = u64::try_from(plan.inputs.len())
        .expect("the resident input list length fits in u64")
        .checked_mul(
            u64::try_from(plan.outputs.len()).expect("the resident output list length fits in u64"),
        )
        .ok_or_else(|| FiltersError::Invalid("convolution pair count overflow".into()))?;
    let total = rates
        .checked_mul(2)
        .and_then(|count| count.checked_mul(pairs))
        .ok_or_else(|| FiltersError::Invalid("convolution progress count overflow".into()))?;
    let progress =
        (total != 0).then(|| ctx.stage(secs_types::rules::stage::FILTERS_CONVOLUTION, total));
    ctx.cancel().check()?;
    let mut files = Vec::new();
    for (rate, prefix) in std::iter::once((options.output_rate, PathBuf::new())).chain(
        options
            .extra_rates
            .iter()
            .map(|&rate| (rate, PathBuf::from(format!("{rate}Hz")))),
    ) {
        let rendered = render::render_paths_at_cancellable_reported(
            plan,
            CONVOLUTION_MAX_LEN,
            rate,
            ctx,
            &|| {
                if let Some(progress) = &progress {
                    progress.advance(1);
                }
            },
        )?;
        let frequencies = convolution_grid(rate);
        // Encoding is most of the export's CPU time (docs/perf/
        // convolution-export.md), and no path reads another's. `try_map` keeps
        // the order, so the bytes do not depend on the thread count (ADR 0007).
        let encoded = ctx
            .try_map(rendered.paths.iter().collect(), |path| {
                let encoded = encode_path(path, attenuation, &frequencies, rate, ctx)?;
                if let Some(progress) = &progress {
                    progress.advance(1);
                }
                Ok(encoded)
            })
            .map_err(|error| match error {
                secs_compute::MapError::Cancelled => FiltersError::Cancelled,
                secs_compute::MapError::Item { error, .. } => error,
            })?;
        let mut routes = Vec::with_capacity(encoded.len());
        for (route, wav, csv) in encoded {
            files.push((prefix.join(&route.wav), wav));
            files.push((prefix.join(&route.csv), csv));
            routes.push(route);
        }
        if let Some(progress) = &progress {
            let encoded = u64::try_from(rendered.paths.len())
                .expect("the resident rendered-path list length fits in u64");
            progress.advance(pairs.saturating_sub(encoded));
        }
        if prefix.as_os_str().is_empty() {
            let guide = convolution_guide(
                rate,
                rendered.length,
                headroom_db,
                &routes,
                &options.extra_rates,
            );
            files.push((PathBuf::from(CONVOLUTION_GUIDE), guide.into_bytes()));
        }
        let routing = ConvolutionRouting {
            schema: 1,
            sample_rate: rate,
            length: rendered.length,
            format: "f32",
            headroom_db,
            inputs: &rendered.inputs,
            outputs: &rendered.outputs,
            paths: routes,
        };
        files.push((
            prefix.join("secs2r_reaper.lua"),
            convolution_reaper(&routing, design_name).into_bytes(),
        ));
        let entry = prefix.join("routing.json");
        let mut routing_bytes = serde_json::to_vec_pretty(&routing)
            .map_err(|error| FiltersError::Invalid(format!("routing.json: {error}")))?;
        routing_bytes.push(b'\n');
        files.push((entry, routing_bytes));
    }
    let reported = files.iter().map(|(path, _)| path.clone()).collect();
    Ok(PreparedBundle::new(
        files,
        PathBuf::from("routing.json"),
        reported,
    ))
}

#[cfg(test)]
#[path = "reaper_tests.rs"]
mod reaper_tests;

#[cfg(test)]
mod convolution_guide_tests {
    #[test]
    fn convolution_guide_names_summed_inputs_and_lfe() {
        let route = |input: &str, output: &str| super::ConvolutionRoute {
            input: input.into(),
            output: output.into(),
            wav: "ir.wav".into(),
            csv: "ir.csv".into(),
            peak_gain_db: 0.,
            delay_ms: 0.,
        };
        let mut routes = vec![route("L", "L"), route("R", "R")];
        let guide = |paths: &[_]| super::convolution_guide(48000, 4096, 2., paths, &[]);
        assert!(guide(&routes).contains("따로 줄이지 않아도 됩니다"));
        routes.extend([route("L", "SW1"), route("R", "SW1")]);
        assert!(!guide(&routes).contains("따로 줄이지 않아도 됩니다"));
        assert!(guide(&routes).contains("합쳐지면"));
        routes.push(route("LFE", "SW1"));
        assert!(
            guide(&routes).contains("LFE") && guide(&routes).contains("계산에 넣지 않았습니다")
        );
    }

    #[test]
    fn convolution_guide_formats_exact_ties_like_python_td226() {
        let route = super::ConvolutionRoute {
            input: "L".into(),
            output: "L".into(),
            wav: "L_to_L.wav".into(),
            csv: "L_to_L.csv".into(),
            peak_gain_db: 2.25,
            delay_ms: 1.2345,
        };
        let guide = super::convolution_guide(48_000, 4096, 2.25, &[route], &[]);
        assert!(guide.contains("모든 파일에 2.2 dB 감쇠"));
        assert!(guide.contains("L → L | L_to_L.wav | +2.2 dB | 1.234 ms"));
    }

    #[test]
    fn convolution_guide_rows_follow_their_header_td357() {
        let route = super::ConvolutionRoute {
            input: "L".into(),
            output: "L".into(),
            wav: "L_to_L.wav".into(),
            csv: "L_to_L.csv".into(),
            peak_gain_db: 2.0,
            delay_ms: 1.0,
        };
        let guide = super::convolution_guide(48_000, 4096, 2.0, &[route], &[44_100, 96_000]);
        assert!(
            guide.contains(
                "입력 → 출력 | 파일 | 최대 이득 | 지연\r\n\
                 L → L | L_to_L.wav | +2.0 dB | 1.000 ms\r\n\
                 \r\n\
                 추가 샘플레이트 폴더: 44100Hz/, 96000Hz/\r\n"
            ),
            "{guide}"
        );
    }
}
