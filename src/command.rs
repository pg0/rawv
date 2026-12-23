//! Everything the app can be told to do. Keys, mouse, buttons and scripts all go through here.

use std::path::PathBuf;

use egui::{Key, Modifiers};

use crate::config::{ArrowAction, WheelAction};
use crate::library::listing::SortOrder;
use crate::media::develop::Control;
use crate::media::load::RawMode;
use crate::viewer::crop::AspectRatio;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// A value for one setting. `Command::Set` is the only way a setting changes; keys that
/// step through a setting's values send it with the next value.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Wheel(WheelAction),
    Arrows(ArrowAction),
    Raw(RawMode),
    /// Size limit of the developed RAW cache in gigabytes; 0 turns it off.
    RawCache(u32),
    Info(bool),
    Nested(bool),
    /// A thumbnail size preset, by its scale.
    ThumbSize(f32),
    Sort(SortOrder),
    /// The folder the `.cube` files are listed from.
    LutFolder(PathBuf),
    /// The file name of the LUT in that folder; `None` for no LUT.
    Lut(Option<String>),
    /// How much of the LUT is applied, in percent.
    LutStrength(u8),
    LutOn(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Opens a folder in the gallery or a file in the viewer.
    Open(PathBuf),
    OpenFolderDialog,
    GoParent,
    Refresh,
    Select(Direction),
    /// Moves the selection several rows up or down.
    SelectPage(Direction),
    SelectFirst,
    SelectLast,
    OpenSelected,
    /// Opens image `index` of gallery roll `roll` in the viewer.
    OpenImage {
        roll: usize,
        index: usize,
    },
    ToggleRoll(usize),
    /// Selects image `index` of roll `roll` in the gallery.
    SelectImage {
        roll: usize,
        index: usize,
    },
    /// Opens the viewed or selected image in the program Windows uses for its file type.
    OpenExternally,
    /// Shows the viewed or selected image's file in Explorer.
    ShowInFolder,
    /// Starts dragging image `index` of roll `roll` out of the window, to drop its file
    /// into another program.
    DragOut {
        roll: usize,
        index: usize,
    },
    ToggleAllRolls,
    /// Switches between rolls for direct subfolders and rolls for every nested subfolder.
    ToggleNested,
    /// Multiplies the thumbnail size.
    ScaleThumbs(f32),
    /// Switches to the next thumbnail size preset.
    CycleThumbSize,
    CycleSort,
    Next,
    Prev,
    First,
    Last,
    /// An arrow key in the viewer: moves a zoomed-in image or steps, as `Config::arrows` says.
    Arrow(Direction),
    /// Switches what the arrow keys do in the viewer.
    ToggleArrowAction,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    /// Switches how RAW files are shown: camera preview, automatic, developed.
    CycleRawMode,
    /// Switches the size limit of the developed RAW cache.
    CycleRawCache,
    /// Deletes the stored thumbnails and developed RAW images.
    ClearCaches,
    /// Gives one setting a value.
    Set(Setting),
    /// Shows or hides the LUT panel beside the viewer.
    ToggleLookPanel,
    /// Turns the chosen LUT on or off.
    ToggleLut,
    /// Asks for the LUT folder.
    ChooseLutFolder,
    /// Writes the picture as shown, with the look, as a new JPEG beside the original.
    SaveCopy,
    /// Gives one RAW setting of the viewed photo a value, in stored units.
    Develop(Control, i16),
    /// Takes all RAW settings of the viewed photo back.
    ResetDevelop,
    ToggleInfo,
    /// Swaps what the wheel and Ctrl+wheel do in the viewer: zoom or step.
    ToggleWheelAction,
    ToggleHelp,
    ToggleSettings,
    RotateCw,
    RotateCcw,
    Rotate180,
    /// Gives the viewed or selected image 1 to 5 stars; 0 takes the rating away.
    Rate(i8),
    /// Marks the image as rejected, or takes that mark away.
    ToggleReject,
    ToggleFullscreen,
    /// Removes the viewed or selected image: to the recycle bin where there is one.
    Remove,
    /// Cuts the view down to the marked area.
    Crop,
    /// Sets the shape a marked area keeps. The shape already set is turned on its side.
    CropRatio(AspectRatio),
    /// Writes the cropped picture as a new file beside the original. Crops to the marked
    /// area first where there is one.
    SaveCrop,
    /// Writes the cropped picture in the place of the original, which goes to the recycle
    /// bin where there is one. Crops to the marked area first where there is one.
    Overwrite,
    /// Takes the marked area and the crop away.
    ResetCrop,
    /// Puts the viewed or selected picture on the clipboard: the marked or cropped part of it.
    CopyImage,
    /// Puts the full path of the viewed or selected image on the clipboard.
    CopyPath,
    /// Puts the file name of the viewed or selected image on the clipboard.
    CopyName,
    /// Answers yes to the open question: delete for good, or save the crop.
    Accept,
    /// Answers no to the open question: keep the file, or leave the crop unsaved.
    Discard,
    /// Leaves the innermost thing: a question, help or settings, then viewer, then fullscreen.
    Escape,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Gallery,
    Viewer,
    /// A question is open. Only its own keys work.
    Confirm,
}

