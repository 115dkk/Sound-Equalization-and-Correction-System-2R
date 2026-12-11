#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod support;

use secs_camilla::note;
use secs_camilla::pyfmt::{format_fixed, format_g, repr_f64, round_ndigits};
use secs_camilla::{
    CamillaError, Config, Device, DeviceValue, Options, PreparedConfig, RunLabels,
    prepare_config as prepare_config_with_graph,
};
use secs_compute::Context;
use secs_graph::{ExportGraph, LfeChoice};
use secs_oracle::{Fixture, goldens};
use secs_types::calibration::RcBand;
use secs_types::chain::{
    BandType, MainChannel, MimoFilter, MimoPath, MimoPaths, SignalChain, SubChannel,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);
const EXPECTED_GRAPH_REFUSALS: [(&str, &str); 1] =
    [("camilla/direct_rounding", "main.L.top_peq[0].frequency")];

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("secs_camilla_{label}_{}_{id}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn export_graph(
    chain: &SignalChain,
    mimo: Option<&MimoPaths>,
    options: &Options,
) -> Result<ExportGraph, CamillaError> {
    let lfe = options
        .lfe_gain_db
        .map_or(LfeChoice::Omit, |gain_db| LfeChoice::Include {
            gain_db,
            lp_hz: options.lfe_lp_hz,
        });
    Ok(ExportGraph::build(chain, mimo, lfe)?)
}

fn prepare_config(
    chain: &SignalChain,
    out: &Path,
    name: &str,
    options: &Options,
    mimo: Option<&MimoPaths>,
) -> Result<PreparedConfig, CamillaError> {
    let safe = secs_graph::emit::guard::safe_component(name)?;
    let graph = export_graph(chain, mimo, options)?;
    prepare_config_with_graph(
        &graph,
        out,
        &out.join("configs"),
        name,
        &format!("{safe}_"),
        options,
        &Context::serial(),
        &|_| {},
    )
}

fn make_config(
    chain: &SignalChain,
    out: &Path,
    config_dir: &Path,
    fir_prefix: &str,
    options: &Options,
    mimo: Option<&MimoPaths>,
) -> Result<Config, CamillaError> {
    let graph = export_graph(chain, mimo, options)?;
    Ok(prepare_config_with_graph(
        &graph,
        out,
        config_dir,
        "test",
        fir_prefix,
        options,
        &Context::serial(),
        &|_| {},
    )?
    .config()
    .clone())
}

fn install_prepared(
    out: &Path,
    prepared: PreparedConfig,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    _before_install: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<secs_graph::files::BundleInstall, CamillaError> {
    Ok(secs_graph::files::install_bundle(
        out,
        prepared.into_bundle(),
        &Context::serial(),
        after_stage_write,
    )?)
}

fn write_config(
    chain: &SignalChain,
    out: &Path,
    name: &str,
    options: &Options,
    mimo: Option<&MimoPaths>,
) -> Result<Vec<PathBuf>, CamillaError> {
    Ok(install_prepared(
        out,
        prepare_config(chain, out, name, options, mimo)?,
        &|_, _| Ok(()),
        &|_, _| Ok(()),
    )?
    .files)
}

fn write_config_observed(
    chain: &SignalChain,
    out: &Path,
    name: &str,
    options: &Options,
    mimo: Option<&MimoPaths>,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    before_install: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<secs_graph::files::BundleInstall, CamillaError> {
    install_prepared(
        out,
        prepare_config(chain, out, name, options, mimo)?,
        after_stage_write,
        before_install,
    )
}

fn export(
    chain: &SignalChain,
    folder: &Path,
    labels: &RunLabels,
    mimo: Option<&MimoPaths>,
) -> Result<Vec<PathBuf>, CamillaError> {
    let mut options = Options {
        note: labels.note.clone(),
        latency_ms: Some(labels.latency_ms),
        mode: labels.mode.clone(),
        ..Options::default()
    };
    options.bypass = false;
    write_config(
        chain,
        folder,
        &format!("secs_{}", labels.mode),
        &options,
        mimo,
    )
}

fn snapshot_files(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn visit(
        root: &Path,
        current: &Path,
        files: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>,
    ) {
        for entry in fs::read_dir(current).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }

    let mut files = std::collections::BTreeMap::new();
    visit(root, root, &mut files);
    files
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

fn peqs(value: &Value) -> Vec<(f64, f64, f64)> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|band| {
            let band = band.as_array().unwrap();
            (number(&band[0]), number(&band[1]), number(&band[2]))
        })
        .collect()
}

fn allpasses(value: &Value) -> Vec<(f64, f64)> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|band| {
            let band = band.as_array().unwrap();
            (number(&band[0]), number(&band[1]))
        })
        .collect()
}

fn band(value: &Value) -> BandType {
    BandType::from_name(value.as_str().unwrap())
}

fn mimo_paths(fixture: &Fixture) -> MimoPaths {
    let value = &fixture.outputs()["paths"];
    MimoPaths {
        fsiso: number(&value["fsiso"]),
        paths: value["paths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| {
                let filter = &path["filter"];
                let filter = if let Some(value) = filter.get("Iir") {
                    MimoFilter::Iir {
                        gain_db: number(&value["gain_db"]),
                        delay_ms: number(&value["delay_ms"]),
                        polarity: value["polarity"].as_i64().unwrap() as i8,
                        peq: peqs(&value["peq"]),
                        allpass: allpasses(&value["allpass"]),
                    }
                } else {
                    MimoFilter::Fir {
                        taps_48k: fixture.f64s(&filter["Fir"]["taps_48k"]),
                    }
                };
                MimoPath {
                    input: path["input"].as_str().unwrap().into(),
                    support: path["support"].as_str().unwrap().into(),
                    filter,
                    low_hz: number(&path["low_hz"]),
                    delay_ms: number(&path["delay_ms"]),
                }
            })
            .collect(),
    }
}

