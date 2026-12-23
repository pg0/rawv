//! Single-image view: fit, zoom, pan and stepping through a folder.

pub mod crop;
pub mod info;
pub mod loader;
pub mod panel;

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, Event, MouseWheelUnit, Pos2, Rect, RichText, Sense, Stroke, TextureId, Ui, Vec2, vec2,
};

use crate::command::{Command, Direction};
use crate::config::WheelAction;
use crate::develops::Settings;
use crate::draw;
use crate::library::listing::{FileId, ImageEntry};
use crate::media::crop as media_crop;
use crate::media::formats::Kind;
use crate::media::load::{RawMode, Rendition, Source};
use crate::media::orientation::Orientation;
use crate::media::thumb::ContentRect;
use crate::media::xmp::Rating;
use crate::orientations::Orientations;
use crate::ratings::Ratings;
use crate::theme;
use crate::thumbs::service::ThumbService;
use crop::{AspectRatio, Crop, Gesture};
use loader::{FullLoader, LoadKey, LoadState, Loaded};

const MAX_ZOOM: f32 = 16.0;
const MIN_ZOOM: f32 = 0.02;
const ZOOM_STEP: f32 = 1.25;
const EDGE_ZONE: f32 = 96.0;
/// How far an arrow key moves a zoomed-in image, as a share of the view.
const PAN_STEP: f32 = 0.15;
const INFO_HEIGHT: f32 = 56.0;
/// Radius of the stars that show the rating.
const RATING_STAR: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zoom {
    Fit,
    /// Screen pixels per image pixel.
    Factor(f32),
}

pub struct Viewer {
    pub images: Arc<[ImageEntry]>,
    pub index: usize,
    /// Gallery roll the image list came from.
    pub roll: Option<usize>,
    pub raw_mode: RawMode,
    /// The RAW settings of the photos; a photo with some is shown developed.
    pub settings: Settings,
    /// Set while a RAW slider is dragged: the developed picture stays when it passes zero.
    pub developing: bool,
    /// Set while a single file is shown and its folder listing has not arrived yet.
    pub awaits_folder: bool,
    zoom: Zoom,
    pan: Vec2,
    /// How far the image reaches past the view on each side, as of the last frame.
    slack: Vec2,
    /// Size of the view in the last frame.
    view: Vec2,
    /// The file whose animation plays, and the interface time it started at.
    animation_start: Option<(FileId, f64)>,
    /// The animation frame shown last, 0 for a still picture.
    shown_frame: usize,
    direction: isize,
    wheel: f32,
    /// Zoom factor used in the last frame, the base for relative zoom commands.
    shown_factor: f32,
    pointer_anchor: Vec2,
    /// The shape a marked area keeps, for every image.
    ratio: AspectRatio,
    /// Whether the shapes stand upright, as chosen by clicking the chosen one again. Kept
    /// when another shape is chosen. `None`: as the drag that marks the area goes.
    tall: Option<bool>,
    /// The marked and cropped part of the current image.
    crop: Crop,
    /// The drag that marks or moves an area, while it lasts.
    gesture: Option<Gesture>,
    /// Width over height of the shown part and of the whole picture, as of the last frame.
    shown_aspect: f32,
    whole_aspect: f32,
}

pub struct ViewerContext<'a> {
    pub loader: &'a FullLoader,
    pub thumbs: &'a ThumbService,
    pub orientations: &'a Orientations,
    pub ratings: &'a Ratings,
    pub show_info: bool,
    /// Fullscreen shows the picture without marks.
    pub fullscreen: bool,
    pub wheel: WheelAction,
    /// Name of the LUT while it is active.
    pub lut: Option<&'a str>,
    /// The viewed photo has RAW settings.
    pub adjusted: bool,
}

struct Picture {
    texture: TextureId,
    /// Oriented size in image pixels.
    size: Vec2,
    orientation: Orientation,
    content: ContentRect,
    /// False while a thumbnail or camera preview stands in for the image.
    full: bool,
    /// The animation frame shown, and how long until the next one.
    frame: usize,
    next_frame_in: Option<std::time::Duration>,
}

impl Viewer {
    pub fn new(
        images: Arc<[ImageEntry]>,
        index: usize,
        roll: Option<usize>,
        raw_mode: RawMode,
    ) -> Self {
        Self {
            index: index.min(images.len().saturating_sub(1)),
            images,
            roll,
            raw_mode,
            settings: Settings::default(),
            developing: false,
            awaits_folder: false,
            zoom: Zoom::Fit,
            pan: Vec2::ZERO,
            slack: Vec2::ZERO,
            view: Vec2::ZERO,
            animation_start: None,
            shown_frame: 0,
            direction: 1,
            wheel: 0.0,
            shown_factor: 1.0,
            pointer_anchor: Vec2::ZERO,
            ratio: AspectRatio::default(),
            tall: None,
            crop: Crop::default(),
            gesture: None,
            shown_aspect: 1.0,
            whole_aspect: 1.0,
        }
    }