impl Mode {
    /// Whether a binding made for `binding` (`None`: gallery and viewer) works in this mode.
    fn takes(self, binding: Option<Mode>) -> bool {
        match self {
            Self::Confirm => binding == Some(Self::Confirm),
            mode => binding.is_none_or(|bound| bound == mode),
        }
    }
}

struct Binding {
    modifiers: Modifiers,
    key: Key,
    mode: Option<Mode>,
    command: fn() -> Command,
    /// Key label and description for the help overlay; `None` for alternate keys.
    help: Option<(&'static str, &'static str)>,
}

const fn bind(
    modifiers: Modifiers,
    key: Key,
    mode: Option<Mode>,
    command: fn() -> Command,
    help: Option<(&'static str, &'static str)>,
) -> Binding {
    Binding {
        modifiers,
        key,
        mode,
        command,
        help,
    }
}

const NONE: Modifiers = Modifiers::NONE;
const SHIFT: Modifiers = Modifiers::SHIFT;
const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};
const GALLERY: Option<Mode> = Some(Mode::Gallery);
const VIEWER: Option<Mode> = Some(Mode::Viewer);
const CONFIRM: Option<Mode> = Some(Mode::Confirm);

#[rustfmt::skip]
const BINDINGS: &[Binding] = &[
    bind(NONE, Key::ArrowRight, VIEWER, || Command::Arrow(Direction::Right), Some(("Arrows", "Move a zoomed-in image, or step (see settings)"))),
    bind(NONE, Key::ArrowLeft, VIEWER, || Command::Arrow(Direction::Left), None),
    bind(NONE, Key::ArrowUp, VIEWER, || Command::Arrow(Direction::Up), None),
    bind(NONE, Key::ArrowDown, VIEWER, || Command::Arrow(Direction::Down), None),
    bind(NONE, Key::Space, VIEWER, || Command::Next, Some(("Space / Page Down", "Next image"))),
    bind(NONE, Key::PageDown, VIEWER, || Command::Next, None),
    bind(NONE, Key::Backspace, VIEWER, || Command::Prev, Some(("Backspace / Page Up", "Previous image"))),
    bind(NONE, Key::PageUp, VIEWER, || Command::Prev, None),
    bind(NONE, Key::Home, VIEWER, || Command::First, Some(("Home", "First image"))),
    bind(NONE, Key::End, VIEWER, || Command::Last, Some(("End", "Last image"))),
    bind(NONE, Key::Plus, VIEWER, || Command::ZoomIn, Some(("+", "Zoom in"))),
    bind(NONE, Key::Equals, VIEWER, || Command::ZoomIn, None),
    bind(NONE, Key::Minus, VIEWER, || Command::ZoomOut, Some(("-", "Zoom out"))),
    bind(NONE, Key::Slash, VIEWER, || Command::ZoomFit, Some(("/ or Middle click", "Fit to window"))),
    bind(NONE, Key::I, VIEWER, || Command::ToggleInfo, Some(("I", "Info line"))),
    bind(NONE, Key::D, VIEWER, || Command::ToggleLookPanel, Some(("D", "Panel: LUT and RAW settings"))),
    bind(NONE, Key::V, VIEWER, || Command::ToggleLut, Some(("V", "LUT on / off"))),
    bind(CTRL, Key::E, VIEWER, || Command::SaveCopy, Some(("Ctrl+E", "Save copy: a new JPEG as shown"))),
    bind(NONE, Key::Enter, VIEWER, || Command::Escape, Some(("Enter", "Back to folder"))),
    bind(NONE, Key::C, VIEWER, || Command::Crop, Some(("Drag / C", "Mark an area / crop to it"))),
    bind(CTRL_SHIFT, Key::S, VIEWER, || Command::SaveCrop, Some(("Ctrl+Shift+S", "Save crop: a new file beside the original"))),
    bind(CTRL, Key::S, VIEWER, || Command::Overwrite, Some(("Ctrl+S", "Save: the crop replaces the original (JPEG, PNG)"))),
    bind(NONE, Key::ArrowRight, GALLERY, || Command::Select(Direction::Right), Some(("Arrows", "Move selection"))),
    bind(NONE, Key::ArrowLeft, GALLERY, || Command::Select(Direction::Left), None),
    bind(NONE, Key::ArrowUp, GALLERY, || Command::Select(Direction::Up), None),
    bind(NONE, Key::ArrowDown, GALLERY, || Command::Select(Direction::Down), None),
    bind(NONE, Key::PageUp, GALLERY, || Command::SelectPage(Direction::Up), Some(("Page Up / Down", "Move selection several rows"))),
    bind(NONE, Key::PageDown, GALLERY, || Command::SelectPage(Direction::Down), None),
    bind(NONE, Key::Home, GALLERY, || Command::SelectFirst, Some(("Home / End", "First / last image"))),
    bind(NONE, Key::End, GALLERY, || Command::SelectLast, None),
    bind(NONE, Key::Enter, GALLERY, || Command::OpenSelected, Some(("Enter / Click", "Open image"))),
    bind(NONE, Key::Backspace, GALLERY, || Command::GoParent, Some(("Backspace", "Parent folder"))),
    bind(NONE, Key::A, GALLERY, || Command::ToggleAllRolls, Some(("A", "Expand / collapse all"))),
    bind(NONE, Key::N, GALLERY, || Command::ToggleNested, Some(("N", "All nested subfolders as rolls"))),
    bind(NONE, Key::S, GALLERY, || Command::CycleSort, Some(("S", "Change sort order"))),
    bind(NONE, Key::Plus, GALLERY, || Command::ScaleThumbs(1.15), Some(("+ / Ctrl+Wheel", "Larger thumbnails"))),
    bind(NONE, Key::Equals, GALLERY, || Command::ScaleThumbs(1.15), None),
    bind(NONE, Key::Minus, GALLERY, || Command::ScaleThumbs(1.0 / 1.15), Some(("-", "Smaller thumbnails"))),
    bind(NONE, Key::T, GALLERY, || Command::CycleThumbSize, Some(("T", "Thumbnail size S / M / L"))),
    bind(NONE, Key::F5, GALLERY, || Command::Refresh, Some(("F5", "Reload folder"))),
    bind(NONE, Key::R, None, || Command::RotateCw, Some(("R", "Rotate 90\u{b0} clockwise"))),
    bind(SHIFT, Key::R, None, || Command::RotateCcw, Some(("L / Shift+R", "Rotate 90\u{b0} counter-clockwise"))),
    bind(NONE, Key::L, None, || Command::RotateCcw, None),
    bind(NONE, Key::U, None, || Command::Rotate180, Some(("U", "Rotate 180\u{b0}"))),
    bind(NONE, Key::W, None, || Command::ToggleWheelAction, Some(("W", "Wheel zooms or steps (Ctrl+Wheel: the other)"))),
    bind(NONE, Key::P, None, || Command::CycleRawMode, Some(("P", "RAW: camera preview / automatic / full size"))),
    bind(NONE, Key::Num1, None, || Command::Rate(1), Some(("1 - 5", "Rate with stars"))),
    bind(NONE, Key::Num2, None, || Command::Rate(2), None),
    bind(NONE, Key::Num3, None, || Command::Rate(3), None),
    bind(NONE, Key::Num4, None, || Command::Rate(4), None),
    bind(NONE, Key::Num5, None, || Command::Rate(5), None),
    bind(NONE, Key::Num0, None, || Command::Rate(0), Some(("0", "Remove the rating"))),
    bind(NONE, Key::X, None, || Command::ToggleReject, Some(("X", "Reject / take back"))),
    bind(NONE, Key::F, None, || Command::ToggleFullscreen, Some(("F / F11 / Double click", "Fullscreen"))),
    bind(NONE, Key::F11, None, || Command::ToggleFullscreen, None),
    bind(NONE, Key::Delete, None, || Command::Remove, Some(("Delete", "Move image to the recycle bin"))),
    bind(CTRL_SHIFT, Key::C, None, || Command::CopyPath, Some(("Ctrl+C / Ctrl+Shift+C", "Copy the image / its path"))),
    bind(NONE, Key::Enter, CONFIRM, || Command::Accept, None),
    bind(NONE, Key::N, CONFIRM, || Command::Discard, None),
    bind(NONE, Key::Escape, CONFIRM, || Command::Escape, None),
    bind(NONE, Key::O, None, || Command::OpenFolderDialog, Some(("O", "Open folder"))),
    bind(NONE, Key::Comma, None, || Command::ToggleSettings, Some((",", "Settings"))),
    bind(NONE, Key::H, None, || Command::ToggleHelp, Some(("H / F1", "This help"))),
    bind(NONE, Key::F1, None, || Command::ToggleHelp, None),
    bind(NONE, Key::Escape, None, || Command::Escape, Some(("Esc", "Close / back"))),
    bind(NONE, Key::Q, None, || Command::Quit, Some(("Q", "Quit"))),
];

