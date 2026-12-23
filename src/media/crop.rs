//! Cutting a part out of a picture and saving it: as a new file beside the original, or in
//! the original's place. A replaced original goes to the recycle bin where the drive has one.

use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

use super::MediaError;
use super::formats::Kind;
use super::load::{self, DevelopSlot, Rendition, Source};
use super::orientation::Orientation;
use super::pixels::{self, Pixels};
use super::remove::{self, Removal};
use super::tiff::{self, TiffReader};

const JPEG_QUALITY: u8 = 95;
/// Names tried before giving up: `_crop`, `_crop2` … `_crop99`.
const MAX_NAME_ATTEMPTS: u32 = 99;
const EXIF_HEADER: &[u8] = b"Exif\0\0";
const MPF_HEADER: &[u8] = b"MPF\0";
const JFIF_MARKER: u8 = 0xE0;
const APP1_MARKER: u8 = 0xE1;
const APP2_MARKER: u8 = 0xE2;
const ADOBE_MARKER: u8 = 0xEE;
const COMMENT_MARKER: u8 = 0xFE;
const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_PIXEL_X: u16 = 0xA002;
const TAG_PIXEL_Y: u16 = 0xA003;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;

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
            Source::Bitmap | Source::Svg => Self::Png,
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
    write_beside(&encoded, |attempt| crop_name(original, attempt, format))
}

/// Writes a picture that was given a look as a new JPEG beside `original`, named
/// `<name>_look.jpg`, numbered like [`save`] does.
pub fn save_look(original: &Path, pixels: &Pixels) -> Result<PathBuf, MediaError> {
    let encoded = pixels::encode_jpeg(pixels, JPEG_QUALITY)?;
    write_beside(&encoded, |attempt| {
        copy_name(original, "look", attempt, Format::Jpeg)
    })
}

/// Writes `encoded` to the first of the names that no file has yet.
fn write_beside(encoded: &[u8], name: impl Fn(u32) -> PathBuf) -> Result<PathBuf, MediaError> {
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let path = name(attempt);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let written = file.write_all(encoded).and_then(|()| file.sync_all());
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
    Err(MediaError::new("every name for the copy is taken"))
}

/// What became of the original when a crop took its place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Replaced {
    /// The original is in the recycle bin.
    Recycled,
    /// The drive has no recycle bin: the original is gone.
    Overwritten,
}

/// Whether a crop can be written in the place of `path`: JPEG and PNG files.
pub fn can_overwrite(path: &Path, kind: Kind) -> bool {
    match kind {
        Kind::Jpeg => true,
        Kind::Bitmap => is_png_name(path),
        Kind::Raw | Kind::Heic | Kind::Svg => false,
    }
}

fn is_png_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

/// Writes `pixels`, decoded from `original` as `source`, in the place of `original`. A JPEG
/// keeps the original's metadata (EXIF, XMP, colour profile), marked upright and without
/// its EXIF thumbnail. The new file is complete on disk before the original goes.
pub fn overwrite(
    original: &Path,
    kind: Kind,
    pixels: &Pixels,
    source: Source,
) -> Result<Replaced, MediaError> {
    let bytes = match source {
        Source::Jpeg if kind == Kind::Jpeg => {
            let encoded = pixels::encode_jpeg(pixels, JPEG_QUALITY)?;
            with_metadata_of(&std::fs::read(original)?, &encoded, pixels.size)
        }
        Source::Bitmap if is_png_name(original) => encode_png(pixels)?,
        _ => {
            return Err(MediaError::new(
                "only JPEG and PNG files can be overwritten; Save crop writes a new file",
            ));
        }
    };
    let mut name = original
        .file_name()
        .ok_or_else(|| MediaError::new("path without a file name"))?
        .to_os_string();
    name.push(".rawv-part");
    let part = original.with_file_name(name);
    let written = std::fs::File::create(&part)
        .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()));
    let replaced = match written.and_then(|()| remove::remove(original, false)) {
        Ok(Removal::Recycled) => Replaced::Recycled,
        Ok(Removal::NeedsConsent | Removal::Deleted) => Replaced::Overwritten,
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            return Err(error.into());
        }
    };
    std::fs::rename(&part, original).map_err(|error| match replaced {
        Replaced::Recycled => MediaError::new(format!(
            "{error}; the original is in the recycle bin, the crop in {}",
            part.display()
        )),
        Replaced::Overwritten => error.into(),
    })?;
    Ok(replaced)
}