    pub fn current(&self) -> Option<&ImageEntry> {
        self.images.get(self.index)
    }

    /// What to load for `entry`, in loading order. The last one is the picture to end up
    /// with; one before it stands in until that is ready. `preview_size` tells the size of
    /// a loaded camera preview.
    fn renditions(
        &self,
        entry: &ImageEntry,
        is_current: bool,
        preview_size: &dyn Fn(&LoadKey) -> Option<[u32; 2]>,
    ) -> Vec<LoadKey> {
        let preview = LoadKey::new(entry, Rendition::Preview);
        if entry.kind != Kind::Raw {
            return vec![preview];
        }
        let developed = LoadKey::new(entry, Rendition::Developed);
        // A photo with settings is always shown developed with them.
        let held = is_current && self.developing;
        let mode = if held || !self.settings.of(&entry.id).is_neutral() {
            RawMode::Developed
        } else {
            self.raw_mode
        };
        match mode {
            RawMode::Embedded => vec![preview],
            RawMode::Developed if is_current => vec![preview, developed],
            RawMode::Developed => vec![developed],
            // Whether to develop is known once the preview is there to be measured.
            RawMode::Auto => match preview_size(&preview) {
                Some(size) if self.raw_mode.develops(Some(size)) => vec![preview, developed],
                _ => vec![preview],
            },
        }
    }

