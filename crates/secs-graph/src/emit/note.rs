//! The mode name and the ASCII header note that the CamillaDSP and Equalizer
//! APO exports write, built here once for the service and the tests (audit
//! #92 C2). Upstream builds them in `calibration.py` (`export_camilladsp`,
//! `_filter_plan`, `export_eqapo`).

use secs_types::calibration::{Mode, RcBand, RcHiBasis, mode_tag};
use secs_types::chain::MimoPaths;
use secs_types::notes::Note;

use super::pyfmt::{format_fixed, format_g};

/// The `<name>` in `secs_<name>`: the mode tag, with the ultra-mode budget
/// appended (`ultra200`).
pub fn mode_name(mode: Mode, ultra_ms: f64) -> String {
    let tag = mode_tag(mode);
    if mode == Mode::Ultra {
        format!("{tag}{}", format_g(ultra_ms, false))
    } else {
        tag.into()
    }
}

/// What a header note says about the MIMO support paths an export carries.
#[derive(Debug, Clone, PartialEq)]
pub struct MimoNote {
    /// `FIR` when any path is a FIR, otherwise `IIR`.
    pub fir: bool,
    /// Number of support paths.
    pub paths: usize,
    /// Support crossover frequency.
    pub fsiso: f64,
    /// Per-input support cap the run used, 0 for none (upstream
    /// `MimoRun.max_supports`).
    pub max_supports: usize,
}

impl MimoNote {
    /// The note for these paths; `None` when there are none, which the notes
    /// write as `no MIMO`.
    pub fn for_paths(paths: &MimoPaths, max_supports: usize) -> Option<Self> {
        (!paths.paths.is_empty()).then(|| Self {
            fir: paths.paths.iter().any(|path| path.filter.is_fir()),
            paths: paths.paths.len(),
            fsiso: paths.fsiso,
            max_supports,
        })
    }

    fn text(&self, with_cap: bool) -> String {
        let kind = if self.fir { "FIR" } else { "IIR" };
        let cap = if with_cap && self.max_supports != 0 {
            format!(", max {} per input", self.max_supports)
        } else {
            String::new()
        };
        format!(
            "MIMO {kind} support paths {} (Fsiso {} Hz{cap})",
            self.paths,
            format_g(self.fsiso, false)
        )
    }
}

/// CamillaDSP's note names the plain mode tag and the per-input support cap.
pub fn camilla_note(
    mode: Mode,
    latency_ms: f64,
    rc_hi_hz: f64,
    rc_bands: &[RcBand],
    mimo: Option<&MimoNote>,
) -> String {
    camilla_note_with_evidence(mode, latency_ms, rc_hi_hz, rc_bands, mimo, &[])
}

/// As [`camilla_note`], with the actual RC basis and multiplier from the run.
/// An old cache without a limit note keeps the original header.
pub fn camilla_note_with_evidence(
    mode: Mode,
    latency_ms: f64,
    rc_hi_hz: f64,
    rc_bands: &[RcBand],
    mimo: Option<&MimoNote>,
    notes: &[Note],
) -> String {
    note(
        mode_tag(mode),
        latency_ms,
        rc_hi_hz,
        rc_bands,
        mimo.map(|mimo| mimo.text(true)),
        notes.iter().find_map(rc_evidence),
    )
}

// Only a measured Schroeder limit uses the transition multiplier (ADR 0021).
fn rc_evidence(note: &Note) -> Option<String> {
    let Note::RcLimit {
        auto,
        basis,
        factor,
        schroeder_hz,
        band_hz,
        positions,
        ..
    } = *note
    else {
        return None;
    };
    if !auto {
        return Some("manual".into());
    }
    if basis == RcHiBasis::Agreement {
        return Some(positions.map_or_else(
            || "position agreement".into(),
            |n| format!("agreement across {n} positions"),
        ));
    }
    let (source, value) = match (basis, schroeder_hz, band_hz) {
        (RcHiBasis::Lenient, strict, Some(band)) if strict.is_none_or(|s| band >= s) => {
            ("lenient Schroeder, band", band)
        }
        (RcHiBasis::Lenient, Some(strict), _) => ("lenient Schroeder, strict", strict),
        (_, Some(strict), _) => ("strict Schroeder", strict),
        _ => return Some("default".into()),
    };
    Some(format!(
        "{source} {} Hz x {factor}",
        format_fixed(value, 0, false)
    ))
}