fn chain(fixture: &Fixture) -> SignalChain {
    let value = &fixture.inputs()["chain"];
    let mains = value["mains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|main| MainChannel {
            role: main["role"].as_str().unwrap().into(),
            input_peq: peqs(&main["input_peq"]),
            fir: fixture.f64s(&main["fir"]),
            gain_db: number(&main["gain_db"]),
            polarity: None,
            delay_ms: number(&main["delay_ms"]),
            xo_hz: main["xo_hz"].as_f64(),
            top_peq: peqs(&main["top_peq"]),
            align_delay_ms: number(&main["align_delay_ms"]),
        })
        .collect();
    let subs = value["subs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|sub| SubChannel {
            role: sub["role"].as_str().unwrap().into(),
            gain_db: number(&sub["gain_db"]),
            delay_ms: number(&sub["delay_ms"]),
            polarity: sub["polarity"].as_i64().unwrap() as i8,
            allpass: allpasses(&sub["allpass"]),
            hp_hz: number(&sub["hp_hz"]),
            hp_type: band(&sub["hp_type"]),
            lp_hz: number(&sub["lp_hz"]),
            lp_type: band(&sub["lp_type"]),
            peq: peqs(&sub["peq"]),
            mode: sub["mode"].as_str().unwrap().into(),
        })
        .collect();
    SignalChain {
        input_hp_hz: None,
        sample_rate: value["sample_rate"].as_u64().unwrap() as u32,
        mains,
        subs,
        sub_bus_peq: peqs(&value["sub_bus_peq"]),
        main_extra_ms: number(&value["main_extra_ms"]),
        lift_ms: number(&value["lift_ms"]),
        latency_ms: number(&value["latency_ms"]),
    }
}

fn device(value: &Value) -> Device {
    Device(
        value
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| {
                let value = if let Some(value) = value.as_str() {
                    DeviceValue::Str(value.into())
                } else if let Some(value) = value.as_bool() {
                    DeviceValue::Bool(value)
                } else if let Some(value) = value.as_i64() {
                    DeviceValue::Int(value)
                } else {
                    DeviceValue::Float(value.as_f64().unwrap())
                };
                (key.clone(), value)
            })
            .collect(),
    )
}

fn direct_options(fixture: &Fixture) -> Options {
    let values = &fixture.inputs()["options"];
    let mut options = Options::default();
    if let Some(value) = values.get("capture") {
        options.capture = Some(device(value));
    } else {
        options.capture = Some(Device(vec![
            ("type".into(), DeviceValue::Str("RawFile".into())),
            (
                "channels".into(),
                DeviceValue::Int(
                    fixture.inputs()["chain"]["mains"].as_array().unwrap().len() as i64
                ),
            ),
        ]));
    }
    if let Some(value) = values.get("playback") {
        options.playback = Some(device(value));
    } else {
        let chain = &fixture.inputs()["chain"];
        options.playback = Some(Device(vec![
            ("type".into(), DeviceValue::Str("File".into())),
            (
                "channels".into(),
                DeviceValue::Int(
                    (chain["mains"].as_array().unwrap().len()
                        + chain["subs"].as_array().unwrap().len()) as i64,
                ),
            ),
        ]));
    }
    if let Some(value) = values.get("chunksize") {
        options.chunksize = value.as_u64().unwrap() as u32;
    }
    if let Some(value) = values.get("note") {
        options.note = value.as_str().unwrap().into();
    }
    if let Some(value) = values.get("latency_ms") {
        options.latency_ms = Some(number(value));
    }
    if let Some(value) = values.get("mode") {
        options.mode = value.as_str().unwrap().into();
    }
    if values.get("lfe_gain_db").is_some_and(Value::is_null) {
        options.lfe_gain_db = None;
    } else if let Some(value) = values.get("lfe_gain_db") {
        options.lfe_gain_db = Some(number(value));
    }
    if let Some(value) = values.get("lfe_lp_hz") {
        options.lfe_lp_hz = number(value);
    }
    options
}

fn labels(fixture: &Fixture) -> RunLabels {
    let cap = fixture.inputs()["labels"]["mimo_max_supports"]
        .as_u64()
        .unwrap_or(0) as usize;
    labels_with_cap(fixture, cap)
}

/// The labels the service gives this fixture's run, with `max_supports` as
/// the run's per-input support cap.
fn labels_with_cap(fixture: &Fixture, max_supports: usize) -> RunLabels {
    let values = &fixture.inputs()["labels"];
    let mode: secs_types::calibration::Mode =
        serde_json::from_value(values["mode"].clone()).unwrap();
    let mimo = fixture
        .id
        .starts_with("export_mimo/")
        .then(|| note::MimoNote::for_paths(&mimo_paths(fixture), max_supports))
        .flatten();
    RunLabels {
        mode: note::mode_name(mode, number(&values["ultra_ms"])),
        note: note::camilla_note(
            mode,
            number(&values["latency_ms"]),
            number(&values["rc_hi_hz"]),
            mimo.as_ref(),
        ),
        latency_ms: number(&values["latency_ms"]),
    }
}

fn expected_blob(fixture: &Fixture, descriptor: &Value) -> Vec<u8> {
    let name = descriptor["blob"].as_str().unwrap();
    fs::read(goldens().join("camilla").join(name))
        .unwrap_or_else(|error| panic!("{} {name}: {error}", fixture.id))
}

fn replace_folder(text: &str, folder: &Path) -> String {
    text.replace(&folder.to_string_lossy().replace('\\', "/"), "{OUT}")
}

const FREQUENCIES: [f64; 11] = [
    7.0, 20.0, 31.0, 43.0, 80.0, 120.0, 173.0, 350.0, 1000.0, 8765.0, 20_000.0,
];

fn yaml_head(yaml: &str) -> &str {
    yaml.split_once("\nfilters:\n").unwrap().0
}

