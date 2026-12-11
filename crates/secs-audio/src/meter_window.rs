use crate::audio::AudioError;

pub(crate) struct MeterWindow<T> {
    frames: usize,
    samples: Vec<T>,
    discard: bool,
    allocation_error: &'static str,
}

impl<T> MeterWindow<T>
where
    T: From<f32>,
{
    pub(crate) fn new(
        sample_rate: u32,
        size_error: &'static str,
        allocation_error: &'static str,
    ) -> Result<Self, AudioError> {
        let frames = usize::try_from(sample_rate / 10)
            .map_err(|_| AudioError::UnsupportedFormat(size_error.into()))?
            .max(1);
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(frames)
            .map_err(|error| AudioError::Backend(format!("{allocation_error}: {error}")))?;
        Ok(Self {
            frames,
            samples,
            discard: false,
            allocation_error,
        })
    }

    pub(crate) fn frames(&self) -> usize {
        self.frames
    }

    pub(crate) fn copy_read<Y, F>(
        &mut self,
        interleaved: &[f32],
        channels: usize,
        channel: usize,
        discontinuity: bool,
        mut yield_window: Y,
        mut after_window: F,
    ) -> Result<bool, AudioError>
    where
        Y: FnMut(&mut Vec<T>) -> Result<(), AudioError>,
        F: FnMut() -> Result<bool, AudioError>,
    {
        self.discard |= discontinuity;
        for frame in interleaved.chunks_exact(channels) {
            let sample = frame[channel];
            self.discard |= !sample.is_finite();
            self.samples.push(T::from(sample));
            if self.samples.len() == self.frames {
                if !self.discard {
                    yield_window(&mut self.samples)?;
                }
                self.samples.clear();
                self.discard = false;
                if self.samples.capacity() < self.frames {
                    self.samples
                        .try_reserve_exact(self.frames)
                        .map_err(|error| {
                            AudioError::Backend(format!("{}: {error}", self.allocation_error))
                        })?;
                }
                if after_window()? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}