/// The JPEG `encoded` with the metadata segments of the JPEG `original` put in front of its
/// picture data, told that the picture is `size` pixels, upright and without an EXIF
/// thumbnail. Left out: the original's JFIF header, its Adobe colour transform marker and
/// its multi-picture index, which describe the old picture data.
fn with_metadata_of(original: &[u8], encoded: &[u8], size: [u32; 2]) -> Vec<u8> {
    let kept: Vec<&[u8]> = segments(original)
        .into_iter()
        .filter(|segment| {
            let (marker, body) = (segment[1], &segment[4..]);
            marker != JFIF_MARKER
                && marker != ADOBE_MARKER
                && !(marker == APP2_MARKER && body.starts_with(MPF_HEADER))
        })
        .collect();
    let own = segments(encoded);
    let picture_at = 2 + own.iter().map(|segment| segment.len()).sum::<usize>();
    let jfif = own.first().filter(|segment| segment[1] == JFIF_MARKER);
    let mut out = Vec::with_capacity(encoded.len() + kept.iter().map(|s| s.len()).sum::<usize>());
    out.extend_from_slice(&encoded[..2]);
    out.extend_from_slice(jfif.copied().unwrap_or_default());
    for segment in kept {
        let start = out.len();
        out.extend_from_slice(segment);
        let body = &mut out[start + 4..];
        if segment[1] == APP1_MARKER && body.starts_with(EXIF_HEADER) {
            upright_exif(&mut body[EXIF_HEADER.len()..], size);
        } else if segment[1] == APP1_MARKER {
            upright_xmp(body);
        }
    }
    out.extend_from_slice(&encoded[picture_at..]);
    out
}

/// The metadata segments at the start of a JPEG, each whole with its marker and length:
/// the application segments and comments before the first other segment.
fn segments(data: &[u8]) -> Vec<&[u8]> {
    let mut found = Vec::new();
    if !data.starts_with(&[0xFF, 0xD8]) {
        return found;
    }
    let mut pos = 2;
    while pos + 4 <= data.len() && data[pos] == 0xFF {
        let marker = data[pos + 1];
        if !((0xE0..=0xEF).contains(&marker) || marker == COMMENT_MARKER) {
            break;
        }
        let length = usize::from(u16::from_be_bytes([data[pos + 2], data[pos + 3]]));
        let end = pos + 2 + length;
        if length < 2 || end > data.len() {
            break;
        }
        found.push(&data[pos..end]);
        pos = end;
    }
    found
}

/// Tells the EXIF data `tiff` (from its TIFF header on) that the picture is upright and
/// `size` pixels, and unlinks its thumbnail. Data it cannot read is left as it is.
fn upright_exif(tiff: &mut [u8], size: [u32; 2]) {
    for (pos, bytes) in exif_writes(tiff, size).unwrap_or_default() {
        if let Some(target) = tiff.get_mut(pos..pos + bytes.len()) {
            target.copy_from_slice(&bytes);
        }
    }
}

/// The bytes to change in the EXIF data `tiff`: where, and what to put there.
fn exif_writes(tiff: &[u8], size: [u32; 2]) -> Option<Vec<(usize, Vec<u8>)>> {
    let (mut reader, first) = TiffReader::open(Cursor::new(tiff), 0).ok()?;
    let big_endian = reader.big_endian();
    let short = |value: u16| {
        if big_endian {
            value.to_be_bytes().to_vec()
        } else {
            value.to_le_bytes().to_vec()
        }
    };
    let long = |value: u32| {
        if big_endian {
            value.to_be_bytes().to_vec()
        } else {
            value.to_le_bytes().to_vec()
        }
    };
    let (entries, _) = reader.read_ifd(first).ok()?;
    let next_at = first as usize + 2 + entries.len() * 12;
    let mut writes = vec![(next_at, vec![0; 4])];
    if let Some(entry) = tiff::find(&entries, tiff::TAG_ORIENTATION) {
        writes.push((
            entry.value_pos as usize,
            short(Orientation::NORMAL.to_exif()),
        ));
    }
    let exif_ifd = tiff::find(&entries, TAG_EXIF_IFD).and_then(|entry| reader.scalar(entry));
    if let Some((exif_entries, _)) = exif_ifd.and_then(|offset| reader.read_ifd(offset).ok()) {
        for (tag, value) in [(TAG_PIXEL_X, size[0]), (TAG_PIXEL_Y, size[1])] {
            let Some(entry) = tiff::find(&exif_entries, tag) else {
                continue;
            };
            let bytes = match entry.typ {
                TYPE_SHORT => u16::try_from(value).ok().map(short),
                TYPE_LONG => Some(long(value)),
                _ => None,
            };
            if let Some(bytes) = bytes {
                writes.push((entry.value_pos as usize, bytes));
            }
        }
    }
    Some(writes)
}

