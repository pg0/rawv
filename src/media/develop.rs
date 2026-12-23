//! The user's settings for a RAW photo and the rendering of its sensor data with them.
//!
//! A [`Negative`] holds the demosaiced sensor data, neither clipped by the white balance nor
//! cut to display levels. In order: saturated channels are made neutral, then camera matrix,
//! white balance trim, exposure, highlights and shadows, the tone curves that follow the
//! camera's JPEG, contrast, saturation. With every setting at zero the result is what
//! [`render::render`] gives.

use serde::{Deserialize, Serialize};

use super::pixels::{Channels, Pixels};
use super::render::{self, Curve, Transform};

/// Where a sensor channel counts as saturated, fading in from here to 1.
const CLIP_FROM: f32 = 0.99;
/// Steps of the tables that stand in for the powers in contrast and the tone masks.
const TABLE_STEPS: usize = 4096;
/// Rec. 709 weights.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// Every n-th pixel is measured for the picture's midtone.
const PIVOT_STEP: usize = 17;

/// One of the sliders.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Exposure,
    Temperature,
    Tint,
    Contrast,
    Highlights,
    Shadows,
    Saturation,
}

impl Control {
    pub const ALL: [Self; 7] = [
        Self::Exposure,
        Self::Temperature,
        Self::Tint,
        Self::Contrast,
        Self::Highlights,
        Self::Shadows,
        Self::Saturation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Exposure => "Exposure",
            Self::Temperature => "Temperature",
            Self::Tint => "Tint",
            Self::Contrast => "Contrast",
            Self::Highlights => "Highlights",
            Self::Shadows => "Shadows",
            Self::Saturation => "Saturation",
        }
    }

    /// The largest value either way, in stored units: hundredths of a stop for exposure.
    pub fn limit(self) -> i16 {
        match self {
            Self::Exposure => 500,
            _ => 100,
        }
    }

    /// Stored units in one shown unit.
    pub fn scale(self) -> f32 {
        match self {
            Self::Exposure => 100.0,
            _ => 1.0,
        }
    }

    /// A shown value, such as 1.5 stops, in stored units.
    pub fn stored(self, shown: f32) -> Option<i16> {
        let value = (shown * self.scale()).round();
        (value.abs() <= f32::from(self.limit())).then_some(value as i16)
    }
}

/// The settings of one photo, all zero for the photo as developed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Develop {
    /// In hundredths of a stop.
    pub exposure: i16,
    pub temperature: i16,
    pub tint: i16,
    pub contrast: i16,
    pub highlights: i16,
    pub shadows: i16,
    pub saturation: i16,
}

impl Develop {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    pub fn get(&self, control: Control) -> i16 {
        match control {
            Control::Exposure => self.exposure,
            Control::Temperature => self.temperature,
            Control::Tint => self.tint,
            Control::Contrast => self.contrast,
            Control::Highlights => self.highlights,
            Control::Shadows => self.shadows,
            Control::Saturation => self.saturation,
        }
    }

    pub fn set(&mut self, control: Control, value: i16) {
        let value = value.clamp(-control.limit(), control.limit());
        *match control {
            Control::Exposure => &mut self.exposure,
            Control::Temperature => &mut self.temperature,
            Control::Tint => &mut self.tint,
            Control::Contrast => &mut self.contrast,
            Control::Highlights => &mut self.highlights,
            Control::Shadows => &mut self.shadows,
            Control::Saturation => &mut self.saturation,
        } = value;
    }

    /// The value of `control` in stops for exposure, else from -1 to 1.
    fn amount(&self, control: Control) -> f32 {
        f32::from(self.get(control)) / 100.0
    }
}

/// The demosaiced sensor data of a photo with what it takes to show it.
pub struct Negative {
    size: [u32; 2],
    /// Three sensor channels a pixel, 0 to saturation as 0 to 65535.
    camera: Vec<u16>,
    transform: Transform,
    /// Display level, 0 to 255 and not yet rounded, by linear light.
    curves: [Vec<f32>; 3],
    /// Display level around which contrast turns: the picture's own midtone.
    pivot: f32,
}

