//! Colour look-up tables in the `.cube` format, and the look they give a picture.
//!
//! A table maps display values (sRGB) to display values. 3D tables are read between their
//! points tetrahedrally, which keeps greys neutral; 1D tables map each channel on its own.

use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use super::MediaError;
use super::pixels::{Channels, Pixels};

const MAX_SIZE_3D: usize = 129;
const MAX_SIZE_1D: usize = 65536;
/// Room for the largest 3D table written out generously.
const MAX_FILE_BYTES: u64 = 96 << 20;

#[derive(Debug)]
pub struct Lut {
    /// Points along one axis.
    size: usize,
    cube: bool,
    /// `size` entries for a 1D table, `size`³ with red changing fastest for a 3D one.
    table: Vec<[f32; 3]>,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
}

impl Lut {
    pub fn read(path: &Path) -> Result<Self, MediaError> {
        let mut data = Vec::new();
        File::open(path)?
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(MediaError::new("the file is too large for a LUT"));
        }
        // Titles and comments may be in any encoding; numbers and keywords are ASCII.
        Self::parse(&String::from_utf8_lossy(&data))
    }

    pub fn parse(text: &str) -> Result<Self, MediaError> {
        let mut size = None;
        let mut domain_min = [0.0; 3];
        let mut domain_max = [1.0; 3];
        let mut table: Vec<[f32; 3]> = Vec::new();
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            let mut words = line.split_ascii_whitespace();
            let Some(first) = words.next().filter(|word| !word.starts_with('#')) else {
                continue;
            };
            let fail = |what: &str| MediaError::new(format!("line {}: {what}", number + 1));
            if first.starts_with(|c: char| c.is_ascii_alphabetic()) {
                match first {
                    "LUT_3D_SIZE" | "LUT_1D_SIZE" => {
                        let cube = first == "LUT_3D_SIZE";
                        let limit = if cube { MAX_SIZE_3D } else { MAX_SIZE_1D };
                        let points = words
                            .next()
                            .and_then(|word| word.parse::<usize>().ok())
                            .filter(|points| (2..=limit).contains(points))
                            .ok_or_else(|| fail(&format!("size must be 2 to {limit}")))?;
                        if size.replace((points, cube)).is_some() {
                            return Err(fail("more than one table size"));
                        }
                    }
                    "DOMAIN_MIN" => {
                        domain_min =
                            numbers(words).ok_or_else(|| fail("expected three numbers"))?;
                    }
                    "DOMAIN_MAX" => {
                        domain_max =
                            numbers(words).ok_or_else(|| fail("expected three numbers"))?;
                    }
                    // Resolve's form of the domain: one range for all channels.
                    "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                        let [min, max] =
                            numbers(words).ok_or_else(|| fail("expected two numbers"))?;
                        (domain_min, domain_max) = ([min; 3], [max; 3]);
                    }
                    // TITLE and keywords of other programs.
                    _ => {}
                }
                continue;
            }
            let Some((points, cube)) = size else {
                return Err(fail("a value before LUT_3D_SIZE or LUT_1D_SIZE"));
            };
            let entry = numbers(line.split_ascii_whitespace())
                .ok_or_else(|| fail("expected three numbers"))?;
            if table.len() == entries(points, cube) {
                return Err(fail("more values than the size allows"));
            }
            table.push(entry);
        }
        let Some((size, cube)) = size else {
            return Err(MediaError::new("no LUT_3D_SIZE or LUT_1D_SIZE"));
        };
        let expected = entries(size, cube);
        if table.len() != expected {
            return Err(MediaError::new(format!(
                "{} values instead of {expected}",
                table.len()
            )));
        }
        if (0..3).any(|c| domain_max[c] <= domain_min[c]) {
            return Err(MediaError::new("DOMAIN_MAX is not above DOMAIN_MIN"));
        }
        Ok(Self {
            size,
            cube,
            table,
            domain_min,
            domain_max,
        })
    }

    /// Where a display value lies on the axis of `channel`: the point below it and how far
    /// towards the next one.
    fn locate(&self, channel: usize, value: f32) -> (usize, f32) {
        let (min, max) = (self.domain_min[channel], self.domain_max[channel]);
        let at = ((value - min) / (max - min)).clamp(0.0, 1.0) * (self.size - 1) as f32;
        let below = (at as usize).min(self.size - 2);
        (below, at - below as f32)
    }

    /// The 3D table between its points: `at` holds point and fraction for each channel.
    fn tetrahedral(&self, at: [(usize, f32); 3]) -> [f32; 3] {
        let [(r, fr), (g, fg), (b, fb)] = at;
        let step = [1, self.size, self.size * self.size];
        // The axes from the largest fraction to the smallest pick the tetrahedron.
        let mut axes = [(fr, step[0]), (fg, step[1]), (fb, step[2])];
        if axes[0].0 < axes[1].0 {
            axes.swap(0, 1);
        }
        if axes[1].0 < axes[2].0 {
            axes.swap(1, 2);
        }
        if axes[0].0 < axes[1].0 {
            axes.swap(0, 1);
        }
        let [(high, first), (middle, second), (low, _)] = axes;
        let base = r + g * step[1] + b * step[2];
        let corners = [
            (base, 1.0 - high),
            (base + first, high - middle),
            (base + first + second, middle - low),
            (base + step[0] + step[1] + step[2], low),
        ];
        let mut out = [0.0; 3];
        for (index, weight) in corners {
            let corner = self.table[index];
            for c in 0..3 {
                out[c] += corner[c] * weight;
            }
        }
        out
    }
}

