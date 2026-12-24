//! Minimal JPEG-LS Lossless (ITU-T T.87) decoder.
//!
//! Handles the single-component streams found in DICOM encapsulated pixel
//! data with transfer syntax 1.2.840.10008.1.2.4.80.

use jpegls::{CodecError, DecodeImageOptions, InterleaveMode};

use crate::dicom::LoadError;

fn map_error(error: CodecError) -> LoadError {
    match error {
        CodecError::Io(_) => LoadError::Io,
        CodecError::Unsupported(_) => LoadError::Unsupported,
        _ => LoadError::Corrupt,
    }
}

pub(crate) fn decode<F>(
    data: &[u8],
    expected_rows: usize,
    expected_columns: usize,
    mut on_sample: F,
) -> Result<(), LoadError>
where
    F: FnMut(u16) -> Result<(), LoadError>,
{
    let header = jpegls::read_header(data).map_err(map_error)?;
    if header.component_ids.len() != 1 {
        return Err(LoadError::Unsupported);
    }
    if header.width as usize != expected_columns || header.height as usize != expected_rows {
        return Err(LoadError::Corrupt);
    }
    let pixel_count = expected_rows
        .checked_mul(expected_columns)
        .ok_or(LoadError::TooLarge)?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(pixel_count)
        .map_err(|_| LoadError::TooLarge)?;
    samples.resize(pixel_count, 0);
    let mut options = DecodeImageOptions::default();
    options.max_decoded_bytes = pixel_count.checked_mul(2).ok_or(LoadError::TooLarge)?;
    options
        .decode_lossless_into(
            data,
            None,
            &mut samples,
            expected_columns,
            InterleaveMode::Planar,
        )
        .map_err(map_error)?;
    for sample in samples {
        on_sample(sample)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jpegls::EncodeOptions;

    fn encode(pixels: &[u16], width: u32, height: u32, options: &EncodeOptions) -> Vec<u8> {
        let mut stream = Vec::new();
        jpegls::encode_with_options(pixels, width, height, options, &mut stream)
            .expect("encode synthetic JPEG-LS");
        stream
    }

    fn decode_all(stream: &[u8], rows: usize, columns: usize) -> Result<Vec<u16>, LoadError> {
        let mut samples = Vec::new();
        decode(stream, rows, columns, |sample| {
            samples.push(sample);
            Ok(())
        })?;
        Ok(samples)
    }

    #[test]
    fn decodes_samples_in_row_order() {
        let pixels = [0u16, 24, 1064, 4095, 777, 32];
        let mut options = EncodeOptions::default();
        options.precision = Some(16);
        let stream = encode(&pixels, 3, 2, &options);
        assert_eq!(decode_all(&stream, 2, 3).unwrap(), pixels);
    }

    #[test]
    fn rejects_near_lossless_and_multicomponent_streams() {
        let mut near = EncodeOptions::default();
        near.near = 1;
        let stream = encode(&[10, 20, 30, 40], 2, 2, &near);
        assert_eq!(decode_all(&stream, 2, 2), Err(LoadError::Corrupt));

        let mut options = EncodeOptions::default();
        options.precision = Some(16);
        let mut multicomponent = Vec::new();
        jpegls::encode_image(&[1, 2, 3, 4, 5, 6], 2, 1, 3, &options, &mut multicomponent)
            .expect("encode multicomponent");
        assert_eq!(
            decode_all(&multicomponent, 1, 2),
            Err(LoadError::Unsupported)
        );
    }

    #[test]
    fn rejects_dimension_mismatch_and_garbage() {
        let mut options = EncodeOptions::default();
        options.precision = Some(16);
        let stream = encode(&[1, 2, 3, 4, 5, 6], 3, 2, &options);
        assert_eq!(decode_all(&stream, 2, 2), Err(LoadError::Corrupt));
        assert_eq!(
            decode_all(b"not a jpeg-ls stream", 2, 2),
            Err(LoadError::Corrupt)
        );
    }
}