impl Negative {
    pub(super) fn new(
        camera: &[[f32; 3]],
        size: [u32; 2],
        transform: Transform,
        curves: [Curve; 3],
    ) -> Self {
        // Kept in single precision, without a level that would then round differently.
        let curves = curves.map(|curve| {
            curve
                .iter()
                .map(|&level| {
                    let whole = level.round() as f32;
                    let fine = level as f32;
                    if fine.round() == whole { fine } else { whole }
                })
                .collect::<Vec<f32>>()
        });
        let mut levels: Vec<f32> = camera
            .iter()
            .step_by(PIVOT_STEP)
            .map(|&sensor| {
                let linear = transform.apply(sensor);
                (0..3)
                    .map(|c| LUMA[c] * curves[c][render::curve_index(linear[c])] / 255.0)
                    .sum()
            })
            .collect();
        let middle = levels.len() / 2;
        let pivot = if levels.is_empty() {
            0.5
        } else {
            *levels.select_nth_unstable_by(middle, f32::total_cmp).1
        };
        Self {
            size,
            camera: camera
                .iter()
                .flatten()
                .map(|value| (value.clamp(0.0, 1.0) * 65535.0).round() as u16)
                .collect(),
            transform,
            curves,
            pivot: pivot.clamp(0.05, 0.95),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn long_edge(&self) -> u32 {
        self.size[0].max(self.size[1])
    }

    /// A copy with a long edge near `long_edge`, each pixel the mean of a square of this one.
    pub fn reduced(&self, long_edge: u32) -> Self {
        let factor = (f64::from(self.long_edge()) / f64::from(long_edge.max(1)))
            .round()
            .max(1.0) as usize;
        let [width, height] = self.size.map(|side| side as usize);
        let size = [(width / factor).max(1), (height / factor).max(1)];
        let mut camera = Vec::with_capacity(size[0] * size[1] * 3);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let mut sum = [0u64; 3];
                let mut count = 0;
                for row in y * factor..((y + 1) * factor).min(height) {
                    for column in x * factor..((x + 1) * factor).min(width) {
                        let at = (row * width + column) * 3;
                        for (sum, &value) in sum.iter_mut().zip(&self.camera[at..at + 3]) {
                            *sum += u64::from(value);
                        }
                        count += 1;
                    }
                }
                camera.extend(sum.map(|sum| (sum / count.max(1)) as u16));
            }
        }
        Self {
            size: size.map(|side| side as u32),
            camera,
            transform: self.transform.clone(),
            curves: self.curves.clone(),
            pivot: self.pivot,
        }
    }

    /// The photo as RGBA display pixels with `settings`, in row bands across the threads.
    pub fn render(&self, settings: &Develop) -> Pixels {
        let shader = Shader::new(self, settings);
        let [width, height] = self.size.map(|side| side as usize);
        let mut data = vec![0u8; width * height * 4];
        let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
        let rows = height.div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let bands = data
                .chunks_mut((rows * width * 4).max(4))
                .zip(self.camera.chunks((rows * width * 3).max(3)));
            for (out, band) in bands {
                let shader = &shader;
                scope.spawn(move || {
                    let sensor = band.as_chunks::<3>().0;
                    for (pixel, sensor) in out.as_chunks_mut::<4>().0.iter_mut().zip(sensor) {
                        let [r, g, b] = shader.pixel(sensor.map(|v| f32::from(v) / 65535.0));
                        *pixel = [r, g, b, 255];
                    }
                });
            }
        });
        Pixels {
            size: self.size,
            channels: Channels::Rgba,
            data,
        }
    }
}

/// [`Develop`] turned into the numbers the per-pixel work needs.
struct Shader<'a> {
    negative: &'a Negative,
    /// White balance trim in linear sRGB.
    trim: [f32; 3],
    /// Where channels are cut off before the trim: high enough that what is white stays white
    /// when the trim lowers a channel. 1 without a trim.
    ceiling: f32,
    exposure: f32,
    /// Luma after white balance and exposure, from balanced camera channels.
    luma: [f32; 3],
    /// Highlights and shadows as a gain, by luma from 0 to 1; empty when both are zero.
    tones: Vec<f32>,
    /// The contrast curve to a level from 0 to 255, by level as a share; empty at zero.
    contrast: Vec<f32>,
    saturation: f32,
}

