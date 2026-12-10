//! Cutting a part out of a picture, and saving it as a new file beside the original.
//! The original file is never changed.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::MediaError;
use super::formats::Kind;
use super::load::{self, DevelopSlot, Rendition, Source};
use super::orientation::Orientation;
use super::pixels::{self, Pixels};

const JPEG_QUALITY: u8 = 95;
/// Names tried before giving up: `_crop`, `_crop2` … `_crop99`.
const MAX_NAME_ATTEMPTS: u32 = 99;

/// A part of a picture as shown, after orientation: each edge as a share of the side, 0 to 1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Area {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Area {
    pub const FULL: Self = Self {
        min: [0.0, 0.0],
        max: [1.0, 1.0],
    };

    /// The area in whole pixels of a picture `size` pixels large: left, top, width, height.
    /// At least one pixel, and inside the picture.
    pub fn pixels(self, size: [u32; 2]) -> [u32; 4] {
        let edge = |share: f32, side: u32| {
            ((share.clamp(0.0, 1.0) * side as f32).round() as u32).min(side)
        };
        let left = edge(self.min[0], size[0]).min(size[0].saturating_sub(1));
        let top = edge(self.min[1], size[1]).min(size[1].saturating_sub(1));
        let right = edge(self.max[0], size[0]).max(left + 1);
        let bottom = edge(self.max[1], size[1]).max(top + 1);
        [left, top, right - left, bottom - top]
    }
}

/// How a cut-out picture is stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Jpeg,
    /// Lossless, keeps transparency.
    Png,
}

impl Format {
    /// JPEG for photos, PNG for pictures that came from a lossless file.
    pub fn for_source(source: Source) -> Self {
        match source {
            Source::Bitmap => Self::Png,
            Source::Jpeg | Source::Heic | Source::RawPreview | Source::RawDeveloped => Self::Jpeg,
        }
    }
}

/// Decodes `path` at full size and cuts `area` out of it, upright.
pub fn render(
    path: &Path,
    kind: Kind,
    rendition: Rendition,
    orientation: Orientation,
    area: Area,
    slot: Option<DevelopSlot<'_>>,
) -> Result<(Pixels, Source), MediaError> {
    let image = load::load_full(path, kind, rendition, u32::MAX, slot)?;
    Ok((cut(&image.pixels, orientation, area), image.source))
}

/// The part `area` of `pixels` as shown with `orientation`, turned upright.
pub fn cut(pixels: &Pixels, orientation: Orientation, area: Area) -> Pixels {
    let stored = pixels.size;
    let shown = orientation.display_size([stored[0] as f32, stored[1] as f32]);
    let [left, top, width, height] = area.pixels([shown[0] as u32, shown[1] as u32]);
    let channels = pixels.channels.count();
    let mut data = Vec::with_capacity(width as usize * height as usize * channels);
    for y in top..top + height {
        for x in left..left + width {
            let [sx, sy] = orientation.stored_pixel([x, y], stored);
            let start = (sy as usize * stored[0] as usize + sx as usize) * channels;
            data.extend_from_slice(&pixels.data[start..start + channels]);
        }
    }
    Pixels {
        size: [width, height],
        channels: pixels.channels,
        data,
    }
}

/// Writes `pixels` as a new file beside `original`, named `<name>_crop.<ext>` or, where that
/// is taken, `<name>_crop2.<ext>` and so on. Never replaces a file.
pub fn save(original: &Path, pixels: &Pixels, format: Format) -> Result<PathBuf, MediaError> {
    let encoded = match format {
        Format::Jpeg => pixels::encode_jpeg(pixels, JPEG_QUALITY)?,
        Format::Png => encode_png(pixels)?,
    };
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let path = crop_name(original, attempt, format);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let written = file.write_all(&encoded).and_then(|()| file.sync_all());
                if let Err(error) = written {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(error.into());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(MediaError::new("every name for the cropped copy is taken"))
}

/// The name of the `attempt`th try at a free name for a cropped copy of `original`.
fn crop_name(original: &Path, attempt: u32, format: Format) -> PathBuf {
    let stem = original
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    let own = original
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned());
    let extension = match (format, own) {
        (Format::Jpeg, Some(own))
            if matches!(own.to_ascii_lowercase().as_str(), "jpg" | "jpeg") =>
        {
            own
        }
        (Format::Jpeg, _) => "jpg".to_owned(),
        (Format::Png, _) => "png".to_owned(),
    };
    let number = if attempt > 1 {
        attempt.to_string()
    } else {
        String::new()
    };
    original.with_file_name(format!("{stem}_crop{number}.{extension}"))
}

