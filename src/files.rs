//! Reading and writing image files.

use std::{
    fs::{self, File},
    io::{BufWriter, Cursor, Write},
    path::Path,
};

use anyhow::Result;
use image::{
    Delay, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader,
    codecs::{
        gif::{GifEncoder, Repeat},
        jpeg::JpegEncoder,
    },
    imageops::FilterType,
};

use crate::model::Model;

/// An output file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Svg,
    /// An animation that adds the shapes one by one.
    Gif,
}

impl Format {
    /// The format that goes with the extension of `path`, if it is a known one.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "svg" => Some(Self::Svg),
            "gif" => Some(Self::Gif),
            _ => None,
        }
    }
}

/// Decodes an image file, turned upright if the camera was held sideways.
///
/// # Errors
///
/// Fails if the format is unknown or the data is damaged.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Scales `image` down so that neither side is longer than `size`. Smaller images are kept.
#[must_use]
pub fn shrink(image: DynamicImage, size: u32) -> DynamicImage {
    if image.width().max(image.height()) > size {
        image.resize(size, size, FilterType::Triangle)
    } else {
        image
    }
}

/// Writes the picture to `path`.
///
/// # Errors
///
/// Fails if the file cannot be written.
pub fn save(model: &mut Model, format: Format, path: &Path) -> Result<()> {
    match format {
        Format::Svg => fs::write(path, model.svg())?,
        Format::Png => model.image().save_with_format(path, ImageFormat::Png)?,
        Format::Jpeg => {
            let mut file = BufWriter::new(File::create(path)?);
            let image = DynamicImage::from(model.image()).into_rgb8();
            JpegEncoder::new_with_quality(&mut file, 95).encode_image(&image)?;
            file.flush()?;
        }
        Format::Gif => {
            let mut file = BufWriter::new(File::create(path)?);
            let mut encoder = GifEncoder::new_with_speed(&mut file, 10);
            encoder.set_repeat(Repeat::Infinite)?;
            let mut frames = model.frames(0.001).peekable();
            while let Some(image) = frames.next() {
                let millis = if frames.peek().is_some() { 500 } else { 2500 };
                let delay = Delay::from_numer_denom_ms(millis, 1);
                encoder.encode_frame(Frame::from_parts(image, 0, 0, delay))?;
            }
            drop(encoder);
            file.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_turned_upright() {
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg)
            .encode_image(&DynamicImage::new_rgb8(40, 20))
            .unwrap();
        assert_eq!(decode(&jpeg).unwrap().width(), 40);

        // An EXIF block with a single entry: orientation (0x112) 6, a quarter turn.
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        jpeg.splice(2..2, exif.iter().copied());
        let upright = decode(&jpeg).unwrap();
        assert_eq!((upright.width(), upright.height()), (20, 40));
    }
}