fn assert_yaml_transfer(
    id: &str,
    got: &str,
    expected: &str,
    got_wav: &dyn Fn(&str) -> Vec<u8>,
    expected_wav: &dyn Fn(&str) -> Vec<u8>,
) {
    assert_eq!(yaml_head(got), yaml_head(expected), "{id} YAML head");
    let input_count = |yaml: &str| {
        serde_json::from_str::<Value>(
            yaml.lines()
                .find_map(|line| line.strip_prefix("  route_in: "))
                .unwrap(),
        )
        .unwrap()["channels"]["in"]
            .as_u64()
            .unwrap() as usize
    };
    let inputs = input_count(expected);
    assert_eq!(input_count(got), inputs, "{id} input channels");
    let mut max_expected = 0.0_f64;
    let convolution_paths = |yaml: &str| {
        yaml_filters(yaml)
            .into_values()
            .filter(|filter| filter["type"] == "Conv")
            .map(|filter| {
                filter["parameters"]["filename"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        convolution_paths(got),
        convolution_paths(expected),
        "{id} convolution paths"
    );
    for input in 0..inputs {
        for frequency in FREQUENCIES {
            let got = support::camilla_graph::transfer(got, got_wav, input, frequency);
            let expected =
                support::camilla_graph::transfer(expected, expected_wav, input, frequency);
            assert_eq!(got.len(), expected.len(), "{id} input {input}");
            for (output, (got, expected)) in got.iter().zip(&expected).enumerate() {
                max_expected = max_expected.max(expected.norm());
                assert!(
                    (*got - *expected).norm() <= 2e-12 * expected.norm().max(1.0),
                    "{id} input {input} output {output} frequency {frequency}: {got} != {expected}"
                );
            }
        }
    }
    assert!(
        max_expected >= 1e-3,
        "{id}: expected Camilla responses are all silent ({max_expected})"
    );
}

fn yaml_filters(yaml: &str) -> std::collections::BTreeMap<String, Value> {
    yaml_section(yaml, "filters:")
}

fn yaml_mixers(yaml: &str) -> std::collections::BTreeMap<String, Value> {
    yaml_section(yaml, "mixers:")
}

fn yaml_section(yaml: &str, wanted: &str) -> std::collections::BTreeMap<String, Value> {
    let mut section = "";
    let mut result = std::collections::BTreeMap::new();
    for line in yaml.lines() {
        if ["filters:", "mixers:", "pipeline:"].contains(&line) {
            section = line;
        } else if section == wanted
            && let Some(row) = line.strip_prefix("  ")
            && let Some((name, json)) = row.split_once(": ")
        {
            result.insert(name.into(), serde_json::from_str(json).unwrap());
        }
    }
    result
}

fn yaml_pipeline(yaml: &str) -> Vec<Value> {
    let mut section = "";
    let mut result = Vec::new();
    for line in yaml.lines() {
        if ["filters:", "mixers:", "pipeline:"].contains(&line) {
            section = line;
        } else if section == "pipeline:"
            && let Some(row) = line.strip_prefix("  - ")
        {
            result.push(serde_json::from_str(row).unwrap());
        }
    }
    result
}

fn filter_delay(filters: &std::collections::BTreeMap<String, Value>, name: &str) -> Option<i64> {
    filters.get(name).map(|filter| {
        filter["parameters"]["delay"]
            .as_i64()
            .or_else(|| {
                filter["parameters"]["delay"]
                    .as_f64()
                    .map(|value| value as i64)
            })
            .unwrap()
    })
}

fn support_group_delay_for(yaml: &str, tag: &str) -> i64 {
    let filters = yaml_filters(yaml);
    let mixers = yaml_mixers(yaml);
    let pipeline = yaml_pipeline(yaml);
    let path_channel = pipeline
        .iter()
        .find(|step| {
            step.get("names").is_some_and(|names| {
                names
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|name| name == &format!("{tag}_fir") || name == &format!("{tag}_gain"))
            })
        })
        .unwrap()["channels"][0]
        .as_u64()
        .unwrap();
    let group_channel = mixers["mimo_groups"]["mapping"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|source| source["channel"].as_u64() == Some(path_channel))
        })
        .unwrap()["dest"]
        .as_u64()
        .unwrap();
    let names = pipeline
        .iter()
        .find(|step| {
            step.get("channels").is_some_and(|channels| {
                channels
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|channel| channel.as_u64() == Some(group_channel))
            }) && step.get("names").is_some_and(|names| {
                names
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|name| name.as_str().unwrap().starts_with("mimo_group"))
            })
        })
        .unwrap()["names"]
        .as_array()
        .unwrap();
    names
        .iter()
        .filter_map(|name| {
            let name = name.as_str().unwrap();
            name.ends_with("_delay")
                .then(|| filter_delay(&filters, name).unwrap())
        })
        .next()
        .unwrap_or(0)
}

fn config_wav<'a>(coeffs: &'a [(PathBuf, Vec<u8>)]) -> impl Fn(&str) -> Vec<u8> + 'a {
    move |name| {
        coeffs
            .iter()
            .find(|(path, _)| path.file_name().unwrap() == name)
            .unwrap_or_else(|| panic!("missing generated WAV {name}"))
            .1
            .clone()
    }
}

fn fixture_camilla_wav<'a>(fixture: &'a Fixture) -> impl Fn(&str) -> Vec<u8> + 'a {
    move |name| {
        let descriptor = fixture.outputs()["coeffs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| {
                Path::new(item["path"].as_str().unwrap())
                    .file_name()
                    .unwrap()
                    == name
            })
            .unwrap_or_else(|| panic!("missing fixture WAV {name}"));
        expected_blob(fixture, &descriptor["bytes"])
    }
}

fn mimo_fixture_wav(fixture: &Fixture, mimo: &MimoPaths, name: &str) -> Vec<u8> {
    if let Some(main) = chain(fixture)
        .mains
        .into_iter()
        .find(|main| name.ends_with(&format!("{}_fir.wav", main.role)))
    {
        return secs_camilla::wav_bytes(&main.fir, 48_000).unwrap();
    }
    let path = mimo
        .paths
        .iter()
        .find(|path| name.ends_with(&format!("mimo_{}_{}.wav", path.input, path.support)))
        .unwrap_or_else(|| panic!("missing MIMO fixture WAV {name}"));
    match &path.filter {
        MimoFilter::Fir { taps_48k } => secs_camilla::wav_bytes(taps_48k, 48_000).unwrap(),
        MimoFilter::FirLowRate { taps_low, fs_low } => {
            secs_camilla::wav_bytes(&secs_dsp::fir::lowrate_to_48k(taps_low, *fs_low), 48_000)
                .unwrap()
        }
        MimoFilter::Iir { .. } => panic!("IIR MIMO path has no WAV {name}"),
    }
}

#[test]
fn pyfmt_matches_oracle_edges() {
    let fixture = Fixture::load("camilla", "pyfmt");
    for (value, expected) in fixture.inputs()["values"]
        .as_array()
        .unwrap()
        .iter()
        .zip(fixture.outputs().as_array().unwrap())
    {
        let value = number(value);
        assert_eq!(repr_f64(value), expected["repr"].as_str().unwrap());
        assert_eq!(
            repr_f64(round_ndigits(value, 3)),
            expected["round3"].as_str().unwrap()
        );
        assert_eq!(
            repr_f64(round_ndigits(value, 4)),
            expected["round4"].as_str().unwrap()
        );
        assert_eq!(
            repr_f64(round_ndigits(value, 5)),
            expected["round5"].as_str().unwrap()
        );
        assert_eq!(format_g(value, true), expected["plus_g"].as_str().unwrap());
        assert_eq!(format_g(value, false), expected["g"].as_str().unwrap());
        assert_eq!(
            format_fixed(value, 1, false),
            expected["dot1"].as_str().unwrap()
        );
        assert_eq!(
            format_fixed(value, 3, false),
            expected["dot3"].as_str().unwrap()
        );
        assert_eq!(
            format_fixed(value, 2, true),
            expected["plus2"].as_str().unwrap()
        );
        assert_eq!(
            format_fixed(value, 3, true),
            expected["plus3"].as_str().unwrap()
        );
    }
}