/// A key that egui reports only as typed text, such as `*` on the number pad.
struct TextBinding {
    text: &'static str,
    mode: Option<Mode>,
    command: fn() -> Command,
    help: (&'static str, &'static str),
}

const TEXT_BINDINGS: &[TextBinding] = &[TextBinding {
    text: "*",
    mode: VIEWER,
    command: || Command::ZoomActual,
    help: ("*", "100 %"),
}];

/// Commands for the keys pressed this frame.
pub fn from_keyboard(ctx: &egui::Context, mode: Mode) -> Vec<Command> {
    ctx.input_mut(|input| {
        // Bindings with modifiers are checked first so Shift+R does not also trigger R.
        let mut ordered: Vec<&Binding> = BINDINGS.iter().collect();
        ordered.sort_by_key(|binding| binding.modifiers == NONE);
        let mut commands: Vec<Command> = ordered
            .into_iter()
            .filter(|binding| mode.takes(binding.mode))
            .filter(|binding| input.consume_key(binding.modifiers, binding.key))
            .map(|binding| (binding.command)())
            .collect();
        for event in &input.events {
            // The window turns Ctrl+C into a copy event instead of a key press.
            if matches!(event, egui::Event::Copy) && mode.takes(None) {
                commands.push(Command::CopyImage);
            }
            let egui::Event::Text(typed) = event else {
                continue;
            };
            let typed_bindings = TEXT_BINDINGS
                .iter()
                .filter(|binding| mode.takes(binding.mode))
                .filter(|binding| binding.text == typed);
            commands.extend(typed_bindings.map(|binding| (binding.command)()));
        }
        commands
    })
}