impl<'a> Shader<'a> {
    fn new(negative: &'a Negative, settings: &Develop) -> Self {
        let temperature = settings.amount(Control::Temperature);
        let trim = [
            (temperature * 0.6).exp2(),
            (-settings.amount(Control::Tint) * 0.4).exp2(),
            (-temperature * 0.6).exp2(),
        ];
        let exposure = settings.amount(Control::Exposure).exp2();
        let matrix = negative.transform.matrix();
        let luma = [0, 1, 2].map(|column| {
            (0..3)
                .map(|row| LUMA[row] * trim[row] * matrix[row][column])
                .sum::<f32>()
                * exposure
        });
        let (highlights, shadows) = (
            settings.amount(Control::Highlights),
            settings.amount(Control::Shadows),
        );
        let table = |of: &dyn Fn(f32) -> f32| -> Vec<f32> {
            (0..=TABLE_STEPS)
                .map(|step| of(step as f32 / TABLE_STEPS as f32))
                .collect()
        };
        let tones = if highlights == 0.0 && shadows == 0.0 {
            Vec::new()
        } else {
            table(&|luma| {
                let level = luma.powf(1.0 / 2.2);
                let high = smoothstep(0.4, 0.95, level);
                let low = 1.0 - smoothstep(0.1, 0.6, level);
                (highlights * high + shadows * low).exp2()
            })
        };
        let contrast = if settings.contrast == 0 {
            Vec::new()
        } else {
            let power = 3.0f32.powf(settings.amount(Control::Contrast));
            let pivot = negative.pivot;
            table(&|level| {
                255.0
                    * if level < pivot {
                        pivot * (level / pivot).powf(power)
                    } else {
                        1.0 - (1.0 - pivot) * ((1.0 - level) / (1.0 - pivot)).powf(power)
                    }
            })
        };
        Self {
            negative,
            trim,
            ceiling: 1.0 / trim.iter().copied().fold(1.0, f32::min),
            exposure,
            luma,
            tones,
            contrast,
            saturation: settings.amount(Control::Saturation),
        }
    }

    fn pixel(&self, sensor: [f32; 3]) -> [u8; 3] {
        let transform = &self.negative.transform;
        let balanced = recovered(sensor, transform.gain());
        let mut gain = self.exposure;
        if !self.tones.is_empty() {
            let luma: f32 = (0..3).map(|c| self.luma[c] * balanced[c]).sum();
            gain *= self.tones[step_of(luma)];
        }
        // Only now is anything cut off at white.
        let linear =
            transform.to_srgb(balanced.map(|value| (value * gain).clamp(0.0, self.ceiling)));
        // Display levels from 0 to 255.
        let mut level = [0, 1, 2].map(|c| {
            let value = (linear[c] * self.trim[c]).clamp(0.0, 1.0);
            self.negative.curves[c][render::curve_index(value)]
        });
        if !self.contrast.is_empty() {
            level = level.map(|value| self.contrast[step_of(value / 255.0)]);
        }
        if self.saturation != 0.0 {
            let luma: f32 = (0..3).map(|c| LUMA[c] * level[c]).sum();
            level = level.map(|value| luma + (value - luma) * (1.0 + self.saturation));
        }
        level.map(|value| value.clamp(0.0, 255.0).round() as u8)
    }
}

/// The sensor channels white-balanced, without a ceiling. A saturated channel holds less
/// than what fell on it: it is raised to the brightest channel, so that a blown area is grey
/// at any exposure and not the colour of the white balance.
fn recovered(sensor: [f32; 3], gain: [f32; 3]) -> [f32; 3] {
    let mut balanced = [0, 1, 2].map(|c| (sensor[c] * gain[c]).max(0.0));
    let brightest = balanced[0].max(balanced[1]).max(balanced[2]);
    for c in 0..3 {
        let clipped = smoothstep(CLIP_FROM, 1.0, sensor[c]);
        balanced[c] += clipped * (brightest - balanced[c]);
    }
    balanced
}

