use secs_audio::{AudioError, StreamSpec};

pub(crate) fn validate_spec(spec: StreamSpec) -> Result<(), AudioError> {
    if spec.sample_rate == 0 {
        return Err(AudioError::UnsupportedFormat(
            "sample rate must be greater than zero".into(),
        ));
    }
    if spec.channels == 0 {
        return Err(AudioError::UnsupportedFormat(
            "channel count must be greater than zero".into(),
        ));
    }
    Ok(())
}

pub(crate) fn frame_aligned(len: usize, channels: u16) -> Result<(), AudioError> {
    frame_aligned_width(len, usize::from(channels))
}

#[cfg(not(windows))]
pub(crate) fn is_frame_aligned(len: usize, channels: u16) -> bool {
    is_frame_aligned_width(len, usize::from(channels))
}

fn is_frame_aligned_width(len: usize, channels: usize) -> bool {
    channels != 0 && len.is_multiple_of(channels)
}

fn frame_aligned_width(len: usize, channels: usize) -> Result<(), AudioError> {
    if !is_frame_aligned_width(len, channels) {
        return Err(AudioError::UnsupportedFormat(format!(
            "sample buffer length {len} is not aligned to {channels} channels"
        )));
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(crate) fn fits_device(requested: u16, device: u16) -> Result<(), AudioError> {
    fits_device_width(usize::from(requested), usize::from(device))
}

#[cfg(not(windows))]
pub(crate) fn device_fits(requested: u16, device: u16) -> bool {
    device_fits_width(usize::from(requested), usize::from(device))
}

fn device_fits_width(requested: usize, device: usize) -> bool {
    requested <= device
}

fn fits_device_width(requested: usize, device: usize) -> Result<(), AudioError> {
    if !device_fits_width(requested, device) {
        return Err(AudioError::UnsupportedFormat(format!(
            "shared mode requested {requested} channels, but the endpoint mix format has {device} channels"
        )));
    }
    Ok(())
}

pub(crate) fn widen_frames<T: Copy>(
    source: &[f32],
    target: &mut [T],
    caller_channels: u16,
    device_channels: u16,
    silence: T,
    convert: impl Fn(f32) -> T,
) -> Result<(), AudioError> {
    let caller_width = usize::from(caller_channels);
    let device_width = usize::from(device_channels);
    frame_aligned_width(source.len(), caller_width)?;
    fits_device_width(caller_width, device_width)?;
    if device_width == 0
        || !target.len().is_multiple_of(device_width)
        || target.len() / device_width != source.len() / caller_width
    {
        return Err(AudioError::UnsupportedFormat(
            "render channel buffers must contain the same complete frames".into(),
        ));
    }

    for (source_frame, target_frame) in source
        .chunks_exact(caller_width)
        .zip(target.chunks_exact_mut(device_width))
    {
        for (&sample, slot) in source_frame.iter().zip(&mut target_frame[..caller_width]) {
            *slot = convert(sample);
        }
        target_frame[caller_width..].fill(silence);
    }
    Ok(())
}

pub(crate) fn narrow_frames<S: Copy, T>(
    source: &[S],
    target: &mut [T],
    device_channels: u16,
    caller_channels: u16,
    convert: impl Fn(S) -> T,
) -> Result<(), AudioError> {
    let device_width = usize::from(device_channels);
    let caller_width = usize::from(caller_channels);
    fits_device_width(caller_width, device_width)?;
    if device_width == 0
        || caller_width == 0
        || !source.len().is_multiple_of(device_width)
        || !target.len().is_multiple_of(caller_width)
        || source.len() / device_width != target.len() / caller_width
    {
        return Err(AudioError::UnsupportedFormat(
            "capture channel buffers must contain the same complete frames".into(),
        ));
    }

    for (source_frame, target_frame) in source
        .chunks_exact(device_width)
        .zip(target.chunks_exact_mut(caller_width))
    {
        for (&sample, slot) in source_frame.iter().zip(target_frame) {
            *slot = convert(sample);
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(crate) fn widen_float32(
    samples: &[f32],
    bytes: &mut [u8],
    caller_channels: u16,
    device_channels: u16,
) -> Result<(), AudioError> {
    let (target, remainder) = bytes.as_chunks_mut::<{ size_of::<f32>() }>();
    if !remainder.is_empty() {
        return Err(AudioError::UnsupportedFormat(
            "render channel buffers must contain the same complete frames".into(),
        ));
    }
    widen_frames(
        samples,
        target,
        caller_channels,
        device_channels,
        [0; size_of::<f32>()],
        f32::to_le_bytes,
    )
}

#[cfg(any(windows, test))]
pub(crate) fn narrow_float32(
    source: &[u8],
    target: &mut [u8],
    device_channels: u16,
    caller_channels: u16,
) -> Result<(), AudioError> {
    let (source, source_remainder) = source.as_chunks::<{ size_of::<f32>() }>();
    let (target, target_remainder) = target.as_chunks_mut::<{ size_of::<f32>() }>();
    if !source_remainder.is_empty() || !target_remainder.is_empty() {
        return Err(AudioError::UnsupportedFormat(
            "capture channel buffers must contain the same complete frames".into(),
        ));
    }
    narrow_frames(
        source,
        target,
        device_channels,
        caller_channels,
        std::convert::identity,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_to_bytes(samples: &[f32]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(std::mem::size_of_val(samples));
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    fn bytes_to_f32(bytes: &[u8]) -> Result<Vec<f32>, AudioError> {
        if !bytes.len().is_multiple_of(size_of::<f32>()) {
            return Err(AudioError::UnsupportedFormat(format!(
                "byte buffer length {} is not a multiple of four",
                bytes.len()
            )));
        }
        Ok(bytes
            .as_chunks::<{ size_of::<f32>() }>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect())
    }

    #[test]
    fn widening_preserves_frame_order_and_zeroes_unused_channels() {
        let samples = [0.25, -0.5, 0.75, -1.0];
        let mut bytes = [0xff; 32];
        widen_float32(&samples, &mut bytes, 2, 4).unwrap();
        assert_eq!(
            bytes_to_f32(&bytes).unwrap(),
            [0.25, -0.5, 0.0, 0.0, 0.75, -1.0, 0.0, 0.0]
        );
        // Reusing the same allocation for a mono packet clears the old right channel.
        widen_float32(&[0.5, -0.25], &mut bytes, 1, 4).unwrap();
        assert_eq!(
            bytes_to_f32(&bytes).unwrap(),
            [0.5, 0.0, 0.0, 0.0, -0.25, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn narrowing_selects_first_channels_without_mixing_frames() {
        let source = f32_to_bytes(&[0.25, -0.5, 1.0, 0.75, -1.0, 0.5]);
        let mut target = [0xff; 16];
        narrow_float32(&source, &mut target, 3, 2).unwrap();
        assert_eq!(bytes_to_f32(&target).unwrap(), [0.25, -0.5, 0.75, -1.0]);
        let source = f32_to_bytes(&[0.0, 0.5, 0.0, -0.5]);
        let mut mono = [0xff; 8];
        narrow_float32(&source, &mut mono, 2, 1).unwrap();
        assert_eq!(bytes_to_f32(&mono).unwrap(), [0.0, 0.0]);
    }

    #[test]
    fn equal_channel_counts_copy_transport_bits() {
        let samples = [
            -0.0,
            f32::from_bits(0x7fc01234),
            f32::MIN_POSITIVE,
            f32::INFINITY,
        ];
        let expected = f32_to_bytes(&samples);
        let mut widened = [0xff; 16];
        widen_float32(&samples, &mut widened, 2, 2).unwrap();
        assert_eq!(widened.as_slice(), expected);
        let mut narrowed = [0xff; 16];
        narrow_float32(&expected, &mut narrowed, 2, 2).unwrap();
        assert_eq!(narrowed.as_slice(), expected);
    }

    #[test]
    fn channel_copy_rejects_partial_frames_and_mismatched_lengths() {
        assert!(widen_float32(&[0.5; 3], &mut [0; 32], 2, 4).is_err());
        assert!(widen_float32(&[0.5; 4], &mut [0; 31], 2, 4).is_err());
        assert!(widen_float32(&[0.5; 4], &mut [0; 16], 2, 4).is_err());
        assert!(narrow_float32(&[0; 31], &mut [0; 16], 4, 2).is_err());
        assert!(narrow_float32(&[0; 32], &mut [0; 15], 4, 2).is_err());
        assert!(narrow_float32(&[0; 32], &mut [0; 8], 4, 2).is_err());
        assert!(widen_float32(&[0.5; 4], &mut [0; 8], 4, 2).is_err());
        assert!(narrow_float32(&[0; 8], &mut [0; 16], 2, 4).is_err());
        for (caller, device) in [(0, 0), (0, 2), (2, 0)] {
            assert!(widen_float32(&[], &mut [], caller, device).is_err());
            assert!(narrow_float32(&[], &mut [], device, caller).is_err());
        }
        assert!(widen_float32(&[], &mut [], 1, 2).is_ok());
        assert!(narrow_float32(&[], &mut [], 2, 1).is_ok());
    }

    #[test]
    fn shared_mode_rejects_more_channels_than_mix_format() {
        assert!(fits_device(9, 8).is_err());
        assert!(fits_device(8, 8).is_ok());
    }

    #[test]
    fn dst_length_must_be_frame_aligned() {
        assert!(frame_aligned(7, 2).is_err());
        assert!(frame_aligned(8, 2).is_ok());
    }
}
