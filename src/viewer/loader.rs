//! Full-resolution images for the viewer: decodes the current image and its neighbours
//! in the background, gives them the user's RAW settings and the chosen look and keeps
//! their textures ready.
//!
//! While a look may be wanted, the decoded pixels are kept beside each texture, so that
//! another look or strength never reads the file again. While the settings of the RAW file
//! on screen may change, its sensor data is held as well.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use egui::TextureHandle;
use parking_lot::Mutex;

use crate::develops::Settings;
use crate::library::listing::{FileId, ImageEntry};
use crate::media::MediaError;
use crate::media::develop::{Develop, Negative};
use crate::media::developed::DevelopedCache;
use crate::media::formats::Kind;
use crate::media::load::{self, DevelopSlot, Film, FullImage, Rendition, Source};
use crate::media::lut::Look;
use crate::media::orientation::Orientation;
use crate::media::pixels::Pixels;
use crate::media::probe::ShotInfo;
use crate::media::xmp::Rating;
use crate::repaint::Repaint;
use crate::texture;
use crate::workers::{self, WantedPool};

const WORKERS: usize = 3;
/// Texture side limit assumed until the graphics driver reports the real one.
const DEFAULT_MAX_SIDE: u32 = 16384;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct LoadKey {
    pub id: FileId,
    pub kind: Kind,
    pub rendition: Rendition,
}

impl LoadKey {
    pub fn new(entry: &ImageEntry, rendition: Rendition) -> Self {
        Self {
            id: entry.id.clone(),
            kind: entry.kind,
            // Only RAW files have two renditions; other files share one slot.
            rendition: match entry.kind {
                Kind::Raw => rendition,
                _ => Rendition::Preview,
            },
        }
    }
}

pub struct Loaded {
    pub texture: TextureHandle,
    pub original_size: [u32; 2],
    /// Orientation as stored in the file when it was loaded.
    pub orientation: Orientation,
    pub shot: ShotInfo,
    pub source: Source,
    pub cached: bool,
    /// The rating stored in the file when it was loaded.
    pub rating: Rating,
    pub load_ms: f32,
    /// Every frame of an animation with how long it shows, `texture` first; empty for a
    /// still picture.
    pub frames: Vec<(TextureHandle, Duration)>,
    /// The textures are smaller than the picture: a quick grade while the strength moves.
    pub reduced: bool,
}

impl Loaded {
    /// The frame shown `elapsed` after the animation started, its number, and how long
    /// it stays. A still picture is frame 0 for ever.
    pub fn frame_at(&self, elapsed: Duration) -> (&TextureHandle, usize, Option<Duration>) {
        let total: Duration = self.frames.iter().map(|(_, delay)| *delay).sum();
        if total.is_zero() {
            return (&self.texture, 0, None);
        }
        let mut left = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
        for (index, (texture, delay)) in self.frames.iter().enumerate() {
            if left < *delay {
                return (texture, index, Some(*delay - left));
            }
            left -= *delay;
        }
        (&self.texture, 0, None)
    }
}

/// The decoded pixels of a picture, every frame of an animation.
type Frames = Arc<Vec<Pixels>>;

enum Slot {
    Ready(Box<Held>),
    Failed(String),
}

struct Held {
    loaded: Loaded,
    /// The look the textures have.
    look: Option<Look>,
    /// The RAW settings the textures were made with.
    develop: Develop,
    /// The pixels before the look, and the settings they were made with.
    base: Option<(Develop, Frames)>,
    /// `base` scaled down for the quick grades.
    small: Option<Frames>,
    /// Rendered here from the sensor data rather than loaded.
    rendered: bool,
}

/// What the workers give a freshly decoded picture.
#[derive(Clone, Default)]
struct Grading {
    look: Option<Look>,
    /// Keep the ungraded pixels. Always so while there is a look.
    keep: bool,
    /// The LUT panel, with the RAW sliders, is open.
    panel: bool,
}