/// Sets every orientation the XMP packet in `body` states to upright, keeping its length.
fn upright_xmp(body: &mut [u8]) {
    const NAME: &[u8] = b"tiff:Orientation";
    let mut from = 0;
    while let Some(found) = body[from..]
        .windows(NAME.len())
        .position(|window| window == NAME)
    {
        let after = from + found + NAME.len();
        let value_at = match body.get(after..after + 2) {
            Some([b'=', b'"' | b'\'']) => after + 2,
            Some([b'>', _]) => after + 1,
            _ => after,
        };
        if body.get(value_at).is_some_and(u8::is_ascii_digit)
            && !body.get(value_at + 1).is_some_and(u8::is_ascii_digit)
        {
            body[value_at] = b'1';
        }
        from = after;
    }
}

/// The name of the `attempt`th try at a free name for a cropped copy of `original`.
fn crop_name(original: &Path, attempt: u32, format: Format) -> PathBuf {
    copy_name(original, "crop", attempt, format)
}

/// Like [`crop_name`], for any kind of copy.
fn copy_name(original: &Path, kind: &str, attempt: u32, format: Format) -> PathBuf {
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
    original.with_file_name(format!("{stem}_{kind}{number}.{extension}"))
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

    #[test]
    fn an_overwriting_jpeg_keeps_the_metadata_upright_and_without_thumbnail() {
        use crate::media::pixels::test_support::gradient_jpeg;
        use crate::media::probe::probe_jpeg;
        use crate::media::probe::test_support::jpeg_with_exif;
        for big_endian in [false, true] {
            let original = jpeg_with_exif(6, big_endian, &[0x55; 600]);
            assert_eq!(probe_jpeg(&original).embedded.len(), 1);
            let encoded = gradient_jpeg(64, 40);
            let written = with_metadata_of(&original, &encoded, [64, 40]);
            let probe = probe_jpeg(&written);
            assert_eq!(probe.orientation, Orientation::NORMAL);
            assert!(probe.slot.is_some(), "the orientation tag is kept");
            assert!(probe.embedded.is_empty(), "the old thumbnail is unlinked");
            assert_eq!(probe.shot.make.as_deref(), Some("TestCam"));
            assert_eq!(probe.pixel_size, Some([64, 40]));
            let decoded = image::load_from_memory(&written).expect("decodes");
            assert_eq!((decoded.width(), decoded.height()), (64, 40));
        }
    }

    #[test]
    fn a_jpeg_without_metadata_stays_as_encoded() {
        let encoded = crate::media::pixels::test_support::gradient_jpeg(8, 8);
        let plain = [0xFF, 0xD8, 0xFF, 0xD9];
        assert_eq!(with_metadata_of(&plain, &encoded, [8, 8]), encoded);
    }

    #[test]
    fn xmp_orientations_are_set_upright() {
        let mut packet =
            b"<x tiff:Orientation=\"6\" a='1'/><tiff:Orientation>8</tiff:Orientation> tiff:Orientation='3'".to_vec();
        upright_xmp(&mut packet);
        assert_eq!(
            packet,
            b"<x tiff:Orientation=\"1\" a='1'/><tiff:Orientation>1</tiff:Orientation> tiff:Orientation='1'"
        );
    }

    #[test]
    fn only_jpeg_and_png_files_are_overwritten() {
        assert!(can_overwrite(Path::new("a.JPG"), Kind::Jpeg));
        assert!(can_overwrite(Path::new("a.Png"), Kind::Bitmap));
        assert!(!can_overwrite(Path::new("a.webp"), Kind::Bitmap));
        assert!(!can_overwrite(Path::new("a.ARW"), Kind::Raw));
        assert!(!can_overwrite(Path::new("a.heic"), Kind::Heic));
        assert!(!can_overwrite(Path::new("a.svg"), Kind::Svg));
        assert_eq!(Format::for_source(Source::Svg), Format::Png);
    }
}