fn entries(size: usize, cube: bool) -> usize {
    if cube { size * size * size } else { size }
}

/// Exactly `N` finite numbers.
fn numbers<'a, const N: usize>(mut words: impl Iterator<Item = &'a str>) -> Option<[f32; N]> {
    let mut out = [0.0f32; N];
    for value in &mut out {
        *value = words.next()?.parse().ok().filter(|v: &f32| v.is_finite())?;
    }
    words.next().is_none().then_some(out)
}

/// A table and how much of it to apply. Two looks are equal when they give the same pixels
/// for the reason of being the same loaded table at the same strength.
#[derive(Clone, Debug)]
pub struct Look {
    pub lut: Arc<Lut>,
    /// Share of the table in the result, in percent.
    pub strength: u8,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.lut, &other.lut) && self.strength == other.strength
    }
}

impl Eq for Look {}

impl Hash for Look {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.lut).hash(state);
        self.strength.hash(state);
    }
}

impl Look {
    /// `source` with this look, in row bands across the processor's threads. Alpha is kept;
    /// the colours of translucent pixels are premultiplied, before and after.
    pub fn graded(&self, source: &Pixels) -> Pixels {
        let lut = &*self.lut;
        let share = f32::from(self.strength.min(100)) / 100.0;
        let mix = |from: u8, to: f32| {
            let from = f32::from(from) / 255.0;
            ((from + (to - from) * share).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
        };
        let levels: [u8; 256] = std::array::from_fn(|level| level as u8);
        if lut.cube {
            let axes =
                [0, 1, 2].map(|c| levels.map(|level| lut.locate(c, f32::from(level) / 255.0)));
            each_pixel(source, |rgb| {
                let out = lut.tetrahedral([0, 1, 2].map(|c| axes[c][usize::from(rgb[c])]));
                [0, 1, 2].map(|c| mix(rgb[c], out[c]))
            })
        } else {
            let curves = [0, 1, 2].map(|c| {
                levels.map(|level| {
                    let (below, part) = lut.locate(c, f32::from(level) / 255.0);
                    let (low, high) = (lut.table[below][c], lut.table[below + 1][c]);
                    mix(level, low + (high - low) * part)
                })
            });
            each_pixel(source, |rgb| {
                [0, 1, 2].map(|c| curves[c][usize::from(rgb[c])])
            })
        }
    }
}

/// `source` with every colour passed through `shade`, which takes straight colours.
fn each_pixel(source: &Pixels, shade: impl Fn([u8; 3]) -> [u8; 3] + Sync) -> Pixels {
    let channels = source.channels.count();
    // Zeroed memory is handed out untouched: each thread also does its own copying.
    let mut data = vec![0; source.data.len()];
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let rows = (source.size[1] as usize).div_ceil(threads);
    let band = (rows * source.size[0] as usize * channels).max(channels);
    let shade = &shade;
    std::thread::scope(|scope| {
        for (band, from) in data.chunks_mut(band).zip(source.data.chunks(band)) {
            scope.spawn(move || match source.channels {
                Channels::Rgb => {
                    band.copy_from_slice(from);
                    for pixel in band.as_chunks_mut::<3>().0 {
                        *pixel = shade(*pixel);
                    }
                }
                Channels::Rgba => {
                    band.copy_from_slice(from);
                    for pixel in band.as_chunks_mut::<4>().0 {
                        let [r, g, b, alpha] = *pixel;
                        let [r, g, b] = match alpha {
                            255 => shade([r, g, b]),
                            0 => [r, g, b],
                            _ => {
                                let a = u32::from(alpha);
                                let straight = [r, g, b]
                                    .map(|v| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8);
                                shade(straight).map(|v| ((u32::from(v) * a + 127) / 255) as u8)
                            }
                        };
                        *pixel = [r, g, b, alpha];
                    }
                }
            });
        }
    });
    Pixels {
        size: source.size,
        channels: source.channels,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of a 3D table that maps every point of a `size` grid through `map`.
    fn cube_text(size: usize, map: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let mut text = format!("TITLE \"test\"\nLUT_3D_SIZE {size}\n");
        let step = |i: usize| i as f32 / (size - 1) as f32;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let [x, y, z] = map([step(r), step(g), step(b)]);
                    text.push_str(&format!("{x} {y} {z}\n"));
                }
            }
        }
        text
    }

    fn look(text: &str, strength: u8) -> Look {
        Look {
            lut: Arc::new(Lut::parse(text).expect("parse")),
            strength,
        }
    }

    fn pixels(channels: Channels, data: Vec<u8>) -> Pixels {
        Pixels {
            size: [(data.len() / channels.count()) as u32, 1],
            channels,
            data,
        }
    }

    /// Colours all over the cube, on and between the grid points.
    fn colours() -> Pixels {
        let data = (0..4096u32)
            .flat_map(|i| {
                [
                    (i * 7 % 256) as u8,
                    (i * 13 % 256) as u8,
                    (i / 16) as u8,
                    255,
                ]
            })
            .collect();
        Pixels {
            size: [64, 64],
            channels: Channels::Rgba,
            data,
        }
    }

    #[test]
    fn an_identity_table_leaves_pixels_alone() {
        let source = colours();
        for size in [2, 17, 33] {
            let graded = look(&cube_text(size, |rgb| rgb), 100).graded(&source);
            let worst = graded
                .data
                .iter()
                .zip(&source.data)
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(worst <= Some(1), "size {size}: {worst:?}");
        }
    }

    #[test]
    fn channels_swap_exactly_and_red_changes_fastest() {
        let source = colours();
        let graded = look(&cube_text(2, |[r, g, b]| [b, r, g]), 100).graded(&source);
        for (out, was) in graded.data.chunks(4).zip(source.data.chunks(4)) {
            assert_eq!(out, [was[2], was[0], was[1], 255]);
        }
        let written = "LUT_3D_SIZE 2\n0 0 0\n0 1 0\n0 0 0\n0 1 0\n0 0 0\n0 1 0\n0 0 0\n0 1 0\n";
        let red_to_green = look(written, 100).graded(&pixels(Channels::Rgb, vec![200, 0, 0]));
        assert_eq!(red_to_green.data, [0, 200, 0]);
    }

    #[test]
    fn strength_mixes_with_the_original() {
        let text = cube_text(2, |[r, g, b]| [b, g, r]);
        let source = pixels(Channels::Rgb, vec![200, 100, 40]);
        assert_eq!(look(&text, 0).graded(&source).data, [200, 100, 40]);
        assert_eq!(look(&text, 50).graded(&source).data, [120, 100, 120]);
        assert_eq!(look(&text, 100).graded(&source).data, [40, 100, 200]);
    }

    #[test]
    fn translucent_pixels_are_graded_on_their_straight_colours() {
        let invert = cube_text(2, |rgb| rgb.map(|v| 1.0 - v));
        // Half transparent white, premultiplied, inverts to half transparent black.
        let source = pixels(Channels::Rgba, vec![128, 128, 128, 128, 0, 0, 0, 0]);
        assert_eq!(
            look(&invert, 100).graded(&source).data,
            [0, 0, 0, 128, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_1d_table_maps_each_channel_on_its_own() {
        let text = "LUT_1D_SIZE 2\n1 0 0\n0 1 0.5\n";
        let graded = look(text, 100).graded(&pixels(Channels::Rgb, vec![0, 255, 255]));
        assert_eq!(graded.data, [255, 255, 128]);
    }

    #[test]
    fn the_domain_is_honoured() {
        let text = "DOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\nLUT_1D_SIZE 2\n0 0 0\n1 1 1\n";
        let source = pixels(Channels::Rgb, vec![200, 100, 0]);
        assert_eq!(look(text, 100).graded(&source).data, [100, 50, 0]);
        let resolve = "LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE 0 2\n0 0 0\n1 1 1\n";
        assert_eq!(look(resolve, 100).graded(&source).data, [100, 50, 0]);
    }

    #[test]
    fn reads_bom_crlf_comments_and_scientific_numbers() {
        let text = "\u{feff}# made by hand\r\nTITLE \"x # y\"\r\n\r\nLUT_1D_SIZE 2\r\n\
                    0.0e0 0 0\r\n  # between\r\n1E+0\t1.0 10e-1\r\n";
        let lut = Lut::parse(text).expect("parse");
        assert_eq!(lut.table, [[0.0; 3], [1.0; 3]]);
    }

    #[test]
    fn broken_and_too_large_tables_are_refused() {
        let refused = |text: &str, reason: &str| {
            let message = Lut::parse(text).expect_err(text).to_string();
            assert!(message.contains(reason), "{text:?}: {message}");
        };
        refused("", "no LUT_3D_SIZE");
        refused("hello world", "no LUT_3D_SIZE");
        refused("0 0 0", "before");
        refused("LUT_3D_SIZE 130", "2 to 129");
        refused("LUT_1D_SIZE 65537", "2 to 65536");
        refused("LUT_3D_SIZE 1", "2 to 129");
        refused("LUT_3D_SIZE -3", "2 to 129");
        refused("LUT_1D_SIZE 2\nLUT_3D_SIZE 2", "more than one");
        refused("LUT_1D_SIZE 2\n0 0 0", "1 values instead of 2");
        refused("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n1 1 1", "more values");
        refused("LUT_1D_SIZE 2\n0 0\n1 1 1", "three numbers");
        refused("LUT_1D_SIZE 2\n0 0 0 0\n1 1 1", "three numbers");
        refused("LUT_1D_SIZE 2\n0 0 zero\n1 1 1", "three numbers");
        refused("LUT_1D_SIZE 2\n0 0 1e99\n1 1 1", "three numbers");
        refused(
            "LUT_1D_SIZE 2\nDOMAIN_MAX 0 0 0\n0 0 0\n1 1 1",
            "DOMAIN_MAX",
        );
    }
}
