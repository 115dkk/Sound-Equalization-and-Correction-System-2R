//! FIR materialization and WAV emission shared by export writers.

use crate::files::wav_bytes;
use crate::{FilterPlan, GraphError};

/// Materializes every FIR in plan order and returns its prefixed WAV filename
/// with complete IEEE-float WAV bytes at `rate`.
///
/// Non-empty work is reported as `export.prepare` through the compute context.
pub fn fir_files(
    plan: &FilterPlan,
    prefix: &str,
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<Vec<(String, Vec<u8>)>, GraphError> {
    let firs = plan.firs();
    let total = u64::try_from(firs.len()).expect("the resident FIR list length fits in u64");
    let progress = (total != 0).then(|| ctx.stage(secs_types::rules::stage::EXPORT_PREPARE, total));
    firs.into_iter()
        .enumerate()
        .map(|(index, (stem, taps))| {
            let materialized = taps
                .materialize_at(rate)
                .map_err(|error| with_stem(stem, error))?;
            let bytes = wav_bytes(&materialized, rate).map_err(|error| with_stem(stem, error))?;
            if let Some(progress) = &progress {
                progress.set(u64::try_from(index + 1).expect("the FIR index fits in u64"));
            }
            Ok((format!("{prefix}{stem}.wav"), bytes))
        })
        .collect()
}

fn with_stem(stem: &str, error: GraphError) -> GraphError {
    match error {
        GraphError::NonAscii(detail) => GraphError::NonAscii(format!("{stem}: {detail}")),
        GraphError::NonFinite(detail) => GraphError::NonFinite(format!("{stem}: {detail}")),
        GraphError::AboveNyquist { .. } => error,
        GraphError::Invalid(detail) => GraphError::Invalid(format!("{stem}: {detail}")),
    }
}