    /// The loaded picture of the current image, and whether it is the one to end up with.
    pub fn shown<'a>(&self, loader: &'a FullLoader) -> Option<(&'a Loaded, bool)> {
        let keys = self.renditions(self.current()?, true, &preview_size_in(loader));
        let wanted_failed = keys
            .last()
            .is_some_and(|key| matches!(loader.state(key), LoadState::Failed(_)));
        let last = keys.len().checked_sub(1)?;
        keys.iter()
            .enumerate()
            .rev()
            .find_map(|(index, key)| match loader.state(key) {
                LoadState::Ready(loaded) => Some((loaded, index == last || wanted_failed)),
                _ => None,
            })
    }

    /// Load state of the picture the current image ends up with.
    pub fn final_state<'a>(&self, loader: &'a FullLoader) -> LoadState<'a> {
        if let Some((loaded, true)) = self.shown(loader) {
            return LoadState::Ready(loaded);
        }
        self.current()
            .and_then(|entry| self.renditions(entry, true, &preview_size_in(loader)).pop())
            .map_or(LoadState::Loading, |key| match loader.state(&key) {
                LoadState::Failed(message) => LoadState::Failed(message),
                _ => LoadState::Loading,
            })
    }

    /// Replaces the image list, keeping the current image selected.
    pub fn adopt(&mut self, images: Arc<[ImageEntry]>, roll: usize) {
        let current = self.current().map(|entry| entry.id.path.clone());
        if let Some(index) = images
            .iter()
            .position(|e| Some(&e.id.path) == current.as_ref())
        {
            self.images = images;
            self.index = index;
            self.roll = Some(roll);
        }
        self.awaits_folder = false;
    }

    /// Continues in another roll: at its first image when moving forward, else at its last.
    pub fn enter_roll(&mut self, images: Arc<[ImageEntry]>, roll: usize, direction: isize) {
        self.direction = if direction < 0 { -1 } else { 1 };
        self.index = if direction < 0 {
            images.len().saturating_sub(1)
        } else {
            0
        };
        self.images = images;
        self.roll = Some(roll);
        self.fresh_image();
    }

    /// Takes over the list after the image at `removed` was taken out of it. The image
    /// that followed the removed one is shown next.
    pub fn after_removal(&mut self, images: Arc<[ImageEntry]>, removed: usize) {
        if removed < self.index {
            self.index -= 1;
        }
        self.index = self.index.min(images.len().saturating_sub(1));
        self.images = images;
        self.fresh_image();
    }

    /// Whether `step(delta)` would leave the image list.
    pub fn at_edge(&self, delta: isize) -> bool {
        if delta < 0 {
            self.index == 0
        } else {
            self.index + 1 >= self.images.len()
        }
    }

    pub fn step(&mut self, delta: isize) {
        let last = self.images.len().saturating_sub(1) as isize;
        let target = (self.index as isize + delta).clamp(0, last) as usize;
        self.direction = if delta < 0 { -1 } else { 1 };
        self.go_to(target);
    }

    pub fn go_to(&mut self, index: usize) {
        let index = index.min(self.images.len().saturating_sub(1));
        if index != self.index {
            self.index = index;
            self.fresh_image();
        }
    }

    /// Fits the newly shown image and forgets the marks made on the one before.
    fn fresh_image(&mut self) {
        self.zoom_fit();
        self.crop = Crop::default();
        self.gesture = None;
    }

    pub fn crop(&self) -> &Crop {
        &self.crop
    }

    pub fn ratio(&self) -> AspectRatio {
        self.ratio
    }

    /// Cuts the view down to the marked area. False when nothing is marked.
    pub fn apply_crop(&mut self) -> bool {
        let applied = self.crop.apply();
        if applied {
            self.zoom_fit();
        }
        applied
    }

    /// Sets the shape a marked area keeps and gives the current one that shape. The shape
    /// already set is turned on its side instead, the marked area with it.
    pub fn set_ratio(&mut self, ratio: AspectRatio) {
        let (shown, whole) = (self.shown_aspect, self.whole_aspect);
        if ratio == self.ratio && ratio.turns() {
            self.tall = Some(!self.is_tall());
            self.crop.selection = self
                .crop
                .selection
                .map(|selection| crop::stood_up(selection, shown));
            return;
        }
        self.ratio = ratio;
        let tall = self.tall;
        self.crop.selection = self
            .crop
            .selection
            .map(|selection| crop::reshaped(selection, ratio, tall, shown, whole));
    }

    /// Whether the shape stands upright: as chosen, else as the marked area stands.
    pub fn is_tall(&self) -> bool {
        self.tall.unwrap_or_else(|| {
            self.crop
                .selection
                .is_some_and(|selection| crop::is_tall(selection, self.shown_aspect))
        })
    }

    /// The shape's label, 9:16 for 16:9 standing upright.
    pub fn ratio_label(&self) -> String {
        self.ratio.label_for(self.is_tall())
    }

    /// Takes `entry` in the place of the image with its path, which was written anew. Shown
    /// now, it is shown whole and without marks.
    pub fn replace_entry(&mut self, entry: ImageEntry) {
        let Some(index) = self
            .images
            .iter()
            .position(|image| image.id.path == entry.id.path)
        else {
            return;
        };
        let mut images = self.images.to_vec();
        images[index] = entry;
        self.images = Arc::from(images);
        if index == self.index {
            self.fresh_image();
        }
    }

    /// Shows the whole picture again, without marks.
    pub fn reset_crop(&mut self) {
        if self.crop.applied.is_some() {
            self.zoom_fit();
        }
        self.crop = Crop::default();
        self.gesture = None;
    }

    /// Takes the marked area away.
    pub fn clear_selection(&mut self) {
        self.gesture = None;
        self.crop.selection = None;
    }

    pub fn mark_crop_saved(&mut self) {
        self.crop.saved = true;
    }

    /// Takes back that the crop of the image at `path` is saved, where it is still shown.
    pub fn mark_crop_unsaved(&mut self, path: &std::path::Path) {
        if self.current().is_some_and(|entry| entry.id.path == path) {
            self.crop.saved = false;
        }
    }

    /// Turns the marks with the picture.
    pub fn rotate_crop(&mut self, quarter_turns: u8) {
        self.crop.rotate(quarter_turns);
    }

    /// The part of the whole picture to copy: the marked area, else what is shown.
    pub fn copy_area(&self) -> Rect {
        self.crop.marked().unwrap_or_else(|| self.crop.shown())
    }

    /// Zoom shown in the last frame, in percent of the image's pixel size.
    pub fn zoom_percent(&self) -> f32 {
        self.shown_factor * 100.0
    }

    pub fn pan_offset(&self) -> [f32; 2] {
        [self.pan.x, self.pan.y]
    }

    pub fn zoom_step(&mut self, zoom_in: bool) {
        let factor = if zoom_in { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
        self.zoom_to(self.shown_factor * factor, Vec2::ZERO);
    }

    /// Moves the image to show more of it towards `direction`. Where the image fits the view
    /// along that axis there is nothing to move.
    pub fn pan_step(&mut self, direction: Direction) {
        let (axis, sign) = match direction {
            Direction::Left => (0, 1.0),
            Direction::Right => (0, -1.0),
            Direction::Up => (1, 1.0),
            Direction::Down => (1, -1.0),
        };
        let moved = self.pan[axis] + sign * self.view[axis] * PAN_STEP;
        self.pan[axis] = moved.clamp(-self.slack[axis], self.slack[axis]);
    }

    pub fn zoom_fit(&mut self) {
        self.zoom = Zoom::Fit;
        self.pan = Vec2::ZERO;
    }

    /// Shows the image at one screen pixel per image pixel.
    pub fn zoom_actual(&mut self) {
        self.zoom_to(1.0, self.pointer_anchor);
    }

    /// Switches between 100 % and fit.
    fn toggle_actual(&mut self) {
        if self.zoom == Zoom::Factor(1.0) {
            self.zoom_fit();
        } else {
            self.zoom_actual();
        }
    }

    /// Zooms while keeping the image point under `anchor` (relative to the view centre) in place.
    fn zoom_to(&mut self, factor: f32, anchor: Vec2) {
        let factor = factor.clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = factor / self.shown_factor.max(f32::EPSILON);
        self.pan = anchor - (anchor - self.pan) * ratio;
        self.zoom = Zoom::Factor(factor);
        self.shown_factor = factor;
    }

    /// The images to keep loaded: the current one, then its neighbours in travel direction.
    pub fn wanted(&self, loader: &FullLoader) -> Vec<LoadKey> {
        self.wanted_given(&preview_size_in(loader))
    }

    fn wanted_given(&self, preview_size: &dyn Fn(&LoadKey) -> Option<[u32; 2]>) -> Vec<LoadKey> {
        let offsets = [0, self.direction, -self.direction, 2 * self.direction];
        let mut keys: Vec<LoadKey> = Vec::new();
        for offset in offsets {
            let index = self.index as isize + offset;
            let Some(entry) = usize::try_from(index).ok().and_then(|i| self.images.get(i)) else {
                continue;
            };
            for key in self.renditions(entry, offset == 0, preview_size) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &ViewerContext<'_>) -> Vec<Command> {
        let mut commands = Vec::new();
        let rect = ui.max_rect();
        let response = ui.interact(rect, ui.scope_id().with("viewer"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::VIEWER_BACKGROUND);

        let Some(entry) = self.current().cloned() else {
            return commands;
        };
        let state = self.final_state(cx.loader);
        let now = ui.input(|input| input.time);
        let started = match &self.animation_start {
            Some((id, started)) if *id == entry.id => *started,
            _ => {
                self.animation_start = Some((entry.id.clone(), now));
                now
            }
        };
        let elapsed = std::time::Duration::from_secs_f64((now - started).max(0.0));
        let picture = self.picture(&entry, cx, elapsed);
        if let Some(picture) = &picture {
            self.shown_frame = picture.frame;
            if let Some(wait) = picture.next_frame_in {
                ui.ctx().request_repaint_after(wait);
            }
        }

        let pixels_per_point = ui.ctx().pixels_per_point();
        let shown_part = self.crop.shown();
        let mut picture_shown = false;
        if let Some(picture) = &picture {
            let part = picture.size * shown_part.size();
            self.whole_aspect = picture.size.x / picture.size.y.max(1.0);
            self.shown_aspect = part.x / part.y.max(f32::EPSILON);
            let fit = (rect.width() * pixels_per_point / part.x)
                .min(rect.height() * pixels_per_point / part.y);
            let factor = match (picture.full, self.zoom) {
                (true, Zoom::Factor(factor)) => factor,
                (true, Zoom::Fit) => fit.min(1.0),
                (false, _) => fit,
            };
            if picture.full {
                self.shown_factor = factor;
            }
            let size = part * factor / pixels_per_point;
            let before = Rect::from_center_size(rect.center() + self.pan, size);
            if !self.mark(ui, &response, before) && response.dragged() {
                self.pan += response.drag_delta();
            }
            self.slack = ((size - rect.size()) / 2.0).max(Vec2::ZERO);
            self.view = rect.size();
            self.pan = self.pan.clamp(-self.slack, self.slack);
            let target = Rect::from_center_size(rect.center() + self.pan, size);
            draw::image(
                &painter,
                picture.texture,
                target,
                picture.orientation,
                picture.content,
                shown_part,
            );
            if let Some(selection) = self.crop.selection {
                // A stand-in picture does not know the image's size in pixels.
                let marked_pixels = picture.full.then(|| {
                    let area = crop::to_area(crop::within(shown_part, selection));
                    let [_, _, width, height] =
                        area.pixels([picture.size.x as u32, picture.size.y as u32]);
                    [width, height]
                });
                crop::paint_selection(&painter, target, selection, marked_pixels);
            }
            picture_shown = true;
        } else if let LoadState::Failed(message) = &state {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("Cannot open {}\n{message}", entry.name),
                theme::body(14.0),
                theme::MUTED,
            );
        }

        // Asked of the window, not of this view's response: under an edge button the view is
        // not the hovered widget, and the button would hide itself the frame after it showed.
        let pointer = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|position| rect.contains(*position));
        if let Some(pointer) = pointer {
            self.pointer_anchor = pointer - rect.center();
        }
        if response.clicked() {
            self.clear_selection();
        }
        if response.double_clicked() {
            commands.push(Command::ToggleFullscreen);
        }
        response.context_menu(|ui| {
            let items = [
                ("Copy image", "Ctrl+C", Command::CopyImage),
                ("Copy path and file name", "Ctrl+Shift+C", Command::CopyPath),
                ("Copy file name", "", Command::CopyName),
            ];
            for (label, shortcut, command) in items {
                let button = egui::Button::new(RichText::new(label).font(theme::body(12.0)))
                    .shortcut_text(RichText::new(shortcut).font(theme::body(11.0)));
                if ui.add(button).clicked() {
                    commands.push(command);
                    ui.close();
                }
            }
        });
        if response.middle_clicked() {
            self.toggle_actual();
        }
        if response.hovered() {
            self.handle_wheel(ui, cx.wheel, &mut commands);
        }

        if !cx.fullscreen {
            let rating = cx
                .ratings
                .effective(&entry.id.path, self.file_rating(&entry, cx));
            let above_info = if cx.show_info { 44.0 } else { 18.0 };
            let right = rect.right_bottom() - vec2(18.0, above_info);
            draw::rating(&painter, right, rating, RATING_STAR);
        }
        if cx.show_info {
            let marks: Vec<String> = cx
                .adjusted
                .then(|| "adjusted".to_owned())
                .into_iter()
                .chain(cx.lut.map(|name| format!("LUT {name}")))
                .collect();
            self.paint_info(ui, rect, &entry, &state, marks);
        }
        commands.extend(self.edge_buttons(ui, rect, pointer));
        let marks = self.crop.selection.is_some() || self.crop.applied.is_some();
        if picture_shown && marks {
            let above_info = if cx.show_info {
                INFO_HEIGHT + 8.0
            } else {
                16.0
            };
            let bottom = rect.bottom() - above_info;
            let bar = crop::Bar {
                ratio: self.ratio,
                tall: self.is_tall(),
                crop: &self.crop,
                can_overwrite: media_crop::can_overwrite(&entry.id.path, entry.kind),
            };
            commands.extend(crop::toolbar(ui, bottom, &bar));
        }
        commands
    }

    /// Marks an area with a drag where the picture fits the view, anywhere with Shift held.
    /// A drag that starts inside the marked area moves it. True while such a drag goes on.
    fn mark(&mut self, ui: &Ui, response: &egui::Response, picture: Rect) -> bool {
        let to_share = |point: Pos2| {
            let share = (point - picture.min) / picture.size().max(Vec2::splat(1.0));
            Pos2::new(share.x, share.y)
        };
        if response.drag_started() {
            let (origin, shift) =
                ui.input(|input| (input.pointer.press_origin(), input.modifiers.shift));
            let fits = self.slack == Vec2::ZERO;
            self.gesture = origin.filter(|_| fits || shift).map(|origin| {
                let at = to_share(origin);
                match self.crop.selection {
                    Some(selection) if selection.contains(at) => Gesture::Move {
                        grab: at - selection.min,
                    },
                    _ => Gesture::Draw { anchor: at },
                }
            });
        }
        let Some(gesture) = self.gesture else {
            return false;
        };
        if let Some(pointer) = response.interact_pointer_pos() {
            let at = to_share(pointer);
            self.crop.selection = Some(match (gesture, self.crop.selection) {
                (Gesture::Move { grab }, Some(selection)) => crop::moved(selection, at - grab),
                (Gesture::Move { .. }, None) => crop::drawn(
                    at,
                    at,
                    self.ratio,
                    self.tall,
                    self.shown_aspect,
                    self.whole_aspect,
                ),
                (Gesture::Draw { anchor }, _) => crop::drawn(
                    anchor,
                    at,
                    self.ratio,
                    self.tall,
                    self.shown_aspect,
                    self.whole_aspect,
                ),
            });
        }
        if !response.dragged() {
            self.gesture = None;
            if let Some(selection) = self.crop.selection
                && !crop::is_meaningful(selection, picture.size())
            {
                self.crop.selection = None;
            }
        }
        true
    }

    /// The rating the file held when its picture or thumbnail was read.
    fn file_rating(&self, entry: &ImageEntry, cx: &ViewerContext<'_>) -> Rating {
        self.shown(cx.loader)
            .map(|(loaded, _)| loaded.rating)
            .or_else(|| cx.thumbs.peek(&entry.id).map(|thumb| thumb.rating))
            .unwrap_or(0)
    }

    /// The animation frame shown last, 0 for a still picture.
    pub fn shown_frame(&self) -> usize {
        self.shown_frame
    }

    fn picture(
        &self,
        entry: &ImageEntry,
        cx: &ViewerContext<'_>,
        elapsed: std::time::Duration,
    ) -> Option<Picture> {
        if let Some((loaded, wanted)) = self.shown(cx.loader) {
            let orientation = cx
                .orientations
                .effective(&entry.id.path, loaded.orientation);
            let size = draw::shown_size(loaded.original_size, orientation, ContentRect::FULL);
            let (texture, frame, next_frame_in) = loaded.frame_at(elapsed);
            return Some(Picture {
                texture: texture.id(),
                size: Vec2::from(size),
                orientation,
                content: ContentRect::FULL,
                full: wanted,
                frame,
                next_frame_in,
            });
        }
        let thumb = cx.thumbs.peek(&entry.id)?;
        let orientation = cx.orientations.effective(&entry.id.path, thumb.orientation);
        let size = draw::shown_size(thumb.size, orientation, thumb.content);
        Some(Picture {
            texture: thumb.texture.id(),
            size: Vec2::from(size),
            orientation,
            content: thumb.content,
            full: false,
            frame: 0,
            next_frame_in: None,
        })
    }

    /// The wheel zooms around the pointer or steps through images, as `action` says;
    /// Ctrl+wheel does the other. A pinch always zooms.
    fn handle_wheel(&mut self, ui: &Ui, action: WheelAction, commands: &mut Vec<Command>) {
        let (plain, with_ctrl, pinch) = ui.input(|input| {
            let (mut plain, mut with_ctrl, mut pinch) = (0.0, 0.0, 1.0);
            for event in &input.events {
                match event {
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } => {
                        let lines = match unit {
                            MouseWheelUnit::Line => delta.y,
                            MouseWheelUnit::Point => delta.y / 50.0,
                            MouseWheelUnit::Page => delta.y * 10.0,
                        };
                        if modifiers.command {
                            with_ctrl += lines;
                        } else {
                            plain += lines;
                        }
                    }
                    Event::Zoom(factor) => pinch *= factor,
                    _ => {}
                }
            }
            (plain, with_ctrl, pinch)
        });
        let (zoom_lines, step_lines) = match action {
            WheelAction::Zoom => (plain, with_ctrl),
            WheelAction::Step => (with_ctrl, plain),
        };
        let zoom = pinch * ZOOM_STEP.powf(zoom_lines);
        if zoom != 1.0 {
            self.zoom_to(self.shown_factor * zoom, self.pointer_anchor);
        }
        self.wheel += step_lines;
        while self.wheel >= 1.0 {
            commands.push(Command::Prev);
            self.wheel -= 1.0;
        }
        while self.wheel <= -1.0 {
            commands.push(Command::Next);
            self.wheel += 1.0;
        }
    }

    fn paint_info(
        &self,
        ui: &Ui,
        rect: Rect,
        entry: &ImageEntry,
        state: &LoadState<'_>,
        marks: Vec<String>,
    ) {
        let painter = ui.painter_at(rect);
        let bar = Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - INFO_HEIGHT),
            rect.right_bottom(),
        );
        let mut gradient = egui::Mesh::default();
        let clear = Color32::TRANSPARENT;
        let dark = Color32::from_black_alpha(215);
        gradient.colored_vertex(bar.left_top(), clear);
        gradient.colored_vertex(bar.right_top(), clear);
        gradient.colored_vertex(bar.right_bottom(), dark);
        gradient.colored_vertex(bar.left_bottom(), dark);
        gradient.add_triangle(0, 1, 2);
        gradient.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(gradient));

        // First, where a long line does not cut it off.
        let mut pieces = marks;
        if let Some(folder) = entry.id.path.parent().and_then(|p| p.file_name()) {
            pieces.push(folder.to_string_lossy().into_owned());
        }
        pieces.push(info::file_size(entry.id.size));
        match state {
            LoadState::Loading => pieces.push("loading\u{2026}".to_owned()),
            LoadState::Failed(_) => pieces.push("cannot open".to_owned()),
            LoadState::Ready(loaded) => {
                pieces.push(format!(
                    "{}\u{d7}{}",
                    loaded.original_size[0], loaded.original_size[1]
                ));
                pieces.extend(
                    info::source_label(loaded.source, loaded.original_size).map(str::to_owned),
                );
                pieces.extend(info::shot_pieces(&loaded.shot));
                pieces.push(format!("{:.0}%", self.zoom_percent()));
                pieces.push(format!("{:.0} ms", loaded.load_ms));
            }
        }
        pieces.push(format!("{} / {}", self.index + 1, self.images.len()));

        let mut job = LayoutJob::default();
        let font = theme::mono(12.0);
        job.append(
            &entry.name,
            0.0,
            TextFormat::simple(font.clone(), theme::INK_BRIGHT),
        );
        for piece in pieces {
            job.append(
                &format!(" \u{b7} {piece}"),
                0.0,
                TextFormat::simple(font.clone(), Color32::from_gray(0xdd)),
            );
        }
        job.wrap = TextWrapping {
            max_width: rect.width() - 32.0,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = painter.layout_job(job);
        let position = egui::pos2(rect.left() + 16.0, rect.bottom() - 12.0 - galley.size().y);
        painter.galley(position, galley, theme::INK);
    }

    /// Previous, next and close buttons, shown while the pointer is near an edge.
    fn edge_buttons(&self, ui: &Ui, rect: Rect, pointer: Option<Pos2>) -> Vec<Command> {
        let mut commands = Vec::new();
        let painter = ui.painter_at(rect);
        let near_left = pointer.is_some_and(|p| p.x < rect.left() + EDGE_ZONE);
        let near_right = pointer.is_some_and(|p| p.x > rect.right() - EDGE_ZONE);
        let near_top = pointer.is_some_and(|p| p.y < rect.top() + EDGE_ZONE);

        let buttons = [
            (
                near_left && self.index > 0,
                egui::pos2(rect.left() + 35.0, rect.center().y),
                Command::Prev,
                "prev",
            ),
            (
                near_right && self.index + 1 < self.images.len(),
                egui::pos2(rect.right() - 35.0, rect.center().y),
                Command::Next,
                "next",
            ),
            (
                near_top && near_right,
                egui::pos2(rect.right() - 31.0, rect.top() + 31.0),
                Command::Escape,
                "close",
            ),
        ];
        for (visible, center, command, name) in buttons {
            if !visible {
                continue;
            }
            let area = Rect::from_center_size(center, Vec2::splat(42.0));
            let response = ui.interact(area, ui.scope_id().with(name), Sense::click());
            let fill = if response.hovered() {
                Color32::from_black_alpha(220)
            } else {
                theme::OVERLAY
            };
            painter.circle(center, 21.0, fill, Stroke::new(1.0, theme::OVERLAY_BORDER));
            let stroke = Stroke::new(1.6, theme::INK);
            let arm = 6.0;
            match command {
                Command::Prev => {
                    painter
                        .line_segment([center + vec2(3.0, -arm), center + vec2(-3.0, 0.0)], stroke);
                    painter
                        .line_segment([center + vec2(-3.0, 0.0), center + vec2(3.0, arm)], stroke);
                }
                Command::Next => {
                    painter
                        .line_segment([center + vec2(-3.0, -arm), center + vec2(3.0, 0.0)], stroke);
                    painter
                        .line_segment([center + vec2(3.0, 0.0), center + vec2(-3.0, arm)], stroke);
                }
                _ => {
                    painter
                        .line_segment([center + vec2(-5.0, -5.0), center + vec2(5.0, 5.0)], stroke);
                    painter
                        .line_segment([center + vec2(-5.0, 5.0), center + vec2(5.0, -5.0)], stroke);
                }
            }
            if response.clicked() {
                commands.push(command);
            }
        }
        commands
    }
}