/// The sensor data of the RAW file on screen, held while its settings may change.
struct Darkroom {
    id: FileId,
    film: Result<Arc<Film>, String>,
    load_ms: f32,
    /// The negative scaled down for the quick renders.
    small: Option<Arc<Negative>>,
}

impl Darkroom {
    fn film_of(&self, id: &FileId) -> Option<&Arc<Film>> {
        self.film.as_ref().ok().filter(|_| self.id == *id)
    }
}

pub enum LoadState<'a> {
    Ready(&'a Loaded),
    Loading,
    Failed(&'a str),
}

struct Decoded {
    image: FullImage,
    load_ms: f32,
    look: Option<Look>,
    develop: Develop,
    ungraded: Option<Frames>,
}

/// What a picture is made from anew.
#[derive(Clone)]
enum Material {
    /// Its pixels before the look.
    Base(Frames),
    /// Its sensor data.
    Film(Arc<Film>),
}

impl Material {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Base(a), Self::Base(b)) => Arc::ptr_eq(a, b),
            (Self::Film(a), Self::Film(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// Another look or other settings for a picture.
#[derive(Clone)]
struct Regrade {
    key: LoadKey,
    look: Option<Look>,
    develop: Develop,
    /// Make a copy with about this long edge.
    long_edge: Option<u32>,
    source: Material,
    /// Reduced copies of the source made before.
    small_base: Option<Frames>,
    small_negative: Option<Arc<Negative>>,
    keep: bool,
}

impl PartialEq for Regrade {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.look == other.look
            && self.develop == other.develop
            && self.long_edge == other.long_edge
            && self.source.is(&other.source)
    }
}

impl Eq for Regrade {}

impl Hash for Regrade {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
        self.look.hash(state);
        self.develop.hash(state);
        self.long_edge.hash(state);
    }
}

struct Graded {
    frames: Vec<Pixels>,
    base: Option<Frames>,
    small_base: Option<Frames>,
    small_negative: Option<Arc<Negative>>,
}

type FilmResult = Result<(Arc<Film>, f32), String>;

pub struct FullLoader {
    pool: WantedPool<LoadKey, Result<Decoded, String>>,
    grader: WantedPool<Regrade, Result<Graded, String>>,
    films: WantedPool<LoadKey, FilmResult>,
    darkroom: Option<Darkroom>,
    settings: Settings,
    slots: HashMap<LoadKey, Slot>,
    max_side: Arc<AtomicU32>,
    grading: Arc<Mutex<Grading>>,
    /// The file wanted first, the one on screen.
    current: Option<FileId>,
    /// The file that was on screen when the look changed: until another is shown, it keeps
    /// its old look while the new one is made. Every other picture waits for the new look.
    held_over: Option<FileId>,
}

impl FullLoader {
    pub fn new(repaint: Repaint, developed: DevelopedCache, settings: Settings) -> Self {
        let worker_settings = settings.clone();
        let films = WantedPool::new(1, repaint.clone(), |key: &LoadKey| {
            let started = Instant::now();
            workers::guarded(|| film(&key.id.path))
                .map(|film| (Arc::new(film), started.elapsed().as_secs_f32() * 1000.0))
        });
        let max_side = Arc::new(AtomicU32::new(DEFAULT_MAX_SIDE));
        let worker_max_side = Arc::clone(&max_side);
        let grading = Arc::new(Mutex::new(Grading::default()));
        let worker_grading = Arc::clone(&grading);
        // Grading spreads over the processor's threads itself.
        let grader_max_side = Arc::clone(&max_side);
        let grader = WantedPool::new(1, repaint.clone(), move |job: &Regrade| {
            let max_side = grader_max_side.load(Ordering::Relaxed);
            workers::guarded(|| regrade(job, max_side).map_err(|error| error.to_string()))
        });
        let pool = WantedPool::new(WORKERS, repaint, move |key: &LoadKey| {
            let started = Instant::now();
            let max_side = worker_max_side.load(Ordering::Relaxed);
            let cache_key = key.id.cache_key();
            let slot = DevelopSlot {
                cache: &developed,
                key: &cache_key,
            };
            let grading = worker_grading.lock().clone();
            let develop = develop_of(&worker_settings, key);
            workers::guarded(|| {
                // Sensor data that takes no settings is shown as developed without them.
                if !develop.is_neutral()
                    && let Ok(film) = film(&key.id.path)
                {
                    return film
                        .image(&develop, max_side)
                        .map_err(|error| error.to_string());
                }
                load::load_full(&key.id.path, key.kind, key.rendition, max_side, Some(slot))
                    .map_err(|error| error.to_string())
            })
            .map(|mut image| {
                let ungraded = grading.keep.then(|| {
                    let empty = Pixels {
                        size: [0, 0],
                        channels: image.pixels.channels,
                        data: Vec::new(),
                    };
                    let mut frames = vec![std::mem::replace(&mut image.pixels, empty)];
                    frames.append(&mut image.later_frames);
                    let frames = Arc::new(frames);
                    let mut shown = shade(&frames, grading.look.as_ref()).into_iter();
                    if let Some(first) = shown.next() {
                        image.pixels = first;
                    }
                    image.later_frames = shown.collect();
                    frames
                });
                Decoded {
                    image,
                    load_ms: started.elapsed().as_secs_f32() * 1000.0,
                    look: grading.look.clone(),
                    develop,
                    ungraded,
                }
            })
        });
        Self {
            pool,
            grader,
            films,
            darkroom: None,
            settings,
            slots: HashMap::new(),
            max_side,
            grading,
            current: None,
            held_over: None,
        }
    }

    /// The look pictures are shown with.
    pub fn look(&self) -> Option<Look> {
        self.grading.lock().look.clone()
    }

    /// Sets the look, whether to keep ungraded pixels for another one to come, and whether
    /// the panel with the sliders is open.
    pub fn set_grading(&mut self, look: Option<Look>, keep: bool, panel: bool) {
        let mut grading = self.grading.lock();
        if grading.look != look {
            self.held_over.clone_from(&self.current);
        }
        *grading = Grading {
            keep: keep || look.is_some(),
            look,
            panel,
        };
    }

    /// Tells that the settings of the picture on screen changed.
    pub fn settings_changed(&mut self) {
        self.held_over.clone_from(&self.current);
    }

    /// Why the RAW file `id` takes no settings, if that is known to be so.
    pub fn no_film(&self, id: &FileId) -> Option<&str> {
        let darkroom = self.darkroom.as_ref().filter(|room| room.id == *id)?;
        darkroom.film.as_ref().err().map(String::as_str)
    }

    /// Declares which images are needed, most urgent first. Everything else is dropped.
    /// `live` is set while a slider is being moved: the image on screen is then made as a
    /// copy with about that long edge, and in full once the value rests.
    pub fn want(&mut self, keys: &[LoadKey], live: Option<u32>) {
        self.current = keys.first().map(|key| key.id.clone());
        if self.held_over != self.current {
            self.held_over = None;
        }
        self.slots.retain(|key, _| keys.contains(key));
        let grading = self.grading.lock().clone();

        // Sensor data is held for the file on screen only, and only while it is needed.
        let raw = keys.first().filter(|key| key.kind == Kind::Raw);
        let needed = raw.filter(|key| grading.panel || !self.settings.of(&key.id).is_neutral());
        if self.darkroom.as_ref().map(|room| &room.id) != needed.map(|key| &key.id) {
            self.darkroom = None;
        }
        let film_wanted = needed
            .filter(|_| self.darkroom.is_none())
            .map(|key| LoadKey {
                rendition: Rendition::Developed,
                ..key.clone()
            });
        self.films.set_wanted(film_wanted.into_iter().collect());

        let mut missing = Vec::new();
        let mut regrades = Vec::new();
        for key in keys {
            let on_screen = self.current.as_ref() == Some(&key.id);
            let develop = develop_of(&self.settings, key);
            let room = self
                .darkroom
                .as_ref()
                .filter(|_| on_screen && key.rendition == Rendition::Developed);
            let film = room.and_then(|room| room.film_of(&key.id));
            // With settings, the file on screen comes from its sensor data, unless that
            // turns out to take none.
            let from_film = on_screen && !develop.is_neutral() && self.no_film(&key.id).is_none();
            let regrade = |source: Material, held: Option<&Held>| Regrade {
                key: key.clone(),
                look: grading.look.clone(),
                develop,
                long_edge: live,
                source,
                small_base: held.and_then(|held| held.small.clone()),
                small_negative: room.and_then(|room| room.small.clone()),
                keep: grading.keep,
            };
            let Some(slot) = self.slots.get_mut(key) else {
                match film {
                    Some(film) if from_film => {
                        regrades.push(regrade(Material::Film(Arc::clone(film)), None));
                    }
                    None if from_film => {}
                    _ => missing.push(key.clone()),
                }
                continue;
            };
            let Slot::Ready(held) = slot else {
                continue;
            };
            if live.is_some() && !on_screen {
                continue;
            }
            let base = held
                .base
                .as_ref()
                .filter(|(made_with, _)| *made_with == develop);
            let stale = held.develop != develop || held.look != grading.look;
            let was_adjusted = held.rendered || !held.develop.is_neutral();
            if live.is_none() && develop.is_neutral() && was_adjusted {
                // Back at zero: load the developed picture as it is without settings.
                missing.push(key.clone());
            } else if stale || (held.loaded.reduced && live.is_none()) {
                match (base, film) {
                    (Some((_, base)), _) => {
                        regrades.push(regrade(Material::Base(Arc::clone(base)), Some(held)));
                    }
                    (None, Some(film)) => {
                        regrades.push(regrade(Material::Film(Arc::clone(film)), Some(held)));
                    }
                    // The sensor data is on its way.
                    (None, None) if from_film => {}
                    (None, None) => missing.push(key.clone()),
                }
            } else if grading.keep && base.is_none() && film.is_none() && !from_film {
                // Decoded when nothing had to be kept: read it once more.
                missing.push(key.clone());
            } else if !grading.keep && !held.loaded.reduced {
                held.base = None;
                held.small = None;
            }
        }
        self.pool.set_wanted(missing);
        self.grader.set_wanted(regrades);
    }

    /// Uploads finished images. Call once per frame, before [`Self::want`].
    pub fn poll(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side) as u32;
        self.max_side.store(max_side, Ordering::Relaxed);
        for (key, result) in self.pool.poll() {
            let slot = match result {
                Ok(decoded) => match upload(ctx, decoded, max_side) {
                    Ok(held) => Slot::Ready(Box::new(held)),
                    Err(error) => Slot::Failed(error.to_string()),
                },
                Err(message) => Slot::Failed(message),
            };
            self.slots.insert(key, slot);
        }
        for (key, result) in self.films.poll() {
            if self.current.as_ref() != Some(&key.id) {
                continue;
            }
            let (film, load_ms) = match result {
                Ok((film, load_ms)) => (Ok(film), load_ms),
                Err(reason) => (Err(reason), 0.0),
            };
            self.darkroom = Some(Darkroom {
                id: key.id,
                film,
                load_ms,
                small: None,
            });
        }
        for (job, result) in self.grader.poll() {
            self.take(ctx, job, result, max_side);
        }
    }

    /// Takes in a picture the grader made, if it is still the one wanted.
    fn take(
        &mut self,
        ctx: &egui::Context,
        job: Regrade,
        result: Result<Graded, String>,
        max_side: u32,
    ) {
        let look = self.look();
        let develop = develop_of(&self.settings, &job.key);
        // A quick copy may be a step behind the sliders; anything else must be current.
        let same_table = |a: &Option<Look>, b: &Option<Look>| match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.lut, &b.lut),
            (a, b) => a.is_none() && b.is_none(),
        };
        let current = job.look == look && job.develop == develop;
        if !current && !(job.long_edge.is_some() && same_table(&job.look, &look)) {
            return;
        }
        let held = match self.slots.get(&job.key) {
            Some(Slot::Ready(held)) => Some(held),
            Some(Slot::Failed(_)) => return,
            None => None,
        };
        let same_source = match &job.source {
            Material::Base(source) => held
                .and_then(|held| held.base.as_ref())
                .is_some_and(|(_, base)| Arc::ptr_eq(base, source)),
            Material::Film(source) => self
                .darkroom
                .as_ref()
                .and_then(|room| room.film_of(&job.key.id))
                .is_some_and(|film| Arc::ptr_eq(film, source)),
        };
        if !same_source {
            return;
        }
        let graded = match result {
            Ok(graded) => graded,
            Err(message) => {
                self.slots.insert(job.key, Slot::Failed(message));
                return;
            }
        };
        let full_edge = match &job.source {
            Material::Base(base) => base.first().map_or(0, Pixels::long_edge),
            Material::Film(film) => film.negative.long_edge().min(max_side),
        };
        let reduced = graded
            .frames
            .first()
            .is_some_and(|frame| frame.long_edge() < full_edge);
        let textures: Vec<TextureHandle> = graded
            .frames
            .into_iter()
            .map(|frame| texture::upload(ctx, "image", frame))
            .collect();
        let Some(first) = textures.first().cloned() else {
            return;
        };
        let held = match self.slots.entry(job.key) {
            Entry::Occupied(slot) => match slot.into_mut() {
                Slot::Ready(held) => held,
                Slot::Failed(_) => return,
            },
            Entry::Vacant(slot) => {
                let Material::Film(film) = &job.source else {
                    return;
                };
                let held = Box::new(Held {
                    loaded: Loaded {
                        texture: first.clone(),
                        original_size: film.negative.size(),
                        orientation: film.orientation,
                        shot: film.shot.clone(),
                        source: Source::RawDeveloped,
                        cached: false,
                        rating: film.rating,
                        load_ms: self.darkroom.as_ref().map_or(0.0, |room| room.load_ms),
                        frames: Vec::new(),
                        reduced,
                    },
                    look: None,
                    develop: job.develop,
                    base: None,
                    small: None,
                    rendered: true,
                });
                let Slot::Ready(held) = slot.insert(Slot::Ready(held)) else {
                    return;
                };
                held
            }
        };
        held.loaded.reduced = reduced;
        held.loaded.texture = first;
        for (slot, texture) in held.loaded.frames.iter_mut().zip(textures) {
            slot.0 = texture;
        }
        held.look = job.look;
        held.develop = job.develop;
        match job.source {
            Material::Base(_) => held.small = graded.small_base,
            Material::Film(_) => {
                held.rendered = true;
                if let Some(base) = graded.base {
                    held.base = Some((job.develop, base));
                    held.small = None;
                }
                if let Some(room) = &mut self.darkroom {
                    room.small = graded.small_negative;
                }
            }
        }
    }

    pub fn state(&self, key: &LoadKey) -> LoadState<'_> {
        match self.slots.get(key) {
            Some(Slot::Ready(held))
                if (held.look == self.grading.lock().look
                    && held.develop == develop_of(&self.settings, key))
                    || self.held_over.as_ref() == Some(&key.id) =>
            {
                LoadState::Ready(&held.loaded)
            }
            Some(Slot::Failed(message)) => LoadState::Failed(message),
            _ => LoadState::Loading,
        }
    }

    /// The decoded picture of `key`, whatever look it has.
    pub fn decoded(&self, key: &LoadKey) -> Option<&Loaded> {
        match self.slots.get(key) {
            Some(Slot::Ready(held)) => Some(&held.loaded),
            _ => None,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.pool.is_idle() && self.grader.is_idle() && self.films.is_idle()
    }
}