/// Equalizer APO's note names the mode name (with the ultra budget) and no
/// support cap.
pub fn eqapo_note(
    mode_name: &str,
    latency_ms: f64,
    rc_hi_hz: f64,
    rc_bands: &[RcBand],
    mimo: Option<&MimoNote>,
) -> String {
    note(
        mode_name,
        latency_ms,
        rc_hi_hz,
        rc_bands,
        mimo.map(|mimo| mimo.text(false)),
        None,
    )
}

/// Both writers print the note as one `# ` comment line and drop what is not
/// ASCII, so the extra bands (ADR 0024) join the same line in ASCII.
fn note(
    mode: &str,
    latency_ms: f64,
    rc_hi_hz: f64,
    rc_bands: &[RcBand],
    mimo: Option<String>,
    evidence: Option<String>,
) -> String {
    let mut text = format!(
        "mode {mode}, total latency {} ms, RC upper {} Hz",
        format_fixed(latency_ms, 1, false),
        format_fixed(rc_hi_hz, 0, false),
    );
    if let Some(reason) = evidence {
        text.push_str(" (");
        text.push_str(&reason);
        text.push(')');
    }
    text.push_str("; ");
    text.push_str(mimo.as_deref().unwrap_or("no MIMO"));
    if !rc_bands.is_empty() {
        text.push_str("; RC extra bands ");
        text.push_str(
            &rc_bands
                .iter()
                .map(|band| {
                    format!(
                        "{}-{} Hz",
                        format_fixed(band.lo_hz, 0, false),
                        format_fixed(band.hi_hz, 0, false)
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camilla_rc_evidence_names_only_the_basis_and_factor_used() {
        let reason = |auto, basis, schroeder_hz, band_hz| {
            rc_evidence(&Note::RcLimit {
                hz: 630.,
                auto,
                schroeder_hz,
                basis,
                factor: 2,
                band_hz,
                band_t60_s: None,
                positions: (basis == RcHiBasis::Agreement).then_some(3),
            })
            .unwrap()
        };
        assert_eq!(
            reason(true, RcHiBasis::Lenient, Some(200.), Some(315.)),
            "lenient Schroeder, band 315 Hz x 2"
        );
        assert_eq!(
            reason(true, RcHiBasis::Lenient, Some(315.), Some(250.)),
            "lenient Schroeder, strict 315 Hz x 2"
        );
        assert_eq!(
            reason(true, RcHiBasis::Agreement, Some(200.), None),
            "agreement across 3 positions"
        );
        assert_eq!(reason(true, RcHiBasis::Strict, None, None), "default");
        assert_eq!(reason(false, RcHiBasis::Strict, None, None), "manual");
    }

    #[test]
    fn extra_rc_bands_join_the_note_line_in_ascii_only_when_present() {
        let baseline = camilla_note(Mode::Mixed, 10.0, 300.0, &[], None);
        assert_eq!(
            baseline,
            "mode mixed, total latency 10.0 ms, RC upper 300 Hz; no MIMO"
        );
        assert_eq!(
            camilla_note(
                Mode::Mixed,
                10.0,
                300.0,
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
                None,
            ),
            format!("{baseline}; RC extra bands 1000-2000 Hz, 15000-20000 Hz")
        );
        assert_eq!(
            eqapo_note(
                "ultra200",
                10.0,
                300.0,
                &[RcBand {
                    lo_hz: 30.0,
                    hi_hz: 60.0,
                }],
                None,
            ),
            "mode ultra200, total latency 10.0 ms, RC upper 300 Hz; no MIMO; RC extra bands 30-60 Hz"
        );
    }
}