/// Sizes of the camera previews `loader` holds.
fn preview_size_in(loader: &FullLoader) -> impl Fn(&LoadKey) -> Option<[u32; 2]> + '_ {
    |key| {
        loader
            .decoded(key)
            .filter(|loaded| loaded.source == Source::RawPreview)
            .map(|loaded| loaded.original_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::listing::FileId;
    use std::path::PathBuf;
    use std::time::SystemTime;

    fn entries(count: usize) -> Arc<[ImageEntry]> {
        (0..count)
            .map(|i| ImageEntry {
                id: FileId {
                    path: PathBuf::from(format!("{i}.jpg")),
                    modified_nanos: 0,
                    size: 1,
                },
                name: format!("{i}.jpg"),
                kind: Kind::Jpeg,
                modified: SystemTime::UNIX_EPOCH,
            })
            .collect()
    }

    fn paths(keys: &[LoadKey]) -> Vec<String> {
        keys.iter()
            .map(|key| key.id.path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn stepping_clamps_at_both_ends() {
        let mut viewer = Viewer::new(entries(3), 0, None, RawMode::default());
        viewer.step(-1);
        assert_eq!(viewer.index, 0);
        viewer.step(5);
        assert_eq!(viewer.index, 2);
        viewer.step(1);
        assert_eq!(viewer.index, 2);
    }

    #[test]
    fn wanted_prefers_current_then_travel_direction() {
        let mut viewer = Viewer::new(entries(10), 4, None, RawMode::default());
        assert_eq!(
            paths(&viewer.wanted_given(&|_| None)),
            ["4.jpg", "5.jpg", "3.jpg", "6.jpg"]
        );
        viewer.step(-1);
        assert_eq!(
            paths(&viewer.wanted_given(&|_| None)),
            ["3.jpg", "2.jpg", "4.jpg", "1.jpg"]
        );
        let single = Viewer::new(entries(1), 0, None, RawMode::default());
        assert_eq!(paths(&single.wanted_given(&|_| None)), ["0.jpg"]);
    }

    fn raw_entries(count: usize) -> Arc<[ImageEntry]> {
        entries(count)
            .iter()
            .cloned()
            .map(|entry| ImageEntry {
                kind: Kind::Raw,
                ..entry
            })
            .collect()
    }

    fn renditions(keys: &[LoadKey]) -> Vec<(String, Rendition)> {
        paths(keys)
            .into_iter()
            .zip(keys.iter().map(|key| key.rendition))
            .collect()
    }

    #[test]
    fn automatic_raw_mode_develops_once_the_preview_turns_out_small() {
        use Rendition::{Developed, Preview};
        let name = |index: usize| format!("{index}.jpg");
        let viewer = Viewer::new(raw_entries(2), 0, None, RawMode::Auto);
        assert_eq!(
            renditions(&viewer.wanted_given(&|_| None)),
            [(name(0), Preview), (name(1), Preview)]
        );
        let small_first = |key: &LoadKey| (key.id.path == *"0.jpg").then_some([1616, 1080]);
        assert_eq!(
            renditions(&viewer.wanted_given(&small_first)),
            [(name(0), Preview), (name(0), Developed), (name(1), Preview)]
        );
        let large = |_: &LoadKey| Some([4240, 2384]);
        assert_eq!(
            renditions(&viewer.wanted_given(&large)),
            [(name(0), Preview), (name(1), Preview)]
        );
    }

    #[test]
    fn fixed_raw_modes_do_not_depend_on_the_preview() {
        use Rendition::{Developed, Preview};
        let name = |index: usize| format!("{index}.jpg");
        let preview_only = Viewer::new(raw_entries(2), 0, None, RawMode::Embedded);
        assert_eq!(
            renditions(&preview_only.wanted_given(&|_| Some([1616, 1080]))),
            [(name(0), Preview), (name(1), Preview)]
        );
        // The current image gets its preview first, to show while the sensor data develops.
        let developed = Viewer::new(raw_entries(2), 0, None, RawMode::Developed);
        assert_eq!(
            renditions(&developed.wanted_given(&|_| None)),
            [
                (name(0), Preview),
                (name(0), Developed),
                (name(1), Developed)
            ]
        );
    }

    #[test]
    fn zoom_keeps_anchor_point_fixed_and_resets_on_step() {
        let mut viewer = Viewer::new(entries(3), 0, None, RawMode::default());
        viewer.shown_factor = 0.5;
        let anchor = vec2(100.0, 40.0);
        viewer.zoom_to(1.0, anchor);
        assert_eq!(viewer.zoom, Zoom::Factor(1.0));
        // The point under the anchor was at (anchor - pan) / factor before and after.
        let before = anchor / 0.5;
        let after = (anchor - viewer.pan) / 1.0;
        assert!((before - after).length() < 1e-4);
        viewer.step(1);
        assert_eq!(viewer.zoom, Zoom::Fit);
        assert_eq!(viewer.pan, Vec2::ZERO);
    }

    #[test]
    fn adopt_keeps_the_current_image() {
        let all = entries(5);
        let single: Arc<[ImageEntry]> = Arc::from(vec![all[3].clone()]);
        let mut viewer = Viewer::new(single, 0, None, RawMode::default());
        viewer.awaits_folder = true;
        viewer.adopt(all, 0);
        assert_eq!(viewer.index, 3);
        assert_eq!(viewer.images.len(), 5);
        assert!(!viewer.awaits_folder);
    }
}