/// The settings that apply to the picture of `key`.
fn develop_of(settings: &Settings, key: &LoadKey) -> Develop {
    if key.kind == Kind::Raw && key.rendition == Rendition::Developed {
        settings.of(&key.id)
    } else {
        Develop::default()
    }
}

/// The sensor data of a RAW file, or why it takes no settings.
fn film(path: &std::path::Path) -> Result<Film, String> {
    match load::load_film(path) {
        Ok(Some(film)) => Ok(film),
        Ok(None) => Err("This sensor's data cannot be adjusted".to_owned()),
        Err(error) => Err(format!("Cannot be developed: {error}")),
    }
}

/// The frames as they are to be shown.
fn shade(frames: &[Pixels], look: Option<&Look>) -> Vec<Pixels> {
    frames
        .iter()
        .map(|frame| look.map_or_else(|| frame.clone(), |look| look.graded(frame)))
        .collect()
}

fn regrade(job: &Regrade, max_side: u32) -> Result<Graded, MediaError> {
    let mut graded = Graded {
        frames: Vec::new(),
        base: None,
        small_base: None,
        small_negative: None,
    };
    match (&job.source, job.long_edge) {
        (Material::Base(base), None) => graded.frames = shade(base, job.look.as_ref()),
        (Material::Base(base), Some(long_edge)) => {
            let full = base.first().map_or(0, Pixels::long_edge);
            let fits =
                |small: &&Frames| small.first().map(Pixels::long_edge) == Some(long_edge.min(full));
            let small = match job.small_base.as_ref().filter(fits) {
                Some(small) => Arc::clone(small),
                None => Arc::new(
                    base.iter()
                        .map(|frame| frame.fitted(long_edge))
                        .collect::<Result<Vec<_>, _>>()?,
                ),
            };
            graded.frames = shade(&small, job.look.as_ref());
            graded.small_base = Some(small);
        }
        (Material::Film(film), None) => {
            let pixels = film.negative.render(&job.develop).fit_within(max_side)?;
            let frames = Arc::new(vec![pixels]);
            graded.frames = shade(&frames, job.look.as_ref());
            graded.base = job.keep.then_some(frames);
        }
        (Material::Film(film), Some(long_edge)) => {
            let small = job
                .small_negative
                .clone()
                .unwrap_or_else(|| Arc::new(film.negative.reduced(long_edge)));
            let pixels = small.render(&job.develop).fit_within(max_side)?;
            graded.frames = shade(&[pixels], job.look.as_ref());
            graded.small_negative = Some(small);
        }
    }
    Ok(graded)
}

/// Puts a decoded image and the further frames of an animation on the graphics card.
fn upload(ctx: &egui::Context, decoded: Decoded, max_side: u32) -> Result<Held, MediaError> {
    let Decoded {
        image,
        load_ms,
        look,
        develop,
        ungraded,
    } = decoded;
    let texture = texture::upload(ctx, "image", image.pixels.fit_within(max_side)?);
    let mut textures = vec![texture.clone()];
    for frame in image.later_frames {
        textures.push(texture::upload(ctx, "frame", frame.fit_within(max_side)?));
    }
    let frames = if image.delays.len() == textures.len() && textures.len() > 1 {
        textures.into_iter().zip(image.delays).collect()
    } else {
        Vec::new()
    };
    let loaded = Loaded {
        texture,
        original_size: image.original_size,
        orientation: image.orientation,
        shot: image.shot,
        source: image.source,
        cached: image.cached,
        rating: image.rating,
        load_ms,
        frames,
        reduced: false,
    };
    Ok(Held {
        loaded,
        look,
        develop,
        base: ungraded.map(|frames| (develop, frames)),
        small: None,
        rendered: false,
    })
}