#[test]
fn make_config_matches_oracle() {
    for fixture in Fixture::all("camilla", "direct_") {
        let temp = TempDir::new(&fixture.id.replace('/', "_"));
        let options = direct_options(&fixture);
        let config_dir = temp.0.join("where/configs");
        let chain = chain(&fixture);
        if let Some((_, field)) = EXPECTED_GRAPH_REFUSALS
            .iter()
            .find(|(expected, _)| *expected == fixture.id.as_str())
        {
            let error =
                make_config(&chain, &temp.0, &config_dir, "edge_", &options, None).unwrap_err();
            assert!(
                matches!(&error, CamillaError::Invalid(message) if message.contains(field)),
                "{}: {error}",
                fixture.id
            );
            continue;
        }
        let config = make_config(&chain, &temp.0, &config_dir, "edge_", &options, None).unwrap();
        let got_yaml = replace_folder(&config.yaml, &temp.0);
        let expected_yaml = fixture.outputs()["yaml"].as_str().unwrap();
        assert_yaml_transfer(
            &fixture.id,
            &got_yaml,
            expected_yaml,
            &config_wav(&config.coeffs),
            &fixture_camilla_wav(&fixture),
        );
        let expected = fixture.outputs()["coeffs"].as_array().unwrap();
        assert_eq!(config.coeffs.len(), expected.len());
        for ((path, bytes), expected) in config.coeffs.iter().zip(expected) {
            assert_eq!(
                path.strip_prefix(&temp.0)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                expected["path"]
            );
            assert_eq!(*bytes, expected_blob(&fixture, &expected["bytes"]));
        }
    }
}

#[test]
fn export_camilladsp_matches_oracle() {
    for fixture in Fixture::all("camilla", "").into_iter().filter(|fixture| {
        !fixture.id.contains("/direct_")
            && !fixture.id.ends_with("/pyfmt")
            && !fixture.id.ends_with("/write_name_nonascii")
    }) {
        let temp = TempDir::new(&fixture.id.replace('/', "_"));
        let labels = labels(&fixture);
        let paths = export(&chain(&fixture), &temp.0, &labels, None).unwrap();
        let got: Vec<_> = paths
            .iter()
            .map(|path| {
                path.strip_prefix(&temp.0)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        let expected: Vec<_> = fixture.outputs()["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(got, expected, "{}", fixture.id);
        let got_yaml = replace_folder(&fs::read_to_string(&paths[0]).unwrap(), &temp.0);
        let expected_yaml = fixture.outputs()["yaml"].as_str().unwrap();
        assert_yaml_transfer(
            &fixture.id,
            &got_yaml,
            expected_yaml,
            &|name| fs::read(temp.0.join("coeffs").join(name)).unwrap(),
            &fixture_camilla_wav(&fixture),
        );
        for expected in fixture.outputs()["coeffs"].as_array().unwrap() {
            let path = temp.0.join(expected["path"].as_str().unwrap());
            assert_eq!(
                fs::read(path).unwrap(),
                expected_blob(&fixture, &expected["bytes"]),
                "{}",
                fixture.id
            );
        }
        assert_eq!(
            fs::metadata(temp.0.join("in.raw")).unwrap().len(),
            fixture.outputs()["in_raw_bytes"].as_u64().unwrap()
        );
    }
}

fn wav_f32(path: &Path) -> (u32, Vec<f32>) {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 3);
    assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 32);
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let length = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 44 + length);
    let samples = bytes[44..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|value| f32::from_le_bytes(*value))
        .collect();
    (rate, samples)
}

#[test]
fn mimo_camilladsp_matches_four_oracles() {
    for fixture in Fixture::all("export_mimo", "") {
        let temp = TempDir::new(&fixture.id.replace('/', "_"));
        let mimo = mimo_paths(&fixture);
        let written = export(&chain(&fixture), &temp.0, &labels(&fixture), Some(&mimo)).unwrap();
        let got_yaml = replace_folder(&fs::read_to_string(&written[0]).unwrap(), &temp.0);
        let expected_yaml = fixture.outputs()["yaml"].as_str().unwrap();
        assert_yaml_transfer(
            &fixture.id,
            &got_yaml,
            expected_yaml,
            &|name| fs::read(temp.0.join("coeffs").join(name)).unwrap(),
            &|name| mimo_fixture_wav(&fixture, &mimo, name),
        );

        for expected in fixture.outputs()["wavs"].as_array().unwrap() {
            let path = temp.0.join(expected["path"].as_str().unwrap());
            let (rate, samples) = wav_f32(&path);
            assert_eq!(rate as u64, expected["sample_rate_hz"].as_u64().unwrap());
            assert_eq!(samples.len() as u64, expected["frames"].as_u64().unwrap());
            let relative = expected["path"].as_str().unwrap();
            let taps = mimo
                .paths
                .iter()
                .find_map(|mimo_path| {
                    if relative.ends_with(&format!(
                        "mimo_{}_{}.wav",
                        mimo_path.input, mimo_path.support
                    )) {
                        Some(match &mimo_path.filter {
                            MimoFilter::Fir { taps_48k } => taps_48k,
                            MimoFilter::Iir { .. } => unreachable!("MIMO WAV for IIR path"),
                            MimoFilter::FirLowRate { .. } => {
                                unreachable!("legacy golden fixtures store full-rate FIRs")
                            }
                        })
                    } else {
                        None
                    }
                })
                .expect("MIMO WAV path");
            assert_eq!(samples.len(), taps.len());
            for (index, (&actual, &expected)) in samples.iter().zip(taps).enumerate() {
                assert_eq!(
                    actual.to_bits(),
                    (expected as f32).to_bits(),
                    "{} {relative} frame {index}",
                    fixture.id
                );
            }
            for sample in expected["samples"].as_array().unwrap() {
                let index = sample[0].as_u64().unwrap() as usize;
                assert_eq!(
                    samples[index].to_bits(),
                    (number(&sample[1]) as f32).to_bits()
                );
            }
        }
    }
}

