//! The application: owns all state, turns input into commands and runs them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use egui::{
    Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, ViewportCommand, vec2,
};

use crate::command::{self, Command, Direction, Mode, Setting};
use crate::config::{self, ArrowAction, Config, WheelAction, WindowGeometry};
use crate::develops::DevelopStore;
use crate::draw;
use crate::filework::{Cut, Done, FileWorker, Job, Outcome};
use crate::gallery::{Gallery, GalleryContext, layout};
use crate::library::lister::{ListResult, Lister};
use crate::library::listing::{ImageEntry, SortOrder};
use crate::luts::LutShelf;
use crate::media::crop::{self, Area, Replaced};
use crate::media::develop::Develop;
use crate::media::developed::DevelopedCache;
use crate::media::formats::Kind;
use crate::media::load::{RawMode, Rendition, Source};
use crate::media::lut::Look;
use crate::media::orientation::Orientation;
use crate::media::pixels::{self, Channels};
use crate::media::rate::RateOutcome;
use crate::media::remove::Removal;
use crate::media::rotate::RotateOutcome;
use crate::media::xmp::{REJECTED, Rating};
use crate::orientations::Orientations;
use crate::ratings::Ratings;
use crate::repaint::Repaint;
use crate::script::{Action, Script};
use crate::theme;
use crate::thumbs::service::ThumbService;
use crate::thumbs::store::ThumbStore;
use crate::viewer::crop::to_area;
use crate::viewer::loader::{FullLoader, LoadState};
use crate::viewer::{Viewer, ViewerContext, panel};

const HEADER_HEIGHT: f32 = 44.0;
const TOAST_SECONDS: f64 = 2.2;
const MAX_BREADCRUMBS: usize = 5;
const DRAG_PICTURE_LONG_EDGE: u32 = 160;

pub struct Startup {
    /// Folder or file given on the command line.
    pub open: Option<PathBuf>,
    pub fullscreen: bool,
    pub script: Option<Script>,
    /// Print start-up timings to stderr.
    pub timing: bool,
    pub process_start: Instant,
}

struct Toast {
    text: String,
    /// Shown until this time; set when the toast is first drawn.
    until: Option<f64>,
}

/// A question that waits for the user's answer. Only its own keys work meanwhile.
enum Question {
    /// Whether to delete an image for good: its volume has no recycle bin.
    Remove(ImageEntry),
    /// Whether to save the crop of the viewed image before `then` leaves it.
    SaveCrop { name: String, then: Box<Command> },
}

/// What was last put on the clipboard.
enum Copied {
    Text(String),
    Image([u32; 2]),
}

struct Timing {
    process_start: Instant,
    first_frame_reported: bool,
    content_reported: bool,
}

pub struct App {
    config: Config,
    repaint: Repaint,
    thumbs: ThumbService,
    lister: Lister,
    loader: FullLoader,
    luts: LutShelf,
    /// The panel beside the viewer is open. Not kept between sessions.
    look_panel: bool,
    /// It was opened in fullscreen, where it is otherwise hidden.
    panel_over_fullscreen: bool,
    develops: DevelopStore,
    /// The photo last on screen, to see when another one comes.
    on_screen: Option<PathBuf>,
    /// The strength slider is being dragged.
    sliding: bool,
    developed: DevelopedCache,
    files: FileWorker,
    /// For the picture that follows the pointer while an image is dragged out.
    thumb_store: ThumbStore,
    /// The image to drag out of the window once this frame's commands have run.
    drag_out: Option<ImageEntry>,
    /// What was last given to Explorer, and which file.
    handed_over: Option<(String, PathBuf)>,
    /// The file last dragged out. Dropping it back onto this window does nothing.
    dragged_out: Option<PathBuf>,
    /// Where the pointer was when the system took the mouse for a drag. The release of
    /// the button never reaches the interface and is made up for from here.
    pointer_taken: Option<egui::Pos2>,
    orientations: Orientations,
    ratings: Ratings,
    gallery: Gallery,
    viewer: Option<Viewer>,
    fullscreen: bool,
    help: bool,
    settings: bool,
    question: Option<Question>,
    copied: Option<Copied>,
    /// Quit was asked for; the window closes once the file work is done.
    quitting: bool,
    toast: Option<Toast>,
    script: Option<Script>,
    timing: Option<Timing>,
    window: Option<WindowGeometry>,
    /// Window title last sent to the system.
    title: String,
}

impl App {
    /// Builds the app and starts loading before the window exists.
    pub fn new(startup: Startup) -> Self {
        let config = Config::load();
        let repaint = Repaint::default();
        let store = ThumbStore::open(&config::thumb_store_file());
        let developed = DevelopedCache::open(
            &config::developed_dir(),
            config::raw_cache_bytes(config.raw_cache_gb),
        );
        let (develops, unreadable) = DevelopStore::open(&config::develop_file(), repaint.clone());
        let mut app = Self {
            thumbs: ThumbService::new(store.clone(), repaint.clone()),
            lister: Lister::new(repaint.clone()),
            loader: FullLoader::new(repaint.clone(), developed.clone(), develops.settings()),
            panel_over_fullscreen: false,
            develops,
            on_screen: None,
            luts: LutShelf::new(repaint.clone()),
            look_panel: false,
            sliding: false,
            files: FileWorker::new(store.clone(), developed.clone(), repaint.clone()),
            developed,
            thumb_store: store,
            drag_out: None,
            handed_over: None,
            dragged_out: None,
            pointer_taken: None,
            orientations: Orientations::default(),
            ratings: Ratings::default(),
            gallery: Gallery::new(config.sort, config.thumb_scale, config.nested),
            viewer: None,
            fullscreen: startup.fullscreen,
            help: false,
            settings: false,
            question: None,
            copied: None,
            quitting: false,
            toast: None,
            script: startup.script,
            timing: startup.timing.then_some(Timing {
                process_start: startup.process_start,
                first_frame_reported: false,
                content_reported: false,
            }),
            window: config.window,
            title: String::new(),
            repaint,
            config,
        };
        if let Some(failure) = unreadable {
            app.say(failure);
        }
        let initial = startup.open.or_else(|| app.config.last_folder.clone());
        if let Some(path) = initial {
            app.open(&path);
            app.publish_wanted(None);
        }
        app
    }

    pub fn window_geometry(&self) -> Option<WindowGeometry> {
        self.window
    }

    pub fn starts_fullscreen(&self) -> bool {
        self.fullscreen
    }

    /// Brings the window to the front in the second pass, once it shows: a window opened from
    /// Explorer is expected in front. A scripted run stays in the background.
    fn prepare_window(&self, ctx: &egui::Context) {
        if ctx.cumulative_pass_nr() == 1 && self.script.is_none() {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// Connects background threads to the window so they can wake it.
    pub fn attach(&self, ctx: &egui::Context) {
        theme::apply(ctx);
        self.repaint.attach(ctx);
    }

    fn mode(&self) -> Mode {
        if self.question.is_some() {
            Mode::Confirm
        } else if self.viewer.is_some() {
            Mode::Viewer
        } else {
            Mode::Gallery
        }
    }

    fn is_idle(&self) -> bool {
        self.lister.is_idle()
            && self.thumbs.is_idle()
            && self.loader.is_idle()
            && self.luts.is_idle()
            && self.develops.is_idle()
            && self.developed.is_idle()
            && self.thumb_store.is_idle()
            && self.files.is_idle()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            until: None,
        });
    }

    fn open(&mut self, path: &Path) {
        if path.is_dir() {
            self.viewer = None;
            self.gallery.open(path, &mut self.lister);
            self.config.last_folder = Some(path.to_path_buf());
            return;
        }
        let entry = match ImageEntry::from_path(path) {
            Ok(entry) => entry,
            Err(error) => {
                self.say(format!("Cannot open {}: {error}", path.display()));
                return;
            }
        };
        let Some(folder) = path.parent() else { return };
        if self.gallery.folder.as_deref() == Some(folder)
            && let Some(images) = self.gallery.images_of(0)
            && let Some(index) = images.iter().position(|e| e.id.path == entry.id.path)
        {
            self.view(Viewer::new(images, index, Some(0), self.config.raw));
            return;
        }
        self.gallery.open(folder, &mut self.lister);
        self.config.last_folder = Some(folder.to_path_buf());
        let mut viewer = Viewer::new(Arc::from(vec![entry]), 0, None, self.config.raw);
        viewer.awaits_folder = true;
        self.view(viewer);
    }

