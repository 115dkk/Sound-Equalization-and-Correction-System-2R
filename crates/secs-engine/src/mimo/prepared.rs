//! Request-local long spectra and alignment, shared by design, fitting and output.

use secs_compute::{Context, MemoryPermit};

use crate::{
    Design, EngineConfig, EngineError, MeasurementSet, Spectra, measurement, setup::Setup,
};

pub(crate) struct Prepared<'ctx> {
    pub spectra: Spectra,
    /// The design's positions at which every main has a response; MIMO designs,
    /// guards and reports on these alone, so all its inputs share one list.
    pub positions: Vec<u32>,
    /// The first position left out of `positions`, and a channel it lacks.
    pub gap: Option<(u32, String)>,
    pub align_delay_ms: Vec<(String, f64)>,
    /// Bytes of the job budget this preparation holds while it lives; later
    /// stages reserve out of what remains.
    pub reserved: u64,
    _permit: Option<MemoryPermit<'ctx>>,
}

fn usable_positions(design: &Design, spectra: &Spectra) -> (Vec<u32>, Option<(u32, String)>) {
    let mut usable = Vec::new();
    let mut gap = None;
    for &position in &design.spectra.positions {
        match crate::chain::design_gap(design, |role| spectra.get(position, role).is_some()) {
            None => usable.push(position),
            Some(role) => {
                gap.get_or_insert_with(|| (position, role.to_owned()));
            }
        }
    }
    (usable, gap)
}

impl<'ctx> Prepared<'ctx> {
    /// `(peak, held)` bytes of the request-local spectra (TD-24). The design
    /// owns its 500 ms preparation; this request allocates only the 2 s set
    /// and build scratch, then holds the 2 s set until it is dropped. Keep
    /// the existing conservative peak (both windows) and admission threshold.
    pub(crate) fn bytes(measurements: &MeasurementSet, config: &EngineConfig) -> (u64, u64) {
        Self::bytes_with_filters(
            measurements,
            Setup::new(config).sub_filters.len().max(config.subs.len()),
        )
    }

    fn bytes_with_filters(measurements: &MeasurementSet, filters: usize) -> (u64, u64) {
        let set = measurement::spectra_bytes(measurements);
        (
            set.saturating_mul(2)
                .saturating_add(measurement::build_scratch_bytes(filters)),
            set,
        )
    }

    /// Reserves the peak on the calling thread before any spectrum is built,
    /// then keeps only the 2 s set's share until this preparation is dropped.
    pub(crate) fn new(
        design: &Design,
        measurements: &MeasurementSet,
        config: &EngineConfig,
        ctx: &'ctx Context,
    ) -> Result<Self, EngineError> {
        let replay = &design.replay;
        let same = replay.matches(measurements, config);
        let (peak, held) = if same {
            Self::bytes_with_filters(
                replay.measurements(),
                replay
                    .setup()
                    .sub_filters
                    .len()
                    .max(replay.config().subs.len()),
            )
        } else {
            Self::bytes(measurements, config)
        };
        let mut permit = crate::memory::reserve(ctx, peak, 0)?;
        let (spectra, align_delay_ms) = if same {
            (
                replay.export_view_until(design, ctx)?.spectra,
                replay.prepared().align_delay_ms.clone(),
            )
        } else {
            let prepared =
                measurement::prepare_until(measurements, config, &Setup::new(config), ctx)?;
            let spectra =
                crate::export_view::export_view_prepared(design, measurements, &prepared, ctx)?
                    .spectra;
            (spectra, prepared.align_delay_ms)
        };
        permit.shrink_to(held);
        let (positions, gap) = usable_positions(design, &spectra);
        Ok(Self {
            spectra,
            positions,
            gap,
            align_delay_ms,
            reserved: held,
            _permit: Some(permit),
        })
    }

    #[cfg(test)]
    pub(crate) fn before(
        design: &Design,
        measurements: &MeasurementSet,
        config: &EngineConfig,
    ) -> Result<Self, EngineError> {
        let prepared = measurement::prepare(measurements, config, &Setup::new(config))?;
        let spectra = crate::export_view::export_view_prepared(
            design,
            measurements,
            &prepared,
            &Context::serial(),
        )?
        .spectra;
        let (positions, gap) = usable_positions(design, &spectra);
        Ok(Self {
            spectra,
            positions,
            gap,
            align_delay_ms: prepared.align_delay_ms,
            reserved: 0,
            _permit: None,
        })
    }
}