/// PNG of `pixels`. Bitmaps are decoded with premultiplied alpha; PNG stores it straight.
fn encode_png(pixels: &Pixels) -> Result<Vec<u8>, MediaError> {
    use image::ImageEncoder;
    let rgba = pixels.clone().into_rgba();
    let mut data = rgba.data;
    unpremultiply(&mut data);
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &data,
            rgba.size[0],
            rgba.size[1],
            image::ExtendedColorType::Rgba8,
        )
        .map_err(MediaError::from_display)?;
    Ok(out)
}

/// Straight RGBA from premultiplied RGBA.
fn unpremultiply(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::pixels::Channels;

    /// A 4×2 picture whose pixel at (x, y) holds the value 10 * y + x.
    fn numbered() -> Pixels {
        Pixels {
            size: [4, 2],
            channels: Channels::Rgb,
            data: (0..8u8).flat_map(|i| [10 * (i / 4) + i % 4; 3]).collect(),
        }
    }

    fn values(pixels: &Pixels) -> Vec<u8> {
        pixels.data.iter().step_by(3).copied().collect()
    }

    #[test]
    fn cuts_the_area_of_an_upright_picture() {
        let area = Area {
            min: [0.25, 0.0],
            max: [0.75, 0.5],
        };
        let cut = cut(&numbered(), Orientation::NORMAL, area);
        assert_eq!(cut.size, [2, 1]);
        assert_eq!(values(&cut), [1, 2]);
    }

    #[test]
    fn cuts_what_is_shown_and_turns_it_upright() {
        // Turned a quarter clockwise, the picture shows 2 wide and 4 high:
        //   10  0
        //   11  1
        //   12  2
        //   13  3
        let turned = Orientation::from_exif(6);
        let whole = cut(&numbered(), turned, Area::FULL);
        assert_eq!(whole.size, [2, 4]);
        assert_eq!(values(&whole), [10, 0, 11, 1, 12, 2, 13, 3]);
        let lower_right = Area {
            min: [0.5, 0.5],
            max: [1.0, 1.0],
        };
        let part = cut(&numbered(), turned, lower_right);
        assert_eq!(part.size, [1, 2]);
        assert_eq!(values(&part), [2, 3]);
    }

    #[test]
    fn area_pixels_stay_inside_and_are_never_empty() {
        let tiny = Area {
            min: [0.5, 0.5],
            max: [0.5, 0.5],
        };
        assert_eq!(tiny.pixels([10, 10]), [5, 5, 1, 1]);
        let edge = Area {
            min: [1.0, 1.0],
            max: [1.0, 1.0],
        };
        assert_eq!(edge.pixels([10, 10]), [9, 9, 1, 1]);
        assert_eq!(Area::FULL.pixels([6000, 4000]), [0, 0, 6000, 4000]);
    }

    #[test]
    fn names_the_copy_after_the_original() {
        let jpeg = Path::new(r"C:\photos\IMG_0001.JPG");
        assert_eq!(
            crop_name(jpeg, 1, Format::Jpeg),
            Path::new(r"C:\photos\IMG_0001_crop.JPG")
        );
        assert_eq!(
            crop_name(jpeg, 3, Format::Jpeg),
            Path::new(r"C:\photos\IMG_0001_crop3.JPG")
        );
        let raw = Path::new(r"C:\photos\DSC00001.ARW");
        assert_eq!(
            crop_name(raw, 1, Format::Jpeg),
            Path::new(r"C:\photos\DSC00001_crop.jpg")
        );
        let png = Path::new(r"C:\photos\graphic.png");
        assert_eq!(
            crop_name(png, 2, Format::Png),
            Path::new(r"C:\photos\graphic_crop2.png")
        );
    }

    #[test]
    fn saving_never_replaces_a_file() {
        let folder = std::env::temp_dir().join(format!("rawv-crop-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let original = folder.join("a.png");
        let first = save(&original, &numbered(), Format::Png).expect("first");
        let second = save(&original, &numbered(), Format::Png).expect("second");
        assert_eq!(first, folder.join("a_crop.png"));
        assert_eq!(second, folder.join("a_crop2.png"));
        let decoded = image::open(&second).expect("decode").into_rgb8();
        assert_eq!(decoded.dimensions(), (4, 2));
        assert_eq!(decoded.get_pixel(3, 1).0, [13, 13, 13]);
        std::fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn unpremultiplies_half_transparent_pixels() {
        let mut pixel = [50, 100, 0, 128];
        unpremultiply(&mut pixel);
        assert_eq!(pixel, [100, 199, 0, 128]);
    }
}