    /// Shows `viewer` in place of the gallery.
    fn view(&mut self, mut viewer: Viewer) {
        viewer.settings = self.develops.settings();
        self.viewer = Some(viewer);
    }

    /// Whether the panel is beside the viewer. Fullscreen hides it unless it was opened
    /// there.
    fn panel_shown(&self) -> bool {
        self.look_panel && (!self.fullscreen || self.panel_over_fullscreen)
    }

    fn on_listing(&mut self, result: ListResult) {
        let Some(listed) = self.gallery.on_listing(result, &mut self.lister) else {
            return;
        };
        if let Some(viewer) = &mut self.viewer
            && let Some(roll) = &mut viewer.roll
            && *roll > listed.roll
        {
            *roll += listed.inserted;
        }
        if listed.roll == 0
            && let Some(viewer) = self.viewer.as_mut().filter(|v| v.awaits_folder)
            && let Some(images) = self.gallery.images_of(0)
        {
            viewer.adopt(images, 0);
        }
    }

    fn close_viewer(&mut self, ctx: &egui::Context) {
        if let Some(viewer) = self.viewer.take()
            && let Some(roll) = viewer.roll
        {
            self.gallery.select(roll, viewer.index);
        }
        self.set_fullscreen(ctx, false);
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        if self.fullscreen == fullscreen {
            return;
        }
        self.fullscreen = fullscreen;
        self.panel_over_fullscreen = false;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(fullscreen));
        // The system puts a window that was snapped to a screen edge back where it was
        // before the snap, so the place it had when it went fullscreen is set again.
        if !fullscreen && let Some(window) = self.window.filter(|window| !window.maximized) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(window.size.into()));
            if let Some(position) = window.position {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(position.into()));
            }
        }
    }

    /// Rotates the viewed or selected image clockwise by `quarter_turns`.
    fn rotate(&mut self, quarter_turns: u8) {
        let Some(entry) = self.target_entry() else {
            self.say("Select an image to rotate");
            return;
        };
        let from_loaded = self
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.shown(&self.loader))
            .map(|(loaded, _)| loaded.orientation);
        let from_file =
            from_loaded.or_else(|| self.thumbs.peek(&entry.id).map(|thumb| thumb.orientation));
        let Some(from_file) = from_file else {
            self.say("Image is still loading");
            return;
        };
        let rotated = self
            .orientations
            .effective(&entry.id.path, from_file)
            .rotated_cw(quarter_turns);
        self.orientations.set(entry.id.path.clone(), rotated);
        if let Some(viewer) = &mut self.viewer
            && viewer
                .current()
                .is_some_and(|current| current.id == entry.id)
        {
            viewer.rotate_crop(quarter_turns);
        }
        self.files.submit(entry, Job::Rotate(rotated));
    }

    /// Hands `entry`'s file to the system as a drag in progress, so it can be dropped into
    /// another program. Returns when the user has dropped it or given up.
    fn start_drag_out(&mut self, frame: &eframe::Frame, ctx: &egui::Context, entry: &ImageEntry) {
        self.dragged_out = Some(entry.id.path.clone());
        // A scripted run has no mouse button held: the system would drop the file at once,
        // wherever the real pointer happens to be.
        if self.script.is_some() {
            return;
        }
        let pointer = ctx.pointer_latest_pos().unwrap_or_default();
        let picture = self
            .thumb_store
            .get(&entry.id.cache_key())
            .and_then(|stored| drag_picture(&stored.jpeg))
            .unwrap_or_default();
        let started = drag::start_drag(
            frame,
            drag::DragItem::Files(vec![entry.id.path.clone()]),
            drag::Image::Raw(picture),
            |_, _| {},
            drag::Options::default(),
        );
        self.pointer_taken = Some(pointer);
        if let Err(error) = started {
            self.say(format!("Cannot drag {}: {error}", entry.name));
        }
    }

    /// Starts Explorer with `options` and the viewed or selected image's path. Without
    /// options Explorer opens the file in the program set for its type.
    fn hand_to_explorer(&mut self, done: &str, options: &[&str]) {
        let Some(entry) = self.target_entry() else {
            self.say("Select an image first");
            return;
        };
        self.handed_over = Some((done.to_owned(), entry.id.path.clone()));
        // A scripted run must not open windows on the screen of whoever sits at the computer.
        if self.script.is_some() {
            return;
        }
        let started = std::process::Command::new("explorer.exe")
            .args(options)
            .arg(&entry.id.path)
            .spawn();
        match started {
            Ok(_) => self.say(format!("{} \u{b7} {}", entry.name, done.to_lowercase())),
            Err(error) => self.say(format!("Cannot start Explorer: {error}")),
        }
    }

    /// The image a command about "this image" means: the viewed one, else the selected one.
    fn target_entry(&self) -> Option<ImageEntry> {
        match &self.viewer {
            Some(viewer) => viewer.current().cloned(),
            None => self.gallery.selected_entry().cloned(),
        }
    }

    /// The rating to show for `entry`: the one given in this session, else the file's.
    fn rating_of(&self, entry: &ImageEntry) -> Rating {
        let from_viewer = self
            .viewer
            .as_ref()
            .filter(|viewer| {
                viewer
                    .current()
                    .is_some_and(|current| current.id == entry.id)
            })
            .and_then(|viewer| viewer.shown(&self.loader))
            .map(|(loaded, _)| loaded.rating);
        let from_file = from_viewer
            .or_else(|| self.thumbs.peek(&entry.id).map(|thumb| thumb.rating))
            .unwrap_or(0);
        self.ratings.effective(&entry.id.path, from_file)
    }

    /// Rates the viewed or selected image. The mark shows at once; the file follows.
    fn rate(&mut self, rating: Rating) {
        let Some(entry) = self.target_entry() else {
            self.say("Select an image to rate");
            return;
        };
        self.ratings.set(entry.id.path.clone(), rating);
        self.files.submit(entry, Job::Rate(rating));
    }

    fn toggle_reject(&mut self) {
        let rejected = self
            .target_entry()
            .is_some_and(|entry| self.rating_of(&entry) == REJECTED);
        self.rate(if rejected { 0 } else { REJECTED });
    }

    fn remove(&mut self) {
        match self.target_entry() {
            Some(entry) => self.files.submit(entry, Job::Remove { permanently: false }),
            None => self.say("Select an image to delete"),
        }
    }

    /// The viewed image and what to cut out of its picture as shown: `area` of the whole.
    fn viewer_cut(&self, area: Rect) -> Option<(ImageEntry, Cut)> {
        let viewer = self.viewer.as_ref()?;
        let entry = viewer.current()?.clone();
        let (loaded, _) = viewer.shown(&self.loader)?;
        let rendition = match loaded.source {
            Source::RawDeveloped => Rendition::Developed,
            _ => Rendition::Preview,
        };
        let orientation = self
            .orientations
            .effective(&entry.id.path, loaded.orientation);
        let area = to_area(area);
        let look = self.loader.look();
        let develop = self.develop_of(&entry);
        Some((
            entry,
            Cut {
                rendition,
                orientation,
                area,
                develop,
                look,
            },
        ))
    }

    /// The RAW settings of `entry`, neutral for other files.
    fn develop_of(&self, entry: &ImageEntry) -> Develop {
        if entry.kind == Kind::Raw {
            self.develops.of(&entry.id)
        } else {
            Develop::default()
        }
    }

    /// Gives the viewed photo other RAW settings.
    fn develop(&mut self, change: impl FnOnce(&mut Develop)) {
        let Some(entry) = self.viewer.as_ref().and_then(Viewer::current) else {
            return;
        };
        if entry.kind != Kind::Raw {
            self.say("Only RAW files can be developed");
            return;
        }
        if let Some(reason) = self.loader.no_film(&entry.id) {
            let reason = reason.to_owned();
            self.say(reason);
            return;
        }
        let id = entry.id.clone();
        let mut settings = self.develops.of(&id);
        change(&mut settings);
        if settings != self.develops.of(&id) {
            self.develops.set(&id, settings);
            self.loader.settings_changed();
            if let Some(viewer) = &mut self.viewer {
                viewer.developing = self.sliding;
            }
        }
    }

    /// Why there is nothing for Save copy to write.
    fn nothing_to_save(&mut self) -> &'static str {
        match self.lut_file() {
            None => "Choose a LUT or adjust a RAW photo first \u{b7} D opens the panel",
            Some(_) if !self.config.lut_on => "The LUT is off \u{b7} V turns it on",
            Some(file) => match self.luts.table(&file) {
                None => "The LUT is still being read",
                Some(_) => "The LUT cannot be read \u{b7} choose another one",
            },
        }
    }

    /// Writes the viewed picture as shown, with its settings and the look, as a new file.
    fn save_copy(&mut self) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        let adjusted = viewer
            .current()
            .is_some_and(|entry| !self.develop_of(entry).is_neutral());
        if self.loader.look().is_none() && !adjusted {
            let reason = self.nothing_to_save();
            self.say(reason);
            return;
        }
        let Some(viewer) = &self.viewer else {
            return;
        };
        let area = viewer.crop().shown();
        let cropped = viewer.crop().applied.is_some();
        let Some((entry, cut)) = self.viewer_cut(area) else {
            self.say("Image is still loading");
            return;
        };
        self.files.submit(entry, Job::SaveCopy(cut));
        if cropped {
            self.with_viewer(Viewer::mark_crop_saved);
        }
    }

    /// The file of the chosen LUT.
    fn lut_file(&self) -> Option<PathBuf> {
        let folder = self.config.lut_folder.as_ref()?;
        Some(folder.join(self.config.lut.as_ref()?))
    }

    /// Gives the loader the look the settings ask for.
    fn publish_look(&mut self) {
        let panel = self.panel_shown();
        let mut keep = panel;
        let mut look = None;
        // Until a table is read, pictures show without it and are graded when it arrives.
        if let Some(file) = self.lut_file().filter(|_| self.config.lut_on) {
            match self.luts.table(&file) {
                Some(Ok(lut)) => {
                    look = Some(Look {
                        lut: Arc::clone(lut),
                        strength: self.config.lut_strength,
                    });
                }
                Some(Err(_)) => {}
                None => keep = true,
            }
        }
        self.loader.set_grading(look, keep, panel);
    }

    /// Writes the crop of the viewed image through `job`, cropping to the marked area first.
    fn save_crop(&mut self, job: fn(Cut) -> Job) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        viewer.apply_crop();
        let Some(area) = viewer.crop().applied else {
            self.say("Drag over the picture to mark an area first");
            return;
        };
        let Some((entry, cut)) = self.viewer_cut(area) else {
            self.say("Image is still loading");
            return;
        };
        self.files.submit(entry, job(cut));
        self.with_viewer(Viewer::mark_crop_saved);
    }

    /// Reads the viewed picture, or the selected one in the gallery, for the clipboard.
    fn copy_image(&mut self) {
        let job = match &self.viewer {
            Some(viewer) => self.viewer_cut(viewer.copy_area()),
            None => self.gallery.selected_entry().cloned().and_then(|entry| {
                let thumb = self.thumbs.peek(&entry.id)?;
                let orientation = self
                    .orientations
                    .effective(&entry.id.path, thumb.orientation);
                let rendition = match self.config.raw {
                    RawMode::Developed => Rendition::Developed,
                    RawMode::Embedded | RawMode::Auto => Rendition::Preview,
                };
                let area = Area::FULL;
                Some((
                    entry,
                    Cut {
                        rendition,
                        orientation,
                        area,
                        // The gallery shows pictures without settings or a look.
                        develop: Develop::default(),
                        look: None,
                    },
                ))
            }),
        };
        match job {
            Some((entry, cut)) => self.files.submit(entry, Job::Copy(cut)),
            None => self.say("Nothing to copy yet"),
        }
    }

    /// Puts text on the clipboard. A scripted run only notes it: the clipboard belongs to
    /// whoever sits at the computer.
    fn copy_text(&mut self, ctx: &egui::Context, text: String, what: &str) {
        if self.script.is_none() {
            ctx.copy_text(text.clone());
        }
        self.say(format!("{what} copied"));
        self.copied = Some(Copied::Text(text));
    }

    fn copy_picture(&mut self, ctx: &egui::Context, pixels: pixels::Pixels) {
        let [width, height] = pixels.size;
        if self.script.is_none() {
            let rgba = pixels.into_rgba();
            let size = [width as usize, height as usize];
            ctx.copy_image(egui::ColorImage::from_rgba_premultiplied(size, &rgba.data));
        }
        self.say(format!("Image copied \u{b7} {width}\u{d7}{height}"));
        self.copied = Some(Copied::Image([width, height]));
    }

    /// Whether `command` would leave a cropped picture that is not saved yet.
    fn leaves_unsaved_crop(&self, command: &Command) -> bool {
        let Some(viewer) = self.viewer.as_ref().filter(|v| v.crop().is_unsaved()) else {
            return false;
        };
        let steps = |delta: isize| !viewer.at_edge(delta) || self.gallery.nested;
        match command {
            Command::Next => steps(1),
            Command::Prev => steps(-1),
            Command::First => steps(-1),
            Command::Last => steps(1),
            Command::Arrow(direction) => {
                self.config.arrows == ArrowAction::Step
                    && match direction {
                        Direction::Left | Direction::Up => steps(-1),
                        Direction::Right | Direction::Down => steps(1),
                    }
            }
            Command::Open(_)
            | Command::OpenFolderDialog
            | Command::OpenImage { .. }
            | Command::Quit => true,
            Command::Escape => !self.help && !self.settings && viewer.crop().selection.is_none(),
            _ => false,
        }
    }

    /// Whether the window may close now: no crop would be lost, no file work cut short.
    fn may_close(&self) -> bool {
        let unsaved = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.crop().is_unsaved());
        !unsaved && self.files.is_idle()
    }

    fn on_file_done(&mut self, done: Done, ctx: &egui::Context) {
        let name = &done.entry.name;
        match (done.job, done.result) {
            (_, Ok(Outcome::Rotated(RotateOutcome::Saved))) => {
                self.say("Rotated \u{b7} saved in file");
            }
            (_, Ok(Outcome::Rotated(RotateOutcome::ViewOnly))) => {
                self.say("Rotated for this session \u{b7} file has no EXIF orientation");
            }
            (_, Ok(Outcome::Rated(RateOutcome::Saved))) => {}
            (_, Ok(Outcome::Rated(RateOutcome::Unsupported))) => {
                self.ratings.forget(&done.entry.id.path);
                self.say(format!(
                    "{name} \u{b7} this kind of file cannot hold a rating"
                ));
            }
            (_, Ok(Outcome::Removed(Removal::NeedsConsent))) => {
                self.question = Some(Question::Remove(done.entry));
            }
            (_, Ok(Outcome::CropSaved(path))) => {
                let saved = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                self.say(format!("Crop saved as {saved}"));
            }
            (_, Ok(Outcome::CopySaved(path))) => {
                let saved = path.file_name().unwrap_or(path.as_os_str());
                self.say(format!("Copy saved as {}", saved.to_string_lossy()));
            }
            (_, Ok(Outcome::Overwritten { entry, original })) => {
                self.say(match original {
                    Replaced::Recycled => {
                        format!("{name} saved \u{b7} the original is in the recycle bin")
                    }
                    Replaced::Overwritten => {
                        format!("{name} saved \u{b7} the original is replaced")
                    }
                });
                self.orientations
                    .set(entry.id.path.clone(), Orientation::NORMAL);
                self.gallery.replace_image(entry.clone());
                self.with_viewer(|viewer| viewer.replace_entry(entry));
            }
            (_, Ok(Outcome::Picture(pixels))) => self.copy_picture(ctx, pixels),
            (_, Ok(Outcome::Removed(removal))) => {
                self.say(match removal {
                    Removal::Recycled => format!("{name} \u{b7} moved to the recycle bin"),
                    _ => format!("{name} \u{b7} deleted"),
                });
                self.forget(&done.entry, ctx);
            }
            (Job::Rotate(_), Err(error)) => self.say(format!("Rotation not saved: {error}")),
            (Job::Rate(_), Err(error)) => {
                self.ratings.forget(&done.entry.id.path);
                self.say(format!("Rating not saved: {error}"));
            }
            (Job::Remove { .. }, Err(error)) => self.say(format!("{name} not deleted: {error}")),
            (Job::SaveCrop(_) | Job::Overwrite(_), Err(error)) => {
                let path = &done.entry.id.path;
                self.with_viewer(|viewer| viewer.mark_crop_unsaved(path));
                self.say(format!("{name} \u{b7} crop not saved: {error}"));
            }
            (Job::SaveCopy(_), Err(error)) => {
                let path = &done.entry.id.path;
                self.with_viewer(|viewer| viewer.mark_crop_unsaved(path));
                self.say(format!("{name} \u{b7} copy not saved: {error}"));
            }
            (Job::Copy(_), Err(error)) => self.say(format!("Image not copied: {error}")),
        }
    }

    /// Takes a removed image out of the gallery and the viewer.
    fn forget(&mut self, entry: &ImageEntry, ctx: &egui::Context) {
        let removed = self.gallery.remove_image(&entry.id.path);
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let remaining = removed.and_then(|(roll, index)| {
            let images = self.gallery.images_of(roll)?;
            (viewer.roll == Some(roll) && !images.is_empty()).then_some((images, index))
        });
        let shows_removed = viewer
            .current()
            .is_some_and(|current| current.id.path == entry.id.path);
        match remaining {
            Some((images, index)) => viewer.after_removal(images, index),
            None if shows_removed || removed.is_some_and(|(roll, _)| viewer.roll == Some(roll)) => {
                self.close_viewer(ctx);
            }
            None => {}
        }
    }

    fn run(&mut self, command: Command, ctx: &egui::Context) {
        let answers = matches!(
            command,
            Command::Accept | Command::Discard | Command::Escape
        );
        if self.question.is_some() && !answers {
            return;
        }
        if self.question.is_none() && self.leaves_unsaved_crop(&command) {
            let name = self
                .viewer
                .as_ref()
                .and_then(Viewer::current)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            self.question = Some(Question::SaveCrop {
                name,
                then: Box::new(command),
            });
            return;
        }
        match command {
            Command::Open(path) => self.open(&path),
            Command::OpenFolderDialog => {
                let mut dialog = rfd::FileDialog::new();
                if let Some(folder) = &self.gallery.folder {
                    dialog = dialog.set_directory(folder);
                }
                if let Some(folder) = dialog.pick_folder() {
                    self.open(&folder);
                }
            }
            Command::GoParent => {
                let parent = self
                    .gallery
                    .folder
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf);
                if let Some(parent) = parent {
                    self.open(&parent);
                }
            }
            Command::Refresh => self.gallery.refresh(&mut self.lister),
            Command::Select(direction) => self.gallery.move_selection(direction, 1),
            Command::SelectPage(direction) => {
                self.gallery.move_selection(direction, layout::PAGE_ROWS);
            }
            Command::SelectFirst => self.gallery.select_end(false),
            Command::SelectLast => self.gallery.select_end(true),
            Command::OpenSelected => {
                if let Some((roll, index)) = self.gallery.selection {
                    self.run(Command::OpenImage { roll, index }, ctx);
                }
            }
            Command::OpenImage { roll, index } => {
                if let Some(images) = self.gallery.images_of(roll) {
                    self.gallery.select(roll, index);
                    self.view(Viewer::new(images, index, Some(roll), self.config.raw));
                }
            }
            Command::ToggleRoll(roll) => self.gallery.toggle_roll(roll),
            Command::SelectImage { roll, index } => self.gallery.select(roll, index),
            Command::OpenExternally => self.hand_to_explorer("Opened in the default app", &[]),
            Command::ShowInFolder => self.hand_to_explorer("Shown in its folder", &["/select,"]),
            Command::DragOut { roll, index } => {
                if let Some(entry) = self
                    .gallery
                    .images_of(roll)
                    .and_then(|images| images.get(index).cloned())
                {
                    self.gallery.select(roll, index);
                    self.drag_out = Some(entry);
                }
            }
            Command::ToggleAllRolls => self.gallery.toggle_all(),
            Command::ToggleNested => self.apply(Setting::Nested(!self.gallery.nested)),
            Command::ScaleThumbs(factor) => self.set_thumb_scale(self.gallery.thumb_scale * factor),
            Command::CycleThumbSize => self.apply(Setting::ThumbSize(layout::next_thumb_size(
                self.gallery.thumb_scale,
            ))),
            Command::CycleSort => self.apply(Setting::Sort(self.gallery.sort.next())),
            Command::Next => self.step_viewer(1),
            Command::Prev => self.step_viewer(-1),
            Command::First => self.with_viewer(|viewer| viewer.go_to(0)),
            Command::Last => self.with_viewer(|viewer| viewer.go_to(usize::MAX)),
            Command::Arrow(direction) => match (self.config.arrows, direction) {
                (ArrowAction::Move, _) => self.with_viewer(|viewer| viewer.pan_step(direction)),
                (ArrowAction::Step, Direction::Left | Direction::Up) => self.step_viewer(-1),
                (ArrowAction::Step, Direction::Right | Direction::Down) => self.step_viewer(1),
            },
            Command::ZoomIn => self.with_viewer(|viewer| viewer.zoom_step(true)),
            Command::ZoomOut => self.with_viewer(|viewer| viewer.zoom_step(false)),
            Command::ZoomFit => self.with_viewer(Viewer::zoom_fit),
            Command::ZoomActual => self.with_viewer(Viewer::zoom_actual),
            Command::CycleRawMode => self.apply(Setting::Raw(self.config.raw.next())),
            Command::CycleRawCache => self.apply(Setting::RawCache(config::next_raw_cache_size(
                self.config.raw_cache_gb,
            ))),
            Command::ClearCaches => {
                self.thumb_store.clear();
                self.developed.clear();
                self.say("Thumbnail and RAW caches cleared");
            }
            Command::Set(setting) => self.apply(setting),
            Command::ToggleLookPanel => {
                self.look_panel = !self.panel_shown();
                self.panel_over_fullscreen = self.look_panel && self.fullscreen;
                self.sliding = false;
                if self.look_panel {
                    self.develops.refresh();
                    if let Some(folder) = &self.config.lut_folder {
                        self.luts.list(folder);
                    }
                }
            }
            Command::Develop(control, value) => {
                self.develop(|settings| settings.set(control, value));
            }
            Command::ResetDevelop => self.develop(|settings| *settings = Develop::default()),
            Command::ToggleLut => match self.config.lut {
                Some(_) => self.apply(Setting::LutOn(!self.config.lut_on)),
                None => self.say("Choose a LUT first \u{b7} D opens the panel"),
            },
            Command::ChooseLutFolder => {
                let mut dialog = rfd::FileDialog::new();
                if let Some(folder) = &self.config.lut_folder {
                    dialog = dialog.set_directory(folder);
                }
                if let Some(folder) = dialog.pick_folder() {
                    self.apply(Setting::LutFolder(folder));
                }
            }
            Command::SaveCopy => self.save_copy(),
            Command::ToggleInfo => self.apply(Setting::Info(!self.config.show_info)),
            Command::ToggleWheelAction => self.apply(Setting::Wheel(self.config.wheel.toggled())),
            Command::ToggleArrowAction => {
                self.apply(Setting::Arrows(self.config.arrows.toggled()));
            }
            Command::ToggleHelp => {
                self.help = !self.help;
                self.settings = false;
            }
            Command::ToggleSettings => {
                self.settings = !self.settings;
                self.help = false;
            }
            Command::RotateCw => self.rotate(1),
            Command::RotateCcw => self.rotate(3),
            Command::Rotate180 => self.rotate(2),
            Command::ToggleFullscreen => self.set_fullscreen(ctx, !self.fullscreen),
            Command::Rate(stars) => self.rate(stars),
            Command::ToggleReject => self.toggle_reject(),
            Command::Remove => self.remove(),
            Command::Crop => {
                if !self.viewer.as_mut().is_some_and(Viewer::apply_crop) {
                    self.say("Drag over the picture to mark an area first");
                }
            }
            Command::CropRatio(ratio) => self.with_viewer(|viewer| viewer.set_ratio(ratio)),
            Command::SaveCrop => self.save_crop(Job::SaveCrop),
            Command::Overwrite => {
                let fits = self
                    .viewer
                    .as_ref()
                    .and_then(Viewer::current)
                    .is_some_and(|entry| crop::can_overwrite(&entry.id.path, entry.kind));
                if fits {
                    self.save_crop(Job::Overwrite);
                } else {
                    self.say("Only JPEG and PNG files can be replaced \u{b7} Ctrl+Shift+S saves the crop as a new file");
                }
            }
            Command::ResetCrop => self.with_viewer(Viewer::reset_crop),
            Command::CopyImage => self.copy_image(),
            Command::CopyPath => match self.target_entry() {
                Some(entry) => self.copy_text(ctx, entry.id.path.display().to_string(), "Path"),
                None => self.say("Select an image first"),
            },
            Command::CopyName => match self.target_entry() {
                Some(entry) => self.copy_text(ctx, entry.name, "File name"),
                None => self.say("Select an image first"),
            },
            Command::Accept => match self.question.take() {
                Some(Question::Remove(entry)) => {
                    self.files.submit(entry, Job::Remove { permanently: true });
                }
                Some(Question::SaveCrop { then, .. }) => {
                    self.save_crop(Job::SaveCrop);
                    self.run(*then, ctx);
                }
                None => {}
            },
            Command::Discard => match self.question.take() {
                Some(Question::SaveCrop { then, .. }) => {
                    self.with_viewer(Viewer::reset_crop);
                    self.run(*then, ctx);
                }
                Some(Question::Remove(_)) | None => {}
            },
            Command::Escape => {
                let marked = self
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.crop().selection.is_some());
                if self.question.is_some() {
                    self.question = None;
                } else if self.help || self.settings {
                    self.help = false;
                    self.settings = false;
                } else if marked {
                    self.with_viewer(Viewer::clear_selection);
                } else if self.viewer.is_some() {
                    self.close_viewer(ctx);
                } else {
                    self.set_fullscreen(ctx, false);
                }
            }
            Command::Quit => self.quitting = true,
        }
    }

    /// Moves to the neighbouring image. With nested folders shown, the end of a roll
    /// leads into the next roll that has images.
    fn step_viewer(&mut self, delta: isize) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let beyond = viewer
            .roll
            .filter(|_| self.gallery.nested && viewer.at_edge(delta))
            .and_then(|roll| self.gallery.neighbour_roll(roll, delta))
            .and_then(|roll| Some((roll, self.gallery.images_of(roll)?)));
        match beyond {
            Some((roll, images)) => viewer.enter_roll(images, roll, delta),
            None => viewer.step(delta),
        }
    }

    fn with_viewer(&mut self, action: impl FnOnce(&mut Viewer)) {
        if let Some(viewer) = &mut self.viewer {
            action(viewer);
        }
    }

    /// Gives one setting a value: the only place settings change.
    fn apply(&mut self, setting: Setting) {
        match setting {
            Setting::Wheel(wheel) => {
                self.config.wheel = wheel;
                self.say(match wheel {
                    WheelAction::Zoom => "Wheel zooms \u{b7} Ctrl+Wheel steps",
                    WheelAction::Step => "Wheel steps \u{b7} Ctrl+Wheel zooms",
                });
            }
            Setting::Arrows(arrows) => self.config.arrows = arrows,
            Setting::Raw(raw) => {
                self.config.raw = raw;
                self.with_viewer(|viewer| viewer.raw_mode = raw);
                self.say(format!("RAW \u{b7} {}", raw.label()));
            }
            Setting::RawCache(gigabytes) => {
                self.config.raw_cache_gb = gigabytes;
                self.developed
                    .set_budget(config::raw_cache_bytes(gigabytes));
            }
            Setting::Info(show) => self.config.show_info = show,
            Setting::Nested(nested) => {
                self.gallery.set_nested(nested, &mut self.lister);
                self.config.nested = nested;
                self.say(if nested {
                    "All nested subfolders"
                } else {
                    "Direct subfolders only"
                });
            }
            Setting::ThumbSize(scale) => self.set_thumb_scale(scale),
            Setting::Sort(sort) => {
                self.gallery.set_sort(sort);
                self.config.sort = sort;
            }
            Setting::LutFolder(folder) => {
                self.luts.list(&folder);
                // A name chosen in another folder means another file here.
                if self.config.lut_folder.as_ref() != Some(&folder) {
                    self.config.lut = None;
                }
                self.config.lut_folder = Some(folder);
            }
            Setting::Lut(name) => {
                self.config.lut_on |= name.is_some();
                self.config.lut = name;
                if let Some(file) = self.lut_file() {
                    self.luts.retry(&file);
                }
            }
            Setting::LutStrength(strength) => self.config.lut_strength = strength.min(100),
            Setting::LutOn(on) => {
                self.config.lut_on = on;
                self.say(if on { "LUT on" } else { "LUT off" });
            }
        }
    }

    fn set_thumb_scale(&mut self, scale: f32) {
        let scale = scale.clamp(config::MIN_THUMB_SCALE, config::MAX_THUMB_SCALE);
        self.gallery.thumb_scale = scale;
        self.config.thumb_scale = scale;
    }

    /// Tells the loader which full-size images the current view needs, and how they look.
    fn publish_wanted(&mut self, live: Option<u32>) {
        self.publish_look();
        let shown = self
            .viewer
            .as_ref()
            .and_then(Viewer::current)
            .map(|entry| entry.id.path.clone());
        if shown != self.on_screen {
            // Another running rawv may have settings for it by now.
            if shown.is_some() {
                self.develops.refresh();
            }
            self.on_screen = shown;
        }
        // Written when a slider comes to rest, not with every step of a drag.
        if live.is_none() {
            self.develops.save();
            if let Some(viewer) = &mut self.viewer {
                viewer.developing = false;
            }
        }
        let wanted = self
            .viewer
            .as_ref()
            .map(|viewer| viewer.wanted(&self.loader))
            .unwrap_or_default();
        self.loader.want(&wanted, live);
    }

    fn track_window(&mut self, ctx: &egui::Context) {
        if self.fullscreen {
            return;
        }
        let geometry = ctx.input(|input| {
            let viewport = input.viewport();
            let special =
                viewport.fullscreen.unwrap_or(false) || viewport.minimized.unwrap_or(false);
            let maximized = viewport.maximized.unwrap_or(false);
            match (special, viewport.inner_rect, viewport.outer_rect) {
                (false, Some(inner), outer) => {
                    Some((inner.size(), outer.map(|o| o.min), maximized))
                }
                _ => None,
            }
        });
        if let Some((size, position, maximized)) = geometry {
            let previous = self.window;
            self.window = Some(if maximized {
                WindowGeometry {
                    maximized: true,
                    ..previous.unwrap_or(WindowGeometry {
                        size: [size.x, size.y],
                        position: None,
                        maximized,
                    })
                }
            } else {
                WindowGeometry {
                    size: [size.x, size.y],
                    position: position.map(|p| [p.x, p.y]),
                    maximized: false,
                }
            });
        }
    }

    /// Names the viewed image or open folder in the window title.
    fn update_title(&mut self, ctx: &egui::Context) {
        let subject = match &self.viewer {
            Some(viewer) => viewer.current().map(|entry| entry.name.clone()),
            None => self
                .gallery
                .folder
                .as_ref()
                .map(|folder| folder.to_string_lossy().into_owned()),
        };
        let title =
            subject.map_or_else(|| "rawv".to_owned(), |subject| format!("rawv - {subject}"));
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn report_timing(&mut self) {
        let content_ready = match &self.viewer {
            Some(viewer) => matches!(viewer.final_state(&self.loader), LoadState::Ready(_)),
            None => self.gallery.folder.is_some() && self.lister.is_idle() && self.thumbs.is_idle(),
        };
        let Some(timing) = &mut self.timing else {
            return;
        };
        let elapsed = timing.process_start.elapsed().as_secs_f64() * 1000.0;
        if !timing.first_frame_reported {
            timing.first_frame_reported = true;
            eprintln!("timing first-frame {elapsed:.0} ms");
        } else if !timing.content_reported && content_ready {
            timing.content_reported = true;
            eprintln!("timing content-ready {elapsed:.0} ms");
        }
    }

    /// Appends the observable app state as one JSON line. Used by scripted runs.
    fn dump_state(&self, path: &Path) {
        use std::io::Write;
        let viewer = self.viewer.as_ref().map(|viewer| {
            let entry = viewer.current();
            let loaded = match viewer.final_state(&self.loader) {
                LoadState::Ready(loaded) => Some(loaded),
                _ => None,
            };
            let orientation = entry.zip(loaded).map(|(entry, loaded)| {
                self.orientations
                    .effective(&entry.id.path, loaded.orientation)
                    .to_exif()
            });
            serde_json::json!({
                "index": viewer.index,
                "roll": viewer.roll,
                "total": viewer.images.len(),
                "name": entry.map(|entry| entry.name.clone()),
                "raw_mode": format!("{:?}", viewer.raw_mode),
                "zoom_percent": viewer.zoom_percent(),
                "pan": viewer.pan_offset(),
                "loaded": loaded.is_some(),
                "source": loaded.map(|loaded| format!("{:?}", loaded.source)),
                "cached": loaded.map(|loaded| loaded.cached),
                "size": loaded.map(|loaded| loaded.original_size),
                "load_ms": loaded.map(|loaded| loaded.load_ms),
                "frames": loaded.map(|loaded| loaded.frames.len().max(1)),
                "frame": viewer.shown_frame(),
                "orientation": orientation,
                "rating": entry.map(|entry| self.rating_of(entry)),
                "crop": self.crop_state(viewer),
                "full_resolution": loaded.is_some_and(|loaded| !loaded.reduced),
            })
        });
        let rolls: Vec<serde_json::Value> = self
            .gallery
            .rolls
            .iter()
            .map(|roll| {
                serde_json::json!({
                    "title": roll.title,
                    "trail": roll.trail,
                    "expanded": roll.expanded,
                    "images": roll.images().len(),
                    "first": roll.images().first().map(|entry| entry.name.clone()),
                })
            })
            .collect();
        let selected_orientation = self.gallery.selected_entry().and_then(|entry| {
            let thumb = self.thumbs.peek(&entry.id)?;
            Some(
                self.orientations
                    .effective(&entry.id.path, thumb.orientation)
                    .to_exif(),
            )
        });
        let state = serde_json::json!({
            "mode": format!("{:?}", self.mode()),
            "folder": self.gallery.folder,
            "fullscreen": self.fullscreen,
            "window": self.window.map(|window| (window.position, window.size, window.maximized)),
            "help": self.help,
            "settings": self.settings,
            "confirm_remove": match &self.question {
                Some(Question::Remove(entry)) => Some(entry.name.clone()),
                _ => None,
            },
            "save_crop_question": match &self.question {
                Some(Question::SaveCrop { name, .. }) => Some(name.clone()),
                _ => None,
            },
            "copied": match &self.copied {
                Some(Copied::Text(text)) => serde_json::json!({ "text": text }),
                Some(Copied::Image(size)) => serde_json::json!({ "image": size }),
                None => serde_json::Value::Null,
            },
            "dragged_out": self.dragged_out,
            "handed_over": self.handed_over,
            "show_info": self.config.show_info,
            "toast": self.toast.as_ref().map(|toast| toast.text.clone()),
            "selection": self.gallery.selection,
            "selected_orientation": selected_orientation,
            "selected_rating": self.gallery.selected_entry().map(|entry| self.rating_of(entry)),
            "thumb_scale": self.gallery.thumb_scale,
            "sort": format!("{:?}", self.gallery.sort),
            "nested": self.gallery.nested,
            "wheel": format!("{:?}", self.config.wheel),
            "arrows": format!("{:?}", self.config.arrows),
            "raw": format!("{:?}", self.config.raw),
            "rolls": rolls,
            "lut": {
                "name": self.config.lut,
                "strength": self.config.lut_strength,
                "on": self.config.lut_on,
                "active": self.loader.look().is_some(),
                "panel": self.panel_shown(),
                "files": self.luts.names(),
            },
            "develop": self.viewer.as_ref().and_then(Viewer::current).map(|entry| {
                serde_json::json!({
                    "settings": self.develop_of(entry),
                    "unavailable": match entry.kind {
                        Kind::Raw => self.loader.no_film(&entry.id),
                        _ => Some("Only RAW files can be developed"),
                    },
                })
            }),
            "viewer": viewer,
        });
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| writeln!(file, "{state}"));
        if let Err(error) = written {
            eprintln!("dump {} failed: {error}", path.display());
        }
    }

    /// The marks on the viewed picture, for scripted runs: shares of the whole picture and,
    /// for the crop, the pixels of the picture as shown.
    fn crop_state(&self, viewer: &Viewer) -> serde_json::Value {
        let crop = viewer.crop();
        let corners = |rect: Rect| [rect.min.x, rect.min.y, rect.max.x, rect.max.y];
        let shown_size =
            viewer
                .current()
                .zip(viewer.shown(&self.loader))
                .map(|(entry, (loaded, _))| {
                    let orientation = self
                        .orientations
                        .effective(&entry.id.path, loaded.orientation);
                    let [width, height] = loaded.original_size;
                    let size = orientation.display_size([width as f32, height as f32]);
                    [size[0] as u32, size[1] as u32]
                });
        let applied_pixels = crop
            .applied
            .zip(shown_size)
            .map(|(applied, size)| to_area(applied).pixels(size));
        serde_json::json!({
            "ratio": viewer.ratio_label(),
            "upright": viewer.is_tall(),
            "selection": crop.marked().map(corners),
            "applied": crop.applied.map(corners),
            "applied_pixels": applied_pixels,
            "saved": crop.saved,
        })
    }

    fn header(&self, ui: &mut Ui) -> Vec<Command> {
        let mut commands = Vec::new();
        let frame = egui::Frame::new()
            .fill(theme::HEADER)
            .inner_margin(egui::Margin::symmetric(16, 0));
        egui::Panel::top("header")
            .exact_size(HEADER_HEIGHT)
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if theme::button(ui, "+", theme::INK, "Open folder (O)") {
                        commands.push(Command::OpenFolderDialog);
                    }
                    ui.add_space(4.0);
                    if let Some(folder) = &self.gallery.folder {
                        commands.extend(breadcrumbs(ui, folder));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, "Settings", theme::INK, "Settings (,)") {
                            commands.push(Command::ToggleSettings);
                        }
                        let all = "Expand / collapse all rolls (A)";
                        if header_icon_button(ui, theme::INK, all, draw::expand_all_icon) {
                            commands.push(Command::ToggleAllRolls);
                        }
                        let nested_color = if self.gallery.nested {
                            theme::ACCENT
                        } else {
                            theme::INK
                        };
                        let nested = "Rolls for all nested subfolders, not only direct ones (N)";
                        if header_icon_button(ui, nested_color, nested, draw::subfolders_icon) {
                            commands.push(Command::ToggleNested);
                        }
                        let size = layout::thumb_size_index(self.gallery.thumb_scale);
                        let tooltip = format!("Thumbnail size {} (T)", layout::THUMB_SIZES[size].0);
                        let per_row = layout::THUMB_SIZES.len() - size;
                        if header_icon_button(ui, theme::INK, &tooltip, |painter, square, color| {
                            draw::thumb_size_icon(painter, square, color, per_row);
                        }) {
                            commands.push(Command::CycleThumbSize);
                        }
                        let sort = self.gallery.sort;
                        let tooltip = format!("Sort: {} (S)", sort.label());
                        let (by_date, descending) = match sort {
                            SortOrder::NameAscending => (false, false),
                            SortOrder::NameDescending => (false, true),
                            SortOrder::DateAscending => (true, false),
                            SortOrder::DateDescending => (true, true),
                        };
                        if header_icon_button(ui, theme::INK, &tooltip, |painter, square, color| {
                            draw::sort_icon(painter, square, color, by_date, descending);
                        }) {
                            commands.push(Command::CycleSort);
                        }
                    });
                });
                let rect = ui.max_rect().expand2(vec2(16.0, 0.0));
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0, theme::BORDER),
                );
            });
        commands
    }

    /// The settings as rows of name, current value and key. Clicking a value changes it.
    fn settings_panel(&self, ctx: &egui::Context) -> Vec<Command> {
        let choice = |current: Setting, options: Vec<(String, Setting)>| SettingControl::Choice {
            current,
            options,
        };
        let listed = |values: &[(&str, Setting)]| {
            values
                .iter()
                .map(|(label, setting)| ((*label).to_owned(), setting.clone()))
                .collect::<Vec<_>>()
        };
        let size = layout::THUMB_SIZES[layout::thumb_size_index(self.gallery.thumb_scale)].1;
        let everywhere = vec![
            SettingRow {
                name: "Mouse wheel in viewer",
                key: "W",
                control: choice(
                    Setting::Wheel(self.config.wheel),
                    WheelAction::ALL
                        .iter()
                        .map(|wheel| (wheel.label().to_owned(), Setting::Wheel(*wheel)))
                        .collect(),
                ),
            },
            SettingRow {
                name: "Arrow keys in viewer",
                key: "",
                control: choice(
                    Setting::Arrows(self.config.arrows),
                    ArrowAction::ALL
                        .iter()
                        .map(|arrows| (arrows.label().to_owned(), Setting::Arrows(*arrows)))
                        .collect(),
                ),
            },
            SettingRow {
                name: "RAW files",
                key: "P",
                control: choice(
                    Setting::Raw(self.config.raw),
                    RawMode::ALL
                        .iter()
                        .map(|raw| (raw.label().to_owned(), Setting::Raw(*raw)))
                        .collect(),
                ),
            },
            SettingRow {
                name: "Developed RAW cache",
                key: "",
                control: choice(
                    Setting::RawCache(self.config.raw_cache_gb),
                    config::RAW_CACHE_SIZES_GB
                        .iter()
                        .map(|size| (config::raw_cache_label(*size), Setting::RawCache(*size)))
                        .collect(),
                ),
            },
            SettingRow {
                name: "Thumbnail and RAW caches",
                key: "",
                control: SettingControl::Action("Clear", Command::ClearCaches),
            },
            SettingRow {
                name: "Info line in viewer",
                key: "I",
                control: choice(
                    Setting::Info(self.config.show_info),
                    listed(&[("On", Setting::Info(true)), ("Off", Setting::Info(false))]),
                ),
            },
        ];
        let gallery_only = vec![
            SettingRow {
                name: "Subfolders as rolls",
                key: "N",
                control: choice(
                    Setting::Nested(self.gallery.nested),
                    listed(&[
                        ("Direct only", Setting::Nested(false)),
                        ("All nested", Setting::Nested(true)),
                    ]),
                ),
            },
            SettingRow {
                name: "Thumbnail size",
                key: "T",
                control: choice(
                    Setting::ThumbSize(size),
                    layout::THUMB_SIZES
                        .iter()
                        .map(|(label, scale)| ((*label).to_owned(), Setting::ThumbSize(*scale)))
                        .collect(),
                ),
            },
            SettingRow {
                name: "Sort order",
                key: "S",
                control: choice(
                    Setting::Sort(self.gallery.sort),
                    SortOrder::ALL
                        .iter()
                        .map(|sort| (sort.label().to_owned(), Setting::Sort(*sort)))
                        .collect(),
                ),
            },
        ];
        let rows = everywhere
            .into_iter()
            .chain(gallery_only.into_iter().filter(|_| self.viewer.is_none()));

        let mut commands = Vec::new();
        let frame = egui::Frame::new()
            .fill(theme::HEADER)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(8.0)
            .inner_margin(20.0);
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(140))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Settings")
                        .font(theme::strong(13.0))
                        .color(theme::INK),
                );
                ui.add_space(10.0);
                egui::Grid::new("settings-rows")
                    .num_columns(3)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        for row in rows {
                            ui.label(
                                RichText::new(row.name)
                                    .font(theme::body(12.0))
                                    .color(theme::INK),
                            );
                            commands.extend(row.control.show(ui, row.name));
                            ui.label(
                                RichText::new(row.key)
                                    .font(theme::mono(12.0))
                                    .color(theme::MUTED),
                            );
                            ui.end_row();
                        }
                    });
                ui.add_space(10.0);
                ui.label(
                    RichText::new(
                        "Pick a value from the list; the key on the right steps through them.",
                    )
                    .font(theme::body(11.0))
                    .color(theme::FAINT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(crate::build_name())
                        .font(theme::mono(11.0))
                        .color(theme::FAINT),
                );
            });
        if modal.should_close() {
            commands.push(Command::Escape);
        }
        commands
    }

    /// Shows the open question with a button for each answer.
    fn question_panel(&self, ctx: &egui::Context, question: &Question) -> Vec<Command> {
        let (title, detail, answers) = match question {
            Question::Remove(entry) => (
                format!("Delete {} for good?", entry.name),
                "This drive has no recycle bin. The file cannot be brought back.",
                vec![
                    (
                        "Delete (Enter)",
                        theme::ACCENT,
                        "Delete the file",
                        Command::Accept,
                    ),
                    (
                        "Keep (Esc)",
                        theme::INK,
                        "Leave the file alone",
                        Command::Escape,
                    ),
                ],
            ),
            Question::SaveCrop { name, .. } => (
                format!("Save the crop of {name}?"),
                "It is saved as a new file beside the original, which stays as it is.",
                vec![
                    (
                        "Save crop (Enter)",
                        theme::ACCENT,
                        "Save the crop as a new file",
                        Command::Accept,
                    ),
                    (
                        "Don't save (N)",
                        theme::INK,
                        "Go on without saving the crop",
                        Command::Discard,
                    ),
                    (
                        "Cancel (Esc)",
                        theme::INK,
                        "Stay on this image",
                        Command::Escape,
                    ),
                ],
            ),
        };
        let mut commands = Vec::new();
        let frame = egui::Frame::new()
            .fill(theme::HEADER)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(8.0)
            .inner_margin(20.0);
        let modal = egui::Modal::new(egui::Id::unique("question"))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(140))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(title)
                        .font(theme::strong(13.0))
                        .color(theme::INK),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(detail)
                        .font(theme::body(12.0))
                        .color(theme::MUTED),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    for (label, color, tooltip, command) in answers {
                        if theme::button(ui, label, color, tooltip) {
                            commands.push(command);
                        }
                    }
                });
            });
        if modal.should_close() {
            commands.push(Command::Escape);
        }
        commands
    }

    fn paint_help(&self, ui: &Ui) {
        let lines = command::help_lines(self.mode());
        let screen = ui.ctx().content_rect();
        let size = vec2(460.0, lines.len() as f32 * 20.0 + 64.0);
        let panel = Rect::from_center_size(screen.center(), size);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("help"),
        ));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(140));
        painter.rect_filled(panel, 8.0, theme::HEADER);
        painter.rect_stroke(
            panel,
            8.0,
            Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        painter.text(
            panel.left_top() + vec2(20.0, 16.0),
            Align2::LEFT_TOP,
            "Keys",
            theme::strong(13.0),
            theme::INK,
        );
        for (row, (key, description)) in lines.iter().enumerate() {
            let y = panel.top() + 46.0 + row as f32 * 20.0;
            painter.text(
                egui::pos2(panel.left() + 20.0, y),
                Align2::LEFT_TOP,
                *key,
                theme::mono(12.0),
                theme::ACCENT,
            );
            painter.text(
                egui::pos2(panel.left() + 200.0, y),
                Align2::LEFT_TOP,
                *description,
                theme::body(12.0),
                theme::INK,
            );
        }
    }

    fn paint_toast(&mut self, ui: &Ui) {
        let now = ui.input(|input| input.time);
        let Some(toast) = &mut self.toast else { return };
        let until = *toast.until.get_or_insert(now + TOAST_SECONDS);
        if now >= until {
            self.toast = None;
            return;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(until - now));
        let screen = ui.ctx().content_rect();
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("toast"),
        ));
        let galley =
            painter.layout_no_wrap(toast.text.clone(), theme::strong(13.0), theme::ON_ACCENT);
        let pill = Rect::from_center_size(
            egui::pos2(screen.center().x, screen.top() + 76.0),
            galley.size() + vec2(28.0, 16.0),
        );
        painter.rect_filled(pill, 8.0, theme::ACCENT);
        painter.galley(
            pill.center() - galley.size() / 2.0,
            galley,
            theme::ON_ACCENT,
        );
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.prepare_window(&ctx);
        self.track_window(&ctx);

        self.thumbs.begin_frame(&ctx);
        self.loader.poll(&ctx);
        for result in self.lister.poll() {
            self.on_listing(result);
        }
        for done in self.files.poll() {
            self.on_file_done(done, &ctx);
        }
        if let Some(failure) = self.luts.poll() {
            self.say(failure);
        }
        if let Some(failure) = self.develops.poll() {
            self.say(failure);
        }

        // While a menu or list is open, the keys are its own: Escape closes it.
        let mut commands = if egui::Popup::is_any_open(&ctx) {
            Vec::new()
        } else {
            command::from_keyboard(&ctx, self.mode())
        };
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        let pressed_anew = ctx.input(|input| input.pointer.any_pressed());
        if pressed_anew {
            self.dragged_out = None;
        }
        let dropped = dropped
            .into_iter()
            .find(|path| self.dragged_out.as_ref() != Some(path));
        commands.extend(dropped.map(Command::Open));
        let idle = self.is_idle();
        match self
            .script
            .as_mut()
            .and_then(|script| script.tick(idle, &ctx))
        {
            Some(Action::Run(command)) => commands.push(command),
            Some(Action::Dump(path)) => self.dump_state(&path),
            None => {}
        }

        let panel_shown = self.panel_shown();
        let settings = self
            .viewer
            .as_ref()
            .and_then(Viewer::current)
            .map(|entry| self.develop_of(entry))
            .unwrap_or_default();
        if let Some(viewer) = &mut self.viewer {
            let active = self.loader.look().is_some();
            self.sliding = false;
            if panel_shown {
                let develop = match viewer.current() {
                    Some(entry) if entry.kind == Kind::Raw => {
                        self.loader.no_film(&entry.id).map_or(Ok(settings), Err)
                    }
                    _ => Err("Only RAW files can be developed"),
                };
                let shown = panel::Panel {
                    photo: viewer.current().map(|entry| entry.id.path.as_path()),
                    folder: self.config.lut_folder.as_deref(),
                    files: self.luts.names(),
                    chosen: self.config.lut.as_deref(),
                    strength: self.config.lut_strength,
                    on: self.config.lut_on,
                    develop,
                    active: active || !settings.is_neutral(),
                }
                .show(ui);
                self.sliding = shown.sliding;
                // They are meant for the photo on screen, so they run before a key that leaves it.
                commands.splice(0..0, shown.commands);
            }
            let cx = ViewerContext {
                loader: &self.loader,
                thumbs: &self.thumbs,
                orientations: &self.orientations,
                ratings: &self.ratings,
                show_info: self.config.show_info,
                fullscreen: self.fullscreen,
                wheel: self.config.wheel,
                lut: self
                    .config
                    .lut
                    .as_deref()
                    .filter(|_| active)
                    .map(panel::stem),
                adjusted: !settings.is_neutral(),
            };
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| commands.extend(viewer.ui(ui, &cx)));
        } else {
            commands.extend(self.header(ui));
            let frame = egui::Frame::new().fill(theme::BACKGROUND);
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                let mut cx = GalleryContext {
                    thumbs: &mut self.thumbs,
                    lister: &mut self.lister,
                    orientations: &self.orientations,
                    ratings: &self.ratings,
                };
                commands.extend(self.gallery.ui(ui, &mut cx));
            });
        }
        if self.help {
            self.paint_help(ui);
        }
        if self.settings {
            commands.extend(self.settings_panel(&ctx));
        }
        if let Some(question) = &self.question {
            commands.extend(self.question_panel(&ctx, question));
        }
        self.paint_toast(ui);

        if ctx.input(|input| input.viewport().close_requested()) && !self.may_close() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            commands.push(Command::Quit);
        }
        if !commands.is_empty() {
            ctx.request_repaint();
        }
        for command in commands {
            self.run(command, &ctx);
        }
        if self.quitting && self.files.is_idle() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        let window = ctx.content_rect().size() * ctx.pixels_per_point();
        let live = (self.sliding && self.panel_shown() && self.viewer.is_some())
            .then(|| window.max_elem() as u32);
        self.publish_wanted(live);
        self.update_title(&ctx);
        self.thumbs.end_frame();
        if let Some(entry) = self.drag_out.take() {
            self.start_drag_out(frame, &ctx, &entry);
        }
        self.report_timing();
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(script) = &mut self.script {
            script.inject(raw_input);
        }
        if let Some(pos) = self.pointer_taken.take() {
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            raw_input.events.push(egui::Event::PointerGone);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.config.window = self.window;
        self.config.save();
        self.develops.close();
    }
}