/// Key and description pairs for the help overlay.
pub fn help_lines(mode: Mode) -> Vec<(&'static str, &'static str)> {
    let shown = |binding_mode: Option<Mode>| mode.takes(binding_mode);
    let keys = BINDINGS
        .iter()
        .filter(|binding| shown(binding.mode))
        .filter_map(|binding| binding.help);
    let typed = TEXT_BINDINGS
        .iter()
        .filter(|binding| shown(binding.mode))
        .map(|binding| binding.help);
    keys.chain(typed).collect()
}

/// Parses a script word such as `next`, `rotate-cw` or `open:C:\photos`.
pub fn parse(text: &str) -> Option<Command> {
    let (name, argument) = match text.split_once(':') {
        Some((name, argument)) => (name, Some(argument)),
        None => (text, None),
    };
    let command = match (name.trim(), argument) {
        ("open", Some(path)) => Command::Open(PathBuf::from(path.trim())),
        ("parent", None) => Command::GoParent,
        ("refresh", None) => Command::Refresh,
        ("left", None) => Command::Select(Direction::Left),
        ("right", None) => Command::Select(Direction::Right),
        ("up", None) => Command::Select(Direction::Up),
        ("down", None) => Command::Select(Direction::Down),
        ("page-up", None) => Command::SelectPage(Direction::Up),
        ("page-down", None) => Command::SelectPage(Direction::Down),
        ("select-first", None) => Command::SelectFirst,
        ("select-last", None) => Command::SelectLast,
        ("open-selected", None) => Command::OpenSelected,
        ("open-externally", None) => Command::OpenExternally,
        ("show-in-folder", None) => Command::ShowInFolder,
        ("toggle-all", None) => Command::ToggleAllRolls,
        ("nested", None) => Command::ToggleNested,
        ("thumbs-larger", None) => Command::ScaleThumbs(1.15),
        ("thumbs-smaller", None) => Command::ScaleThumbs(1.0 / 1.15),
        ("thumb-size", None) => Command::CycleThumbSize,
        ("sort", None) => Command::CycleSort,
        ("next", None) => Command::Next,
        ("prev", None) => Command::Prev,
        ("arrow-left", None) => Command::Arrow(Direction::Left),
        ("arrow-right", None) => Command::Arrow(Direction::Right),
        ("arrow-up", None) => Command::Arrow(Direction::Up),
        ("arrow-down", None) => Command::Arrow(Direction::Down),
        ("first", None) => Command::First,
        ("last", None) => Command::Last,
        ("zoom-in", None) => Command::ZoomIn,
        ("zoom-out", None) => Command::ZoomOut,
        ("zoom-fit", None) => Command::ZoomFit,
        ("zoom-actual", None) => Command::ZoomActual,
        ("raw-mode", None) => Command::CycleRawMode,
        ("raw-cache", None) => Command::CycleRawCache,
        ("clear-caches", None) => Command::ClearCaches,
        ("info", None) => Command::ToggleInfo,
        ("lut-panel", None) => Command::ToggleLookPanel,
        ("lut-toggle", None) => Command::ToggleLut,
        ("lut-folder", Some(path)) => Command::Set(Setting::LutFolder(PathBuf::from(path.trim()))),
        ("lut", Some(name)) => {
            let name = Some(name.trim()).filter(|name| *name != "none");
            Command::Set(Setting::Lut(name.map(str::to_owned)))
        }
        ("lut-strength", Some(percent)) => Command::Set(Setting::LutStrength(
            percent
                .trim()
                .parse()
                .ok()
                .filter(|percent| *percent <= 100)?,
        )),
        ("save-copy", None) => Command::SaveCopy,
        ("develop", Some(setting)) => {
            let (name, value) = setting.split_once('=')?;
            let control = Control::ALL
                .into_iter()
                .find(|control| control.label().eq_ignore_ascii_case(name.trim()))?;
            Command::Develop(control, control.stored(value.trim().parse().ok()?)?)
        }
        ("develop-reset", None) => Command::ResetDevelop,
        ("wheel-action", None) => Command::ToggleWheelAction,
        ("arrow-action", None) => Command::ToggleArrowAction,
        ("help", None) => Command::ToggleHelp,
        ("settings", None) => Command::ToggleSettings,
        ("rotate-cw", None) => Command::RotateCw,
        ("rotate-ccw", None) => Command::RotateCcw,
        ("rotate-180", None) => Command::Rotate180,
        ("rate", Some(stars)) => Command::Rate(
            stars
                .trim()
                .parse()
                .ok()
                .filter(|stars| (0..=5).contains(stars))?,
        ),
        ("reject", None) => Command::ToggleReject,
        ("fullscreen", None) => Command::ToggleFullscreen,
        ("remove", None) => Command::Remove,
        ("crop", None) => Command::Crop,
        ("crop-ratio", Some(ratio)) => Command::CropRatio(AspectRatio::from_label(ratio)?),
        ("save-crop", None) => Command::SaveCrop,
        ("overwrite", None) => Command::Overwrite,
        ("reset-crop", None) => Command::ResetCrop,
        ("copy-image", None) => Command::CopyImage,
        ("copy-path", None) => Command::CopyPath,
        ("copy-name", None) => Command::CopyName,
        ("accept", None) => Command::Accept,
        ("discard", None) => Command::Discard,
        ("escape", None) => Command::Escape,
        ("quit", None) => Command::Quit,
        _ => return None,
    };
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script_words() {
        assert_eq!(parse("next"), Some(Command::Next));
        assert_eq!(parse(" rotate-cw "), Some(Command::RotateCw));
        assert_eq!(
            parse(r"open:C:\photos\roll 1"),
            Some(Command::Open(PathBuf::from(r"C:\photos\roll 1")))
        );
        assert_eq!(parse("rate:4"), Some(Command::Rate(4)));
        assert_eq!(parse("rate:9"), None);
        assert_eq!(
            parse("crop-ratio:16:9"),
            Some(Command::CropRatio(AspectRatio::SixteenNine))
        );
        assert_eq!(parse("crop-ratio:7:5"), None);
        assert_eq!(parse("nonsense"), None);
        assert_eq!(parse("next:extra"), None);
    }

    #[test]
    fn every_mode_lists_help_without_duplicates() {
        for mode in [Mode::Gallery, Mode::Viewer] {
            let lines = help_lines(mode);
            assert!(lines.len() > 8);
            let mut descriptions: Vec<&str> = lines.iter().map(|(_, text)| *text).collect();
            descriptions.sort_unstable();
            let before = descriptions.len();
            descriptions.dedup();
            assert_eq!(before, descriptions.len());
        }
    }
}