#[test]
fn output_rates_change_camilla_samplerate_delays_and_fir_wavs() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let chain = chain(&fixture);
    for rate in [44_100, 96_000] {
        let temp = TempDir::new(&format!("output_rate_{rate}"));
        let mut options = direct_options(&fixture);
        options.output_rate = rate;
        let config = make_config(&chain, &temp.0, &temp.0, "", &options, None).unwrap();
        assert!(config.yaml.contains(&format!("  samplerate: {rate}")));
        let filters = yaml_filters(&config.yaml);
        for main in &chain.mains {
            assert_eq!(
                filter_delay(&filters, &format!("main_{}_delay", main.role)),
                Some(secs_dsp::rate::delay_samples(main.delay_ms, rate))
            );
            let suffix = format!("{}_fir.wav", main.role);
            let bytes = &config
                .coeffs
                .iter()
                .find(|(path, _)| path.to_string_lossy().ends_with(&suffix))
                .unwrap()
                .1;
            assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), rate);
            assert_eq!(
                (bytes.len() - 44) / 4,
                secs_dsp::rate::taps_at(main.fir.len(), rate)
            );
        }
    }
}

#[test]
fn output_rates_resize_full_and_low_rate_mimo_firs() {
    let fixture = Fixture::all("export_mimo", "")
        .into_iter()
        .find(|fixture| {
            mimo_paths(fixture)
                .paths
                .iter()
                .any(|path| matches!(path.filter, MimoFilter::Fir { .. }))
        })
        .unwrap();
    let chain = chain(&fixture);
    let mut mimo = mimo_paths(&fixture);
    let regular = mimo
        .paths
        .iter()
        .find(|path| matches!(path.filter, MimoFilter::Fir { .. }))
        .unwrap()
        .clone();
    let temp = TempDir::new("mimo_output_rate");
    let options = Options {
        output_rate: 96_000,
        ..Options::default()
    };
    let config = make_config(&chain, &temp.0, &temp.0, "", &options, Some(&mimo)).unwrap();
    let suffix = format!("mimo_{}_{}.wav", regular.input, regular.support);
    let bytes = &config
        .coeffs
        .iter()
        .find(|(path, _)| path.to_string_lossy().ends_with(&suffix))
        .unwrap()
        .1;
    let MimoFilter::Fir { taps_48k } = &regular.filter else {
        unreachable!()
    };
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        96_000
    );
    assert_eq!(
        (bytes.len() - 44) / 4,
        secs_dsp::rate::taps_at(taps_48k.len(), 96_000)
    );

    let low = mimo
        .paths
        .iter_mut()
        .find(|path| path.input == regular.input && path.support == regular.support)
        .unwrap();
    low.filter = MimoFilter::FirLowRate {
        taps_low: vec![1.0, 0.5, 0.0, -0.25],
        fs_low: 12_000.0,
    };
    let options = Options {
        output_rate: 44_100,
        ..Options::default()
    };
    let config = make_config(&chain, &temp.0, &temp.0, "", &options, Some(&mimo)).unwrap();
    let bytes = &config
        .coeffs
        .iter()
        .find(|(path, _)| path.to_string_lossy().ends_with(&suffix))
        .unwrap()
        .1;
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        44_100
    );
    assert_eq!(
        (bytes.len() - 44) / 4,
        secs_dsp::rate::lowrate_to_rate(&[1.0, 0.5, 0.0, -0.25], 12_000.0, 44_100)
            .unwrap()
            .len()
    );
}

#[test]
fn empty_mimo_is_byte_identical_to_none() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("empty_mimo");
    let options = direct_options(&fixture);
    let empty = MimoPaths {
        fsiso: 150.0,
        paths: Vec::new(),
    };
    let none = make_config(&chain(&fixture), &temp.0, &temp.0, "", &options, None).unwrap();
    let some = make_config(
        &chain(&fixture),
        &temp.0,
        &temp.0,
        "",
        &options,
        Some(&empty),
    )
    .unwrap();
    assert_eq!(some, none);
}

// Upstream `calibration.export_camilladsp` adds ", max N per input" to the
// head note when the run capped supports; the oracle cases run uncapped.
#[test]
fn mimo_note_names_the_support_cap() {
    let fixture = Fixture::all("export_mimo", "")
        .into_iter()
        .next()
        .expect("export_mimo fixture");
    let mimo = mimo_paths(&fixture);
    let n = mimo.paths.len();
    for (cap, tail) in [(0, ")".to_owned()), (4, ", max 4 per input)".to_owned())] {
        let temp = TempDir::new(&format!("mimo_cap_{cap}"));
        let labels = labels_with_cap(&fixture, cap);
        let written = export(&chain(&fixture), &temp.0, &labels, Some(&mimo)).unwrap();
        let yaml = fs::read_to_string(&written[0]).unwrap();
        let fsiso = secs_camilla::pyfmt::format_g(mimo.fsiso, false);
        assert!(
            yaml.contains(&format!("support paths {n} (Fsiso {fsiso} Hz{tail}")),
            "cap {cap}"
        );
    }
}

/// Read the YAML this crate writes, and nothing else: comment and blank lines,
/// top-level `key:` sections and `key: <value>` entries, and indented
/// `key: <value>` entries and `- <value>` items under a section, each value one
/// JSON flow value (which YAML reads the same). Any other line fails. Returns
/// the comment lines before the first key and the top-level keys.
fn read_camilla_yaml(yaml: &str) -> (Vec<&str>, Vec<&str>) {
    let key = |key: &str| {
        !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    let value = |number: usize, text: &str| {
        serde_json::from_str::<Value>(text)
            .unwrap_or_else(|error| panic!("line {number}: {error}: {text:?}"));
    };
    let mut header = Vec::new();
    let mut keys = Vec::new();
    let mut section = false;
    for (index, line) in yaml.lines().enumerate() {
        let number = index + 1;
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if keys.is_empty() {
                header.push(line);
            }
        } else if let Some(item) = line.strip_prefix("  - ") {
            assert!(section, "line {number}: an item outside a section");
            value(number, item);
        } else if let Some(entry) = line.strip_prefix("  ") {
            let (name, text) = entry
                .split_once(": ")
                .unwrap_or_else(|| panic!("line {number}: not YAML: {line:?}"));
            assert!(section && key(name), "line {number}: {line:?}");
            value(number, text);
        } else if let Some(name) = line.strip_suffix(':') {
            assert!(key(name), "line {number}: {line:?}");
            section = true;
            keys.push(name);
        } else {
            let (name, text) = line
                .split_once(": ")
                .unwrap_or_else(|| panic!("line {number}: not YAML: {line:?}"));
            assert!(key(name), "line {number}: {line:?}");
            value(number, text);
            section = false;
            keys.push(name);
        }
    }
    (header, keys)
}