/// Clickable path segments, deepest folder last.
fn breadcrumbs(ui: &mut Ui, folder: &Path) -> Vec<Command> {
    let mut commands = Vec::new();
    let mut ancestors: Vec<&Path> = folder.ancestors().collect();
    ancestors.reverse();
    let skipped = ancestors.len().saturating_sub(MAX_BREADCRUMBS);
    if skipped > 0 {
        ui.label(RichText::new("\u{2026}").size(12.0).color(theme::FAINT));
    }
    let last = ancestors.len() - 1;
    for (index, ancestor) in ancestors.iter().enumerate().skip(skipped) {
        let name = ancestor.file_name().map_or_else(
            || {
                ancestor
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/'])
                    .to_owned()
            },
            |name| name.to_string_lossy().into_owned(),
        );
        if name.is_empty() {
            continue;
        }
        let color = if index == last {
            theme::INK
        } else {
            theme::MUTED
        };
        let label =
            egui::Label::new(RichText::new(name).size(12.0).color(color)).sense(Sense::click());
        let response = ui.add(label);
        if response.hovered() && index != last {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter().hline(
                response.rect.x_range(),
                response.rect.bottom(),
                Stroke::new(1.0, theme::ACCENT),
            );
        }
        if response.clicked() && index != last {
            commands.push(Command::Open(ancestor.to_path_buf()));
        }
        if index != last {
            ui.label(RichText::new("/").size(12.0).color(theme::FAINT));
        }
    }
    commands
}

