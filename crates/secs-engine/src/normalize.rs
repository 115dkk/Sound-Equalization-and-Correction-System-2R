//! Calculation-only sample-rate normalization. Stored measurements stay intact.

use secs_compute::Context;
use secs_dsp::resample::{IrResamplePlan, MAX_RESAMPLE_RATE, MIN_RESAMPLE_RATE};
use secs_types::calibration::SampleRatePolicy;

use crate::{EngineError, MeasurementSet, Samples, grid::SR};

/// Convert non-48 kHz IRs only when explicitly selected.
///
/// Same-rate and reject paths keep the original sample Arcs and t0 bits. The
/// transient reservation covers all new sample buffers, the largest Vec-to-Arc
/// transfer and the largest kernel. It ends on return; the caller retains the
/// result under the same input-memory rules as other engine measurements.
pub fn normalize_measurements(
    irs: &MeasurementSet,
    policy: SampleRatePolicy,
    ctx: &Context,
) -> Result<MeasurementSet, EngineError> {
    ctx.cancel().check()?;
    if policy == SampleRatePolicy::Reject {
        return Ok(irs.clone());
    }
    let mut output_bytes = 0_u64;
    let mut largest_output = 0_u64;
    let mut largest_kernel = 0_u64;
    let mut work = Vec::new();
    for (position_index, (position, roles)) in irs.positions.iter().enumerate() {
        for (role_index, (role, measurement)) in roles.iter().enumerate() {
            ctx.cancel().check()?;
            if measurement.sample_rate == SR {
                continue;
            }
            if !(MIN_RESAMPLE_RATE..=MAX_RESAMPLE_RATE).contains(&measurement.sample_rate) {
                return Err(EngineError::UnsupportedResamplingRate {
                    position: *position,
                    role: role.clone(),
                    actual_hz: measurement.sample_rate,
                });
            }
            if measurement.samples.is_empty() || !measurement.t0.is_finite() {
                return Err(EngineError::InvalidMeasurement {
                    position: *position,
                    role: role.clone(),
                });
            }
            let mut silent = true;
            for n in 0..measurement.samples.len() {
                if n % 4096 == 0 {
                    ctx.cancel().check()?;
                }
                silent &= measurement.samples.at(n) == 0.0;
                if !measurement.samples.at(n).is_finite() {
                    return Err(EngineError::InvalidMeasurement {
                        position: *position,
                        role: role.clone(),
                    });
                }
            }
            if silent {
                return Err(EngineError::InvalidMeasurement {
                    position: *position,
                    role: role.clone(),
                });
            }
            let plan = IrResamplePlan::new(measurement.samples.len(), measurement.sample_rate, SR)?;
            let bytes = (plan.output_len() * size_of::<f64>()) as u64;
            output_bytes = output_bytes.checked_add(bytes).ok_or_else(|| {
                EngineError::Input("IR resampling memory estimate overflow".into())
            })?;
            largest_output = largest_output.max(bytes);
            largest_kernel = largest_kernel.max(plan.kernel_bytes() as u64);
            work.push((position_index, role_index, plan));
        }
    }
    if output_bytes == 0 {
        return Ok(irs.clone());
    }
    let bytes = output_bytes
        .checked_add(largest_output)
        .and_then(|n| n.checked_add(largest_kernel))
        .ok_or_else(|| EngineError::Input("IR resampling memory estimate overflow".into()))?;
    let _permit = ctx
        .budget()
        .acquire(bytes, ctx.cancel())
        .map_err(crate::memory::memory_error)?;
    let progress = ctx.stage(secs_types::rules::stage::ENGINE_RESAMPLE, work.len() as u64);
    let mut normalized = irs.clone();
    for (position, role, plan) in work {
        ctx.cancel().check()?;
        let measurement = &mut normalized.positions[position].1[role].1;
        let samples = plan.process(
            |n| measurement.samples.at(n),
            || ctx.cancel().check().map_err(EngineError::from),
        )?;
        measurement.t0 -= plan.leading_output_samples() as f64 / f64::from(SR);
        measurement.sample_rate = SR;
        measurement.samples = Samples::F64(samples.into());
        progress.advance(1);
    }
    Ok(normalized)
}
