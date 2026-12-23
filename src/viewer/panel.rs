//! The panel beside the viewer: LUT folder, LUT and strength, the RAW sliders, Save copy.

use std::path::Path;

use egui::{RichText, Slider, Stroke, Ui, vec2};

use crate::command::{Command, Setting};
use crate::media::develop::{Control, Develop};
use crate::theme;

const WIDTH: f32 = 268.0;
const MARGIN: i8 = 16;
/// The LUT list scrolls beyond this height, leaving room for the sliders below.
const LIST_HEIGHT: f32 = 150.0;

pub struct Panel<'a> {
    /// The photo on screen.
    pub photo: Option<&'a Path>,
    pub folder: Option<&'a Path>,
    /// The `.cube` files of the folder.
    pub files: &'a [String],
    pub chosen: Option<&'a str>,
    pub strength: u8,
    pub on: bool,
    /// The RAW settings of the photo, or why it takes none.
    pub develop: Result<Develop, &'a str>,
    /// Whether a look or settings are on the picture, so that there is something to save.
    pub active: bool,
}

#[derive(Default)]
pub struct Response {
    pub commands: Vec<Command>,
    /// A slider is being dragged.
    pub sliding: bool,
}

impl Panel<'_> {
    pub fn show(&self, ui: &mut Ui) -> Response {
        let mut response = Response::default();
        let frame = egui::Frame::new()
            .fill(theme::HEADER)
            .inner_margin(egui::Margin::same(MARGIN));
        egui::Panel::right("look")
            .exact_size(WIDTH)
            .resizable(false)
            .frame(frame)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| self.contents(ui, &mut response));
            });
        response
    }

    fn contents(&self, ui: &mut Ui, response: &mut Response) {
        heading(ui, "LUT folder");
        ui.horizontal(|ui| {
            if theme::button(
                ui,
                "Choose\u{2026}",
                theme::INK,
                "Choose a folder of .cube files",
            ) {
                response.commands.push(Command::ChooseLutFolder);
            }
            if let Some(folder) = self.folder {
                let name = folder.file_name().unwrap_or(folder.as_os_str());
                let text = text(&name.to_string_lossy(), theme::MUTED);
                ui.add(egui::Label::new(text).truncate())
                    .on_hover_text(folder.display().to_string());
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt("luts")
            .max_height(LIST_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| self.list(ui, response));
        if self.folder.is_some() && self.files.is_empty() {
            ui.label(text("No .cube files in this folder", theme::MUTED));
        }

        ui.add_space(14.0);
        row(ui, "Strength", heading, &format!("{}%", self.strength));
        let mut strength = self.strength;
        ui.spacing_mut().slider_width = ui.available_width();
        let slider = Slider::new(&mut strength, 0..=100).trailing_fill(true);
        if slide(ui, slider, "Double click: 100 %", response) {
            strength = 100;
        }
        if strength != self.strength {
            let setting = Setting::LutStrength(strength);
            response.commands.push(Command::Set(setting));
        }
        if !self.on && self.chosen.is_some() {
            ui.label(text("The LUT is off \u{b7} V turns it on", theme::MUTED));
        }

        ui.add_space(16.0);
        heading(ui, "RAW develop");
        match self.develop {
            // Each photo has sliders of its own: a drag ends when the next photo is shown.
            Ok(settings) => {
                ui.push_id(self.photo, |ui| sliders(ui, settings, response));
            }
            Err(reason) => {
                ui.label(text(reason, theme::MUTED));
            }
        }

        ui.add_space(14.0);
        let label = RichText::new("Save copy (Ctrl+E)").font(theme::body(12.0));
        let button = egui::Button::new(label)
            .fill(theme::BUTTON)
            .stroke(Stroke::new(1.0, theme::BUTTON_BORDER))
            .corner_radius(8.0)
            .min_size(vec2(ui.available_width(), 28.0));
        let save = ui
            .add_enabled(self.active, button)
            .on_hover_text("A new JPEG beside the original, as shown");
        if save.clicked() {
            response.commands.push(Command::SaveCopy);
        }
    }

    fn list(&self, ui: &mut Ui, response: &mut Response) {
        let entries = std::iter::once(None).chain(self.files.iter().map(Some));
        for file in entries {
            let name = file.map(String::as_str);
            let label = name.map_or("None", stem);
            let color = if name == self.chosen {
                theme::ACCENT
            } else {
                theme::INK
            };
            let button = egui::Button::selectable(name == self.chosen, text(label, color))
                .truncate()
                .min_size(vec2(ui.available_width(), 22.0));
            if ui.add(button).clicked() {
                let setting = Setting::Lut(name.map(str::to_owned));
                response.commands.push(Command::Set(setting));
            }
        }
    }
}

/// The seven RAW sliders and the button that takes them all back.
fn sliders(ui: &mut Ui, settings: Develop, response: &mut Response) {
    for control in Control::ALL {
        let stored = settings.get(control);
        let shown = f32::from(stored) / control.scale();
        let value_text = match control {
            _ if stored == 0 => "0".to_owned(),
            Control::Exposure => format!("{shown:+.2} EV"),
            _ => format!("{shown:+}"),
        };
        row(ui, control.label(), label, &value_text);
        let limit = f32::from(control.limit()) / control.scale();
        let step = if control == Control::Exposure {
            0.05
        } else {
            1.0
        };
        let mut value = shown;
        ui.spacing_mut().slider_width = ui.available_width();
        let slider = Slider::new(&mut value, -limit..=limit).step_by(step);
        if slide(ui, slider, "Double click: 0", response) {
            value = 0.0;
        }
        if let Some(value) = control.stored(value).filter(|value| *value != stored) {
            response.commands.push(Command::Develop(control, value));
        }
    }
    ui.add_space(4.0);
    let reset = ui
        .add_enabled_ui(!settings.is_neutral(), |ui| {
            theme::button(ui, "Reset", theme::INK, "Take all settings back")
        })
        .inner;
    if reset {
        response.commands.push(Command::ResetDevelop);
    }
}

/// A slider across the panel. True when it was double clicked.
fn slide(ui: &mut Ui, slider: Slider<'_>, tooltip: &str, response: &mut Response) -> bool {
    let slider = ui.add(slider.show_value(false)).on_hover_text(tooltip);
    response.sliding |= slider.dragged();
    // A slider senses drags only; clicks have to be asked for.
    slider.interact(egui::Sense::click()).double_clicked()
}

/// A name on the left and its value on the right.
fn row(ui: &mut Ui, name: &str, show: fn(&mut Ui, &str), value: &str) {
    ui.horizontal(|ui| {
        show(ui, name);
        // On the name's baseline, not on the row's top.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
            let value = RichText::new(value).font(theme::mono(12.0));
            ui.label(value.color(theme::ACCENT));
        });
    });
}

fn label(ui: &mut Ui, name: &str) {
    ui.label(text(name, theme::INK));
}

/// A LUT file's name without `.cube`.
pub fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn heading(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(theme::strong(13.0))
            .color(theme::INK),
    );
}

fn text(content: &str, color: egui::Color32) -> RichText {
    RichText::new(content).font(theme::body(12.0)).color(color)
}