// ADR 0024: the extra correction bands join the head note on its one ASCII
// comment line, so the configuration still parses as YAML.
#[test]
fn extra_rc_bands_stay_on_the_note_comment_line() {
    let fixture = Fixture::all("camilla", "")
        .into_iter()
        .find(|fixture| {
            !fixture.id.contains("/direct_")
                && !fixture.id.ends_with("/pyfmt")
                && !fixture.id.ends_with("/write_name_nonascii")
        })
        .expect("camilla export fixture");
    let values = &fixture.inputs()["labels"];
    let mut labels = labels(&fixture);
    labels.note = note::camilla_note_with_bands(
        serde_json::from_value(values["mode"].clone()).unwrap(),
        number(&values["latency_ms"]),
        number(&values["rc_hi_hz"]),
        &[
            RcBand {
                lo_hz: 30.0,
                hi_hz: 60.0,
            },
            RcBand {
                lo_hz: 15_000.0,
                hi_hz: 20_000.0,
            },
        ],
        None,
    );
    let temp = TempDir::new("rc_bands_note");
    let written = export(&chain(&fixture), &temp.0, &labels, None).unwrap();
    let yaml = fs::read_to_string(&written[0]).unwrap();
    let (header, keys) = read_camilla_yaml(&yaml);
    assert_eq!(
        keys,
        [
            "title",
            "description",
            "devices",
            "filters",
            "mixers",
            "pipeline"
        ]
    );
    let notes: Vec<_> = header
        .iter()
        .filter(|line| line.contains("RC extra bands"))
        .collect();
    assert_eq!(notes.len(), 1, "{header:#?}");
    assert!(
        notes[0].starts_with("# mode ")
            && notes[0].ends_with("; no MIMO; RC extra bands 30-60 Hz, 15000-20000 Hz"),
        "{}",
        notes[0]
    );
}

#[test]
fn mimo_yaml_preserves_delay_filter_order_and_fir_shape() {
    for fixture in Fixture::all("export_mimo", "") {
        let temp = TempDir::new(&format!("mimo_shape_{}", fixture.id.replace('/', "_")));
        let mimo = mimo_paths(&fixture);
        let config = make_config(
            &chain(&fixture),
            &temp.0,
            &temp.0.join("configs"),
            "secs_",
            &Options::default(),
            Some(&mimo),
        )
        .unwrap();
        let filters = yaml_filters(&config.yaml);
        for path in &mimo.paths {
            let tag = format!("mimo_{}_{}", path.input, path.support);
            let extra = match &path.filter {
                MimoFilter::Iir { delay_ms, .. } => *delay_ms,
                _ => 0.0,
            };
            let expected = secs_camilla::round_ties_even_i64((path.delay_ms + extra) * 48.0);
            let residual = filter_delay(&filters, &format!("{tag}_delay")).unwrap_or(0);
            let group_delay = support_group_delay_for(&config.yaml, &tag);
            assert_eq!(group_delay + residual, expected, "{} {tag}", fixture.id);
            match &path.filter {
                MimoFilter::Iir { .. } => {
                    assert!(!filters.contains_key(&format!("{tag}_hp")));
                    assert!(!filters.contains_key(&format!("{tag}_lp")));
                }
                MimoFilter::FirLowRate { .. } => {
                    unreachable!("legacy golden fixtures store full-rate FIRs")
                }
                MimoFilter::Fir { taps_48k } => {
                    assert_eq!(taps_48k.len(), 8000);
                    assert!(
                        !filters
                            .keys()
                            .any(|name| name.starts_with(&format!("{tag}_peq")))
                    );
                    assert!(filters.contains_key(&format!("{tag}_fir")));
                    assert!(!filters.contains_key(&format!("{tag}_hp")));
                }
            }
        }
        for sub in &chain(&fixture).subs {
            for name in [
                format!("sub_{}_fixed_hp", sub.role),
                format!("sub_{}_fixed_lp", sub.role),
            ] {
                if filters.contains_key(&name) {
                    assert_eq!(config.yaml.matches(&format!("\"{name}\"")).count(), 1);
                }
            }
            for index in 0..sub.peq.len() {
                let name = format!("sub_{}_fixed_peq{index}", sub.role);
                assert_eq!(config.yaml.matches(&format!("\"{name}\"")).count(), 1);
            }
        }
    }
}

#[test]
fn mimo_delay_is_filter_plus_support_alignment_plus_main_extra() {
    let fixture = Fixture::load("export_mimo", "room_dba_iir");
    let mut chain = chain(&fixture);
    chain.main_extra_ms = 1.7;
    let align_sw1 = number(&fixture.inputs()["align_delay_ms"]["SW1"]);
    let mut path = mimo_paths(&fixture)
        .paths
        .into_iter()
        .find(|path| path.input == "L" && path.support == "SW1")
        .unwrap();
    path.delay_ms = align_sw1 + chain.main_extra_ms;
    path.filter = MimoFilter::Iir {
        gain_db: -6.0,
        delay_ms: 3.0,
        polarity: 1,
        peq: Vec::new(),
        allpass: Vec::new(),
    };
    let mimo = MimoPaths {
        fsiso: 120.0,
        paths: vec![path],
    };
    let temp = TempDir::new("mimo_delay_formula");
    let config = make_config(
        &chain,
        &temp.0,
        &temp.0.join("configs"),
        "secs_",
        &Options::default(),
        Some(&mimo),
    )
    .unwrap();
    let expected =
        secs_camilla::round_ties_even_i64((3.0 + align_sw1 + chain.main_extra_ms) * 48.0);
    let filters = yaml_filters(&config.yaml);
    let residual = filter_delay(&filters, "mimo_L_SW1_delay").unwrap_or(0);
    assert_eq!(
        support_group_delay_for(&config.yaml, "mimo_L_SW1") + residual,
        expected
    );
}