/// A small JPEG of a thumbnail, to follow the pointer during a drag.
fn drag_picture(thumbnail_jpeg: &[u8]) -> Option<Vec<u8>> {
    let pixels = pixels::decode_jpeg(thumbnail_jpeg, Channels::Rgb).ok()?;
    let small = pixels.fit_within(DRAG_PICTURE_LONG_EDGE).ok()?;
    pixels::encode_jpeg(&small, 85).ok()
}

/// One row of the settings panel.
struct SettingRow {
    name: &'static str,
    /// The key that steps through the values; empty where there is none.
    key: &'static str,
    control: SettingControl,
}

enum SettingControl {
    /// A list of every value, the current one shown.
    Choice {
        current: Setting,
        options: Vec<(String, Setting)>,
    },
    /// A button for an action that is not a setting.
    Action(&'static str, Command),
}

impl SettingControl {
    fn show(self, ui: &mut Ui, name: &str) -> Option<Command> {
        let width = 220.0;
        match self {
            Self::Choice { current, options } => {
                let shown = options
                    .iter()
                    .find(|(_, setting)| *setting == current)
                    .map_or("", |(label, _)| label.as_str());
                let mut chosen = None;
                egui::ComboBox::from_id_salt(name)
                    .width(width)
                    .selected_text(
                        RichText::new(shown)
                            .font(theme::body(12.0))
                            .color(theme::ACCENT),
                    )
                    .show_ui(ui, |ui| {
                        for (label, setting) in &options {
                            let text = RichText::new(label).font(theme::body(12.0));
                            if ui.selectable_label(*setting == current, text).clicked() {
                                chosen = Some(Command::Set(setting.clone()));
                            }
                        }
                    });
                chosen
            }
            Self::Action(label, command) => {
                let text = RichText::new(label)
                    .font(theme::body(12.0))
                    .color(theme::ACCENT);
                let button = egui::Button::new(text)
                    .fill(theme::BUTTON)
                    .stroke(Stroke::new(1.0, theme::BUTTON_BORDER))
                    .corner_radius(8.0)
                    .min_size(vec2(width, 26.0));
                ui.add(button).clicked().then_some(command)
            }
        }
    }
}

/// A header button showing a symbol that `icon` draws into a square in its middle.
fn header_icon_button(
    ui: &mut Ui,
    color: Color32,
    tooltip: &str,
    icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> bool {
    let response = theme::button_response(ui, "", color, tooltip);
    let square = Rect::from_center_size(response.rect.center(), vec2(14.0, 14.0));
    icon(ui.painter(), square, color);
    response.clicked()
}