fn step_of(value: f32) -> usize {
    (value.clamp(0.0, 1.0) * TABLE_STEPS as f32 + 0.5) as usize
}

fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::render::CameraColor;

    /// A camera whose channels are linear sRGB, so results can be computed by hand.
    fn camera(white_balance: [f32; 3]) -> CameraColor {
        CameraColor {
            white_balance,
            xyz_to_camera: [
                [3.240_454_2, -1.537_138_5, -0.498_531_4],
                [-0.969_266, 1.876_010_8, 0.041_556_0],
                [0.055_643_4, -0.204_025_9, 1.057_225_2],
            ],
        }
    }

    fn negative(data: &[[f32; 3]], white_balance: [f32; 3]) -> Negative {
        render::negative(data, data.len(), 1, &camera(white_balance), None).expect("negative")
    }

    fn with(control: Control, value: i16) -> Develop {
        let mut settings = Develop::default();
        settings.set(control, value);
        settings
    }

    fn pixel(pixels: &Pixels, index: usize) -> [u8; 3] {
        [0, 1, 2].map(|c| pixels.data[index * 4 + c])
    }

    fn srgb(linear: f32) -> u8 {
        let encoded = if linear <= 0.003_130_8 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (encoded.clamp(0.0, 1.0) * 255.0).round() as u8
    }

    /// Colours over the whole range, on the grid the negative stores, so nothing is rounded.
    fn colours() -> Vec<[f32; 3]> {
        (0..5000u32)
            .map(|i| {
                [i * 13 % 65536, i * 4099 % 65536, i * 977 % 60000].map(|v| v as f32 / 65535.0)
            })
            .collect()
    }

    #[test]
    fn neutral_settings_give_the_developed_image_byte_for_byte() {
        let data: Vec<[f32; 3]> = colours().into_iter().cycle().take(400 * 300).collect();
        let color = camera([2.0, 1.0, 1.5]);
        // With and without a camera JPEG to take the tones from.
        let jpeg = Pixels {
            size: [400, 300],
            channels: Channels::Rgba,
            data: (0..400 * 300u32)
                .flat_map(|i| [(i % 251) as u8, (i % 241) as u8, (i % 233) as u8, 255])
                .collect(),
        };
        for reference in [None, Some(&jpeg)] {
            let developed = render::render(&data, 400, 300, &color, reference).expect("render");
            let film = render::negative(&data, 400, 300, &color, reference).expect("negative");
            let neutral = film.render(&Develop::default());
            // Where a channel is saturated the recovery may round a level differently.
            for (index, sensor) in data.iter().enumerate() {
                let (a, b) = (pixel(&neutral, index), pixel(&developed, index));
                if sensor.iter().all(|&v| v <= CLIP_FROM) {
                    assert_eq!(a, b, "{sensor:?}");
                } else {
                    let close = (0..3).all(|c| a[c].abs_diff(b[c]) <= 2);
                    assert!(close, "{sensor:?} {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_stop_of_exposure_doubles_linear_light() {
        let film = negative(&[[0.1; 3], [0.2; 3]], [1.0; 3]);
        let up = film.render(&with(Control::Exposure, 100));
        assert_eq!(pixel(&up, 0), [srgb(0.2); 3]);
        assert_eq!(pixel(&up, 1), [srgb(0.4); 3]);
    }

    #[test]
    fn lowering_exposure_brings_back_light_above_white() {
        // Red and blue take gains of 2 and 1.5: a neutral ramp from below white to above.
        let data: Vec<[f32; 3]> = [0.8, 1.2, 1.6, 1.9]
            .iter()
            .map(|&light: &f32| [light / 2.0, light.min(1.0), light / 1.5].map(|v| v.min(1.0)))
            .collect();
        let film = negative(&data, [2.0, 1.0, 1.5]);
        let neutral = film.render(&Develop::default());
        assert_eq!(pixel(&neutral, 2), [255; 3]);
        let down = film.render(&with(Control::Exposure, -100));
        let greys: Vec<u8> = (1..4).map(|i| pixel(&down, i)[0]).collect();
        assert!(greys.windows(2).all(|w| w[0] < w[1]), "{greys:?}");
    }

    #[test]
    fn a_saturated_sensor_stays_neutral() {
        let film = negative(&[[1.0; 3], [0.995, 1.0, 1.0]], [2.2, 1.0, 1.6]);
        let mut settings = [
            with(Control::Exposure, -300),
            with(Control::Highlights, -100),
            with(Control::Contrast, 100),
            with(Control::Saturation, 100),
            with(Control::Shadows, 100),
        ]
        .to_vec();
        settings.push(Develop {
            exposure: -200,
            highlights: -100,
            contrast: -50,
            saturation: 80,
            ..Develop::default()
        });
        for setting in settings {
            let pixels = film.render(&setting);
            for index in 0..2 {
                let [r, g, b] = pixel(&pixels, index);
                assert!(
                    r.abs_diff(g) <= 2 && b.abs_diff(g) <= 2,
                    "{setting:?}: {r} {g} {b}"
                );
            }
        }
    }

    #[test]
    fn greys_stay_grey_under_the_tone_settings() {
        let film = negative(&[[0.02; 3], [0.2; 3], [0.7; 3]], [1.0; 3]);
        for control in [
            Control::Contrast,
            Control::Saturation,
            Control::Highlights,
            Control::Shadows,
        ] {
            for value in [-100, 100] {
                let pixels = film.render(&with(control, value));
                for index in 0..3 {
                    let [r, g, b] = pixel(&pixels, index);
                    assert!(
                        r.abs_diff(g) <= 1 && b.abs_diff(g) <= 1,
                        "{control:?} {value}"
                    );
                }
            }
        }
    }

    #[test]
    fn warmer_means_more_red_and_less_blue_and_tint_takes_green() {
        let film = negative(&[[0.2; 3]], [1.0; 3]);
        let [r, g, b] = pixel(&film.render(&with(Control::Temperature, 50)), 0);
        assert!(r > g && g > b, "{r} {g} {b}");
        let [r, g, b] = pixel(&film.render(&with(Control::Tint, 50)), 0);
        assert!(g < r && r == b, "{r} {g} {b}");
    }

    #[test]
    fn blown_areas_stay_white_under_a_white_balance_trim() {
        // The gains of a daylight and of a tungsten picture.
        for gains in [[2.2, 1.0, 1.6], [1.5, 1.0, 2.6]] {
            let film = negative(&[[1.0; 3]], gains);
            for control in [Control::Temperature, Control::Tint] {
                for value in [-100, -40, 40, 100] {
                    let white = pixel(&film.render(&with(control, value)), 0);
                    assert_eq!(white, [255; 3], "{gains:?} {control:?} {value}");
                }
            }
        }
    }

    #[test]
    fn highlights_and_shadows_move_their_own_end() {
        let film = negative(&[[0.01; 3], [0.8; 3]], [1.0; 3]);
        let neutral = film.render(&Develop::default());
        let highlights = film.render(&with(Control::Highlights, -100));
        assert_eq!(pixel(&highlights, 0), pixel(&neutral, 0));
        assert!(pixel(&highlights, 1)[0] < pixel(&neutral, 1)[0] - 30);
        let shadows = film.render(&with(Control::Shadows, 100));
        assert!(pixel(&shadows, 0)[0] > pixel(&neutral, 0)[0] + 5);
        assert_eq!(pixel(&shadows, 1), pixel(&neutral, 1));
    }

    #[test]
    fn a_reduced_negative_keeps_the_means() {
        let film = render::negative(
            &[[0.1; 3], [0.3; 3], [0.1; 3], [0.3; 3]],
            4,
            1,
            &camera([1.0; 3]),
            None,
        )
        .expect("negative");
        let small = film.reduced(2);
        assert_eq!(small.size(), [2, 1]);
        assert_eq!(pixel(&small.render(&Develop::default()), 1), [srgb(0.2); 3]);
    }

    #[test]
    fn values_are_kept_inside_their_range() {
        assert_eq!(Control::Exposure.stored(1.5), Some(150));
        assert_eq!(Control::Exposure.stored(5.01), None);
        assert_eq!(Control::Tint.stored(-100.0), Some(-100));
        assert_eq!(with(Control::Tint, 500).tint, 100);
    }
}