#[test]
fn write_config_sanitizes_nonascii_name_like_oracle() {
    let fixture = Fixture::load("camilla", "write_name_nonascii");
    let temp = TempDir::new("nonascii_name");
    let options = Options {
        note: fixture.inputs()["options"]["note"].as_str().unwrap().into(),
        ..Options::default()
    };
    let paths = write_config(
        &chain(&fixture),
        &temp.0,
        fixture.inputs()["name"].as_str().unwrap(),
        &options,
        None,
    )
    .unwrap();
    let got: Vec<_> = paths
        .iter()
        .map(|path| {
            path.strip_prefix(&temp.0)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let expected: Vec<_> = fixture.outputs()["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got, expected);
    let got_yaml = replace_folder(&fs::read_to_string(&paths[0]).unwrap(), &temp.0);
    let expected_yaml = fixture.outputs()["yaml"].as_str().unwrap();
    assert_yaml_transfer(
        &fixture.id,
        &got_yaml,
        expected_yaml,
        &|name| fs::read(temp.0.join("coeffs").join(name)).unwrap(),
        &fixture_camilla_wav(&fixture),
    );
    for expected in fixture.outputs()["coeffs"].as_array().unwrap() {
        assert_eq!(
            fs::read(temp.0.join(expected["path"].as_str().unwrap())).unwrap(),
            expected_blob(&fixture, &expected["bytes"])
        );
    }
}

#[test]
fn prepared_config_installs_the_bytes_write_config_writes() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let chain = chain(&fixture);
    let prepared_folder = TempDir::new("prepared_config");
    let direct_folder = TempDir::new("direct_config");
    let mut options = direct_options(&fixture);
    options.output_rate = 96_000;
    options.bypass = true;

    let prepared = prepare_config(&chain, &prepared_folder.0, "prepared", &options, None).unwrap();
    let prepared_paths =
        install_prepared(&prepared_folder.0, prepared, &|_, _| Ok(()), &|_, _| Ok(())).unwrap();
    let direct_paths = write_config(&chain, &direct_folder.0, "prepared", &options, None).unwrap();

    assert_eq!(prepared_paths.files.len(), direct_paths.len());
    assert!(prepared_paths.leftover_backup.is_none());
    assert_eq!(
        snapshot_files(&prepared_folder.0),
        snapshot_files(&direct_folder.0)
    );
}

#[test]
fn write_config_replaces_existing_files_without_leaving_temporary_files() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("replace_existing");
    let first = write_config(
        &chain(&fixture),
        &temp.0,
        "replace",
        &Options::default(),
        None,
    )
    .unwrap();
    fs::write(&first[0], b"old").unwrap();

    let second = write_config(
        &chain(&fixture),
        &temp.0,
        "replace",
        &Options::default(),
        None,
    )
    .unwrap();

    assert_eq!(first, second);
    assert_ne!(fs::read(&second[0]).unwrap(), b"old");
    assert!(
        fs::read_dir(second[0].parent().unwrap())
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp"))
    );
}

#[test]
fn failed_reexport_keeps_the_previous_camilla_bundle_td22() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("failed_reexport");
    let chain = chain(&fixture);
    write_config(&chain, &temp.0, "replace", &Options::default(), None).unwrap();
    let config = temp.0.join("configs/replace.yml");
    let before = fs::read(&config).unwrap();

    let mut changed = chain.clone();
    changed.mains[0].fir[0] += 0.5;
    let error = write_config_observed(
        &changed,
        &temp.0,
        "replace",
        &Options::default(),
        None,
        &|index, _| {
            if index == 1 {
                Err(std::io::Error::other("injected second-file failure"))
            } else {
                Ok(())
            }
        },
        &|_, _| Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("injected second-file failure"));
    assert_eq!(fs::read(config).unwrap(), before);
    let stage_prefix = format!(".{}.stage-", temp.0.file_name().unwrap().to_string_lossy());
    assert!(
        fs::read_dir(temp.0.parent().unwrap())
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(&stage_prefix))
    );
}

#[test]
fn option_note_newline_writes_nothing_td224() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("note_newline");
    let options = Options {
        note: "a\nb".into(),
        ..Options::default()
    };
    let error = write_config(&chain(&fixture), &temp.0, "bad", &options, None).unwrap_err();
    assert!(matches!(&error, CamillaError::Invalid(_)), "{error}");
    assert!(error.to_string().contains("options.note"), "{error}");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn sub_mode_newline_writes_nothing_td224() {
    let fixture = Fixture::load("camilla", "direct_lfe_none");
    let temp = TempDir::new("sub_mode_newline");
    let mut bad = chain(&fixture);
    let role = bad.subs[0].role.clone();
    bad.subs[0].mode = "fixed\r".into();
    let error = write_config(&bad, &temp.0, "bad", &Options::default(), None).unwrap_err();
    assert!(matches!(&error, CamillaError::Invalid(_)), "{error}");
    assert!(
        error.to_string().contains(&format!("sub.{role}.mode")),
        "{error}"
    );
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn invalid_values_write_nothing() {
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("errors");
    let mut bad = chain(&fixture);
    bad.mains[0].gain_db = f64::NAN;
    assert!(matches!(
        write_config(&bad, &temp.0, "bad", &Options::default(), None),
        Err(CamillaError::NonFinite(_))
    ));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);

    let mut bad = chain(&fixture);
    bad.mains[0].role = "왼쪽".into();
    assert!(matches!(
        write_config(&bad, &temp.0, "bad", &Options::default(), None),
        Err(CamillaError::NonAscii(_))
    ));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);

    let mut bad = chain(&fixture);
    bad.mains[0].role = "../x".into();
    assert!(matches!(
        write_config(&bad, &temp.0, "bad", &Options::default(), None),
        Err(CamillaError::Invalid(_))
    ));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
    assert!(!temp.0.parent().unwrap().join("x_fir.wav").exists());

    let options = Options {
        mode: "bad\nmode".into(),
        ..Options::default()
    };
    assert!(matches!(
        write_config(&chain(&fixture), &temp.0, "bad", &options, None),
        Err(CamillaError::Invalid(_))
    ));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);

    assert!(matches!(
        write_config(&chain(&fixture), &temp.0, "..", &Options::default(), None,),
        Err(CamillaError::Invalid(_))
    ));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn fir_taps_that_overflow_f32_write_nothing_td45() {
    // 1e100 is a finite f64 but becomes infinity in the f32 WAV.
    let fixture = Fixture::load("camilla", "direct_no_subs");
    let temp = TempDir::new("f32_overflow");
    let mut bad = chain(&fixture);
    bad.mains[0].fir = vec![1.0, 1e100];
    let error = write_config(&bad, &temp.0, "bad", &Options::default(), None).unwrap_err();
    assert!(matches!(error, CamillaError::NonFinite(_)), "{error}");
    assert!(error.to_string().contains("main.L.fir[1]"), "{error}");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);

    // A low-rate FIR is checked after its expansion to 48 kHz.
    let fixture = Fixture::load("export_mimo", "room_dba_iir");
    let mut path = mimo_paths(&fixture)
        .paths
        .into_iter()
        .find(|path| path.input == "L" && path.support == "SW1")
        .unwrap();
    path.filter = MimoFilter::FirLowRate {
        taps_low: vec![1e100, 0.5, 0.25, 0.125],
        fs_low: 1000.0,
    };
    let mimo = MimoPaths {
        fsiso: 120.0,
        paths: vec![path],
    };
    let error = write_config(
        &chain(&fixture),
        &temp.0,
        "bad",
        &Options::default(),
        Some(&mimo),
    )
    .unwrap_err();
    assert!(matches!(error, CamillaError::NonFinite(_)), "{error}");
    assert!(error.to_string().contains("mimo.paths[0]"), "{error}");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn duplicate_or_reserved_roles_write_nothing_td46() {
    let temp = TempDir::new("duplicate_roles");
    let reject = |chain: &SignalChain, role: &str| {
        let error = write_config(chain, &temp.0, "bad", &Options::default(), None).unwrap_err();
        assert!(matches!(error, CamillaError::Invalid(_)), "{error}");
        assert!(
            error
                .to_string()
                .contains(&format!("duplicate or reserved role {role:?}")),
            "{error}"
        );
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
    };

    let fixture = Fixture::load("camilla", "direct_no_subs");
    let mut two_mains = chain(&fixture);
    two_mains.mains.push(two_mains.mains[0].clone());
    reject(&two_mains, "L");
    let mut reserved = chain(&fixture);
    reserved.mains[0].role = "LFE".into();
    reject(&reserved, "LFE");

    let fixture = Fixture::load("export_mimo", "room_dba_iir");
    let mut sub_as_main = chain(&fixture);
    sub_as_main.subs[0].role = sub_as_main.mains[0].role.clone();
    let role = sub_as_main.mains[0].role.clone();
    reject(&sub_as_main, &role);
    let mut two_subs = chain(&fixture);
    two_subs.subs.push(two_subs.subs[0].clone());
    let role = two_subs.subs[0].role.clone();
    reject(&two_subs, &role);
    let mut reserved_sub = chain(&fixture);
    reserved_sub.subs[0].role = "LFE".into();
    reject(&reserved_sub, "LFE");
}

