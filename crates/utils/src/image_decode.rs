//! Decodes cover art.
//!
//! `image::load_from_memory` and `ImageReader::decode` reference every decoder
//! the `image` crate was built with, and `dioxus-desktop` builds it with all of
//! them (OpenEXR, HDR, QOI, TGA, DDS, ...). Naming the formats a cover can
//! really have lets the linker drop the rest.

use image::codecs::{bmp, gif, jpeg, png, tiff, webp};
use image::error::{ImageFormatHint, UnsupportedError};
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageResult, Limits};
use std::io::Cursor;

/// Decodes JPEG, PNG, WebP, GIF, BMP or TIFF bytes: every type the tag reader
/// extracts and the cover pickers accept. Same allocation limit as
/// `image::load_from_memory`.
pub fn decode_image(bytes: &[u8]) -> ImageResult<DynamicImage> {
    let reader = Cursor::new(bytes);
    let mut limits = Limits::default();
    let mut decoder: Box<dyn ImageDecoder + '_> = match image::guess_format(bytes)? {
        ImageFormat::Jpeg => Box::new(jpeg::JpegDecoder::new(reader)?),
        ImageFormat::Png => Box::new(png::PngDecoder::with_limits(reader, limits.clone())?),
        ImageFormat::WebP => Box::new(webp::WebPDecoder::new(reader)?),
        ImageFormat::Gif => Box::new(gif::GifDecoder::new(reader)?),
        ImageFormat::Bmp => Box::new(bmp::BmpDecoder::new(reader)?),
        ImageFormat::Tiff => Box::new(tiff::TiffDecoder::new(reader)?),
        other => {
            return Err(ImageError::Unsupported(UnsupportedError::from(
                ImageFormatHint::Exact(other),
            )));
        }
    };
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    DynamicImage::from_decoder(decoder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn decodes_every_cover_format_like_the_image_crate() {
        let source = DynamicImage::ImageRgb8(RgbImage::from_fn(16, 12, |x, y| {
            Rgb([(x * 15) as u8, (y * 20) as u8, 90])
        }));
        for format in [
            ImageFormat::Jpeg,
            ImageFormat::Png,
            ImageFormat::WebP,
            ImageFormat::Gif,
            ImageFormat::Bmp,
            ImageFormat::Tiff,
        ] {
            let mut bytes = Cursor::new(Vec::new());
            source.write_to(&mut bytes, format).expect("encode");
            let bytes = bytes.into_inner();
            let ours = decode_image(&bytes).unwrap_or_else(|e| panic!("{format:?}: {e}"));
            let theirs = image::load_from_memory(&bytes).expect("reference decode");
            assert_eq!(ours, theirs, "{format:?}");
        }
    }

    #[test]
    fn rejects_bytes_that_are_no_image() {
        assert!(decode_image(b"not an image").is_err());
        assert!(decode_image(&[]).is_err());
    }
}