#[test]
fn negative_delays_write_nothing_td94() {
    // Negative means a negative whole 48 kHz sample after half-to-even
    // rounding; the oracles' -0.0005-sample noise and exactly -0.5 samples are 0.
    assert!(!secs_camilla::is_negative_delay(
        -0.000_010_416_666_666_666_666
    ));
    assert!(!secs_camilla::is_negative_delay(-0.5 / 48.0));
    assert!(secs_camilla::is_negative_delay(-0.51 / 48.0));
    assert!(secs_camilla::is_negative_delay(-1.0));
    let temp = TempDir::new("negative_delay");
    let reject = |chain: &SignalChain, mimo: Option<&MimoPaths>, name: &str| {
        let error = write_config(chain, &temp.0, "bad", &Options::default(), mimo).unwrap_err();
        assert!(matches!(error, CamillaError::Invalid(_)), "{error}");
        assert!(error.to_string().contains(name), "{error}");
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
    };

    let fixture = Fixture::load("export_mimo", "room_dba_iir");
    let mut main = chain(&fixture);
    main.mains[0].delay_ms = -1.0;
    let role = main.mains[0].role.clone();
    reject(&main, None, &format!("main.{role}.delay_ms"));
    let mut sub = chain(&fixture);
    sub.subs[0].delay_ms = -1.0;
    let role = sub.subs[0].role.clone();
    reject(&sub, None, &format!("sub.{role}.delay_ms"));

    let mut mimo = mimo_paths(&fixture);
    mimo.paths.truncate(1);
    mimo.paths[0].delay_ms = -1.0;
    reject(&chain(&fixture), Some(&mimo), "mimo.paths[0].delay_ms");
    let mut mimo = mimo_paths(&fixture);
    mimo.paths.truncate(1);
    mimo.paths[0].filter = MimoFilter::Iir {
        gain_db: -6.0,
        delay_ms: -1.0,
        polarity: 1,
        peq: Vec::new(),
        allpass: Vec::new(),
    };
    reject(
        &chain(&fixture),
        Some(&mimo),
        "mimo.paths[0].filter_delay_ms",
    );
}

#[test]
fn input_hp_camilla_is_one_all_input_step_before_mimo_fork() {
    let fixture = Fixture::load("export_mimo", "room_dba_fir");
    let mut chain = chain(&fixture);
    let mimo = mimo_paths(&fixture);
    let temp = TempDir::new("input_hp");
    for paths in [None, Some(&mimo)] {
        for lfe_gain_db in [None, Some(10.0)] {
            let options = Options {
                lfe_gain_db,
                ..Options::default()
            };
            chain.input_hp_hz = None;
            let off = make_config(&chain, &temp.0, &temp.0, "", &options, paths).unwrap();
            assert!(!yaml_filters(&off.yaml).contains_key("input_hp"));
            chain.input_hp_hz = Some(27.0);
            let on = make_config(&chain, &temp.0, &temp.0, "", &options, paths).unwrap();
            let filters = yaml_filters(&on.yaml);
            assert_eq!(
                filters
                    .keys()
                    .filter(|name| name.as_str() == "input_hp")
                    .count(),
                1
            );
            assert_eq!(
                filters["input_hp"],
                serde_json::json!({"type": "BiquadCombo", "parameters": {"type": "ButterworthHighpass", "freq": 27.0, "order": 8}})
            );
            let pipeline = yaml_pipeline(&on.yaml);
            let indices: Vec<_> = pipeline
                .iter()
                .enumerate()
                .filter(|(_, step)| step["names"] == serde_json::json!(["input_hp"]))
                .map(|(i, _)| i)
                .collect();
            assert_eq!(indices.len(), 1);
            let index = indices[0];
            assert_eq!(pipeline[index - 1]["name"], "route_in");
            let n =
                chain.mains.len() + usize::from(lfe_gain_db.is_some() && !chain.subs.is_empty());
            assert_eq!(
                pipeline[index]["channels"],
                serde_json::json!((0..n).collect::<Vec<_>>())
            );
            if paths.is_some() {
                assert_eq!(pipeline[index + 1]["name"], "mimo_fork");
            }
            assert_eq!(on.coeffs, off.coeffs);
        }
    }
}
