//! Marking a part of the viewed picture and cutting the view down to it.
//!
//! Areas are normalized: 0 to 1 across the picture as shown, after orientation.

use egui::{Color32, Painter, Pos2, Rect, RichText, Stroke, Ui, Vec2, pos2, vec2};

use crate::command::Command;
use crate::media::crop::Area;
use crate::theme;

/// Selections smaller than this many screen points on a side count as a click.
const MIN_SELECTION_POINTS: f32 = 4.0;

/// The shape a selection keeps while it is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AspectRatio {
    #[default]
    Free,
    /// The shape of the whole picture.
    Original,
    Square,
    ThreeTwo,
    FourThree,
    FiveFour,
    SixteenNine,
    /// A phone's screen, 19.5:9, upright unless turned: for wallpapers.
    Phone,
}

impl AspectRatio {
    pub const ALL: [Self; 8] = [
        Self::Free,
        Self::Original,
        Self::Square,
        Self::ThreeTwo,
        Self::FourThree,
        Self::FiveFour,
        Self::SixteenNine,
        Self::Phone,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Original => "Original",
            Self::Square => "1:1",
            Self::ThreeTwo => "3:2",
            Self::FourThree => "4:3",
            Self::FiveFour => "5:4",
            Self::SixteenNine => "16:9",
            Self::Phone => "Phone",
        }
    }

    /// What the shape is for, where its label does not say it.
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::Phone => Some("Phone wallpaper: 9:19.5, the screen of current phones"),
            _ => None,
        }
    }

    /// Whether the shape can stand on its side: its sides differ.
    pub fn turns(self) -> bool {
        !matches!(self, Self::Free | Self::Square)
    }

    /// Whether the shape lies on its side: as `tall` says, else as the drag goes
    /// (`drag_wide`). The picture's own shape stands as the picture does unless turned.
    fn lies(self, tall: Option<bool>, drag_wide: bool, original: f32) -> bool {
        let as_is = match self {
            Self::Original => original >= 1.0,
            Self::Phone => false,
            _ => drag_wide,
        };
        tall.map_or(as_is, |tall| !tall)
    }

    /// The label, its sides swapped where the shape stands upright: 16:9 becomes 9:16.
    pub fn label_for(self, tall: bool) -> String {
        match self.label().split_once(':') {
            Some((wide, high)) if tall && self.turns() => format!("{high}:{wide}"),
            _ => self.label().to_owned(),
        }
    }

    /// The ratio named like its label, in any case.
    pub fn from_label(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|ratio| ratio.label().eq_ignore_ascii_case(text.trim()))
    }

    /// Width over height in pixels, upright or on its side as `wide` asks. `None` for a
    /// free shape.
    fn width_over_height(self, original: f32, wide: bool) -> Option<f32> {
        let landscape = match self {
            Self::Free => return None,
            Self::Original => original.max(1.0 / original.max(f32::EPSILON)),
            Self::Square => 1.0,
            Self::ThreeTwo => 1.5,
            Self::FourThree => 4.0 / 3.0,
            Self::FiveFour => 1.25,
            Self::SixteenNine => 16.0 / 9.0,
            Self::Phone => 19.5 / 9.0,
        };
        Some(if wide { landscape } else { 1.0 / landscape })
    }
}

/// The marked and the applied part of the viewed picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crop {
    /// The marked part of the picture as shown, which may already be cut down.
    pub selection: Option<Rect>,
    /// The part of the whole picture the view is cut down to.
    pub applied: Option<Rect>,
    /// Whether `applied` is written to a file.
    pub saved: bool,
}

impl Crop {
    pub fn is_unsaved(&self) -> bool {
        self.applied.is_some() && !self.saved
    }

    /// The part of the whole picture that is shown.
    pub fn shown(&self) -> Rect {
        self.applied.unwrap_or(crate::draw::WHOLE)
    }

    /// The part of the whole picture the selection marks.
    pub fn marked(&self) -> Option<Rect> {
        self.selection
            .map(|selection| within(self.shown(), selection))
    }

    /// Cuts the view down to the selection. False when nothing is marked.
    pub fn apply(&mut self) -> bool {
        let Some(marked) = self.marked() else {
            return false;
        };
        self.applied = Some(marked);
        self.selection = None;
        self.saved = false;
        true
    }

    /// Follows the picture turning clockwise by `quarter_turns`.
    pub fn rotate(&mut self, quarter_turns: u8) {
        for _ in 0..quarter_turns % 4 {
            self.selection = self.selection.map(turned_cw);
            self.applied = self.applied.map(turned_cw);
        }
    }
}

/// How a drag that marks an area goes on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    /// A new selection from the point the drag started at.
    Draw { anchor: Pos2 },
    /// The selection follows the pointer, held at `grab` from its top left corner.
    Move { grab: Vec2 },
}

/// The area `part` of `outer`, both normalized, `part` relative to `outer`.
pub fn within(outer: Rect, part: Rect) -> Rect {
    Rect::from_min_max(
        outer.min + part.min.to_vec2() * outer.size(),
        outer.min + part.max.to_vec2() * outer.size(),
    )
}

/// The rectangle a quarter turn clockwise moves `rect` to: (u, v) goes to (1 - v, u).
pub fn turned_cw(rect: Rect) -> Rect {
    Rect::from_min_max(
        pos2(1.0 - rect.max.y, rect.min.x),
        pos2(1.0 - rect.min.y, rect.max.x),
    )
}

pub fn to_area(rect: Rect) -> Area {
    Area {
        min: [rect.min.x, rect.min.y],
        max: [rect.max.x, rect.max.y],
    }
}

fn unit(point: Pos2) -> Pos2 {
    point.clamp(Pos2::ZERO, pos2(1.0, 1.0))
}

/// The selection a drawing drag from `anchor` to `pointer` makes, held to `ratio`, upright
/// where `tall` says so and as the drag goes where it says nothing. `aspect` is the shown
/// picture's width over height, `original` the whole picture's.
pub fn drawn(
    anchor: Pos2,
    pointer: Pos2,
    ratio: AspectRatio,
    tall: Option<bool>,
    aspect: f32,
    original: f32,
) -> Rect {
    let anchor = unit(anchor);
    let pointer = unit(pointer);
    // In units of the picture's height: x reaches to `aspect`.
    let reach = vec2((pointer.x - anchor.x) * aspect, pointer.y - anchor.y);
    let wide = ratio.lies(tall, reach.x.abs() >= reach.y.abs(), original);
    let Some(shape) = ratio.width_over_height(original, wide) else {
        return Rect::from_two_pos(anchor, pointer);
    };
    let width = reach.x.abs().max(reach.y.abs() * shape);
    let height = width / shape;
    let room_x = if reach.x >= 0.0 {
        1.0 - anchor.x
    } else {
        anchor.x
    } * aspect;
    let room_y = if reach.y >= 0.0 {
        1.0 - anchor.y
    } else {
        anchor.y
    };
    let scale = (room_x / width.max(f32::EPSILON))
        .min(room_y / height.max(f32::EPSILON))
        .min(1.0);
    let size = vec2(
        width * scale / aspect * reach.x.signum(),
        height * scale * reach.y.signum(),
    );
    Rect::from_two_pos(anchor, anchor + size)
}

/// `selection` reshaped to `ratio` about its centre, inside its old bounds, upright where
/// `tall` says so and standing as it stood where it says nothing.
pub fn reshaped(
    selection: Rect,
    ratio: AspectRatio,
    tall: Option<bool>,
    aspect: f32,
    original: f32,
) -> Rect {
    let width = selection.width() * aspect;
    let height = selection.height();
    let wide = ratio.lies(tall, width >= height, original);
    let Some(shape) = ratio.width_over_height(original, wide) else {
        return selection;
    };
    let size = if width / height.max(f32::EPSILON) > shape {
        vec2(height * shape, height)
    } else {
        vec2(width, width / shape)
    };
    Rect::from_center_size(selection.center(), vec2(size.x / aspect, size.y))
}

/// Whether `selection` is higher than wide in pixels of a picture `aspect` wide over high.
pub fn is_tall(selection: Rect, aspect: f32) -> bool {
    selection.height() > selection.width() * aspect
}

/// `selection` stood on its other side about its centre: its width in pixels becomes its
/// height. Made smaller where it would not fit, and kept inside the picture.
pub fn stood_up(selection: Rect, aspect: f32) -> Rect {
    let size = vec2(selection.height() / aspect, selection.width() * aspect);
    let fit = (1.0 / size.x.max(f32::EPSILON))
        .min(1.0 / size.y.max(f32::EPSILON))
        .min(1.0);
    let turned = Rect::from_center_size(selection.center(), size * fit);
    moved(turned, turned.min)
}

/// `selection` moved so its top left corner is at `corner`, kept inside the picture.
pub fn moved(selection: Rect, corner: Pos2) -> Rect {
    let size = selection.size();
    let corner = corner.clamp(Pos2::ZERO, (pos2(1.0, 1.0) - size).max(Pos2::ZERO));
    Rect::from_min_size(corner, size)
}

/// Whether a selection is large enough on screen to keep.
pub fn is_meaningful(selection: Rect, picture_on_screen: Vec2) -> bool {
    let size = selection.size() * picture_on_screen;
    size.x >= MIN_SELECTION_POINTS && size.y >= MIN_SELECTION_POINTS
}

/// Darkens the picture outside the selection and frames it, with thirds and its size.
pub fn paint_selection(
    painter: &Painter,
    picture: Rect,
    selection: Rect,
    pixels: Option<[u32; 2]>,
) {
    let marked = Rect::from_min_max(
        picture.min + selection.min.to_vec2() * picture.size(),
        picture.min + selection.max.to_vec2() * picture.size(),
    );
    let shade = Color32::from_black_alpha(150);
    let bands = [
        Rect::from_min_max(picture.min, pos2(picture.max.x, marked.min.y)),
        Rect::from_min_max(pos2(picture.min.x, marked.max.y), picture.max),
        Rect::from_min_max(
            pos2(picture.min.x, marked.min.y),
            pos2(marked.min.x, marked.max.y),
        ),
        Rect::from_min_max(
            pos2(marked.max.x, marked.min.y),
            pos2(picture.max.x, marked.max.y),
        ),
    ];
    for band in bands {
        if band.is_positive() {
            painter.rect_filled(band, 0.0, shade);
        }
    }
    let thirds = Stroke::new(1.0, Color32::from_white_alpha(70));
    for share in [1.0 / 3.0, 2.0 / 3.0] {
        let x = marked.min.x + marked.width() * share;
        let y = marked.min.y + marked.height() * share;
        painter.vline(x, marked.y_range(), thirds);
        painter.hline(marked.x_range(), y, thirds);
    }
    painter.rect_stroke(
        marked,
        0.0,
        Stroke::new(1.5, theme::INK_BRIGHT),
        egui::StrokeKind::Outside,
    );
    if let Some([width, height]) = pixels {
        let text = format!("{width} \u{d7} {height}");
        let galley = painter.layout_no_wrap(text, theme::mono(11.0), theme::INK_BRIGHT);
        let place = marked.left_top() + vec2(6.0, 6.0);
        let back = Rect::from_min_size(place, galley.size()).expand2(vec2(5.0, 2.0));
        painter.rect_filled(back, 4.0, theme::OVERLAY);
        painter.galley(place, galley, theme::INK_BRIGHT);
    }
}

/// What the bar under the picture shows.
pub struct Bar<'a> {
    pub ratio: AspectRatio,
    /// Whether the chosen shape stands upright.
    pub tall: bool,
    pub crop: &'a Crop,
    /// Whether a crop can take the original's place.
    pub can_overwrite: bool,
}

/// The bar under the picture while something is marked or cut: the shapes to choose
/// from, and the buttons that crop, save and reset.
pub fn toolbar(ui: &Ui, bottom: f32, bar: &Bar<'_>) -> Vec<Command> {
    let Bar {
        ratio,
        tall,
        crop,
        can_overwrite,
    } = *bar;
    let mut commands = Vec::new();
    let frame = egui::Frame::new()
        .fill(theme::OVERLAY)
        .stroke(Stroke::new(1.0, theme::OVERLAY_BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(10, 8));
    let centre = ui.max_rect().center().x;
    egui::Area::new(ui.scope_id().with("crop-bar"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(pos2(centre, bottom))
        .show(ui.ctx(), |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for choice in AspectRatio::ALL {
                        let color = if choice == ratio {
                            theme::ACCENT
                        } else {
                            theme::INK
                        };
                        let chosen = choice == ratio;
                        let text = RichText::new(choice.label_for(tall))
                            .font(theme::body(12.0))
                            .color(color);
                        let response = ui.selectable_label(chosen, text);
                        let response = match choice.hint() {
                            Some(hint) => response.on_hover_text(hint),
                            None => response,
                        };
                        let response = if chosen && choice.turns() {
                            response.on_hover_text("Click again to turn all shapes on their side")
                        } else {
                            response
                        };
                        if response.clicked() {
                            commands.push(Command::CropRatio(choice));
                        }
                    }
                    if ratio.turns() {
                        let tooltip = if tall {
                            "Upright \u{b7} click to lay the shapes on their side"
                        } else {
                            "On its side \u{b7} click to stand the shapes upright"
                        };
                        let response = theme::button_response(ui, "", theme::ACCENT, tooltip);
                        let icon = if tall {
                            vec2(10.0, 15.0)
                        } else {
                            vec2(15.0, 10.0)
                        };
                        ui.painter().rect_stroke(
                            Rect::from_center_size(response.rect.center(), icon),
                            1.5,
                            Stroke::new(1.5, theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                        if response.clicked() {
                            commands.push(Command::CropRatio(ratio));
                        }
                    }
                    ui.add_space(10.0);
                    if crop.selection.is_some() {
                        if theme::button(
                            ui,
                            "Crop (C)",
                            theme::ACCENT,
                            "Cut the view down to the marked area",
                        ) {
                            commands.push(Command::Crop);
                        }
                    } else if crop.is_unsaved() {
                        let replaces = "Replace the original with the crop. \
                            The original goes to the recycle bin where the drive has one";
                        if can_overwrite
                            && theme::button(ui, "Save (Ctrl+S)", theme::ACCENT, replaces)
                        {
                            commands.push(Command::Overwrite);
                        }
                        let beside = "Write the crop as a new file beside the original";
                        let color = if can_overwrite {
                            theme::INK
                        } else {
                            theme::ACCENT
                        };
                        if theme::button(ui, "Save crop (Ctrl+Shift+S)", color, beside) {
                            commands.push(Command::SaveCrop);
                        }
                    }
                    if theme::button(ui, "Reset", theme::INK, "Show the whole picture again") {
                        commands.push(Command::ResetCrop);
                    }
                });
            });
        });
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rect, b: Rect) -> bool {
        (a.min - b.min).length() < 1e-4 && (a.max - b.max).length() < 1e-4
    }

    #[test]
    fn a_free_drag_marks_the_rectangle_between_its_ends() {
        let rect = drawn(
            pos2(0.6, 0.7),
            pos2(0.2, 0.1),
            AspectRatio::Free,
            None,
            1.5,
            1.5,
        );
        assert!(close(
            rect,
            Rect::from_min_max(pos2(0.2, 0.1), pos2(0.6, 0.7))
        ));
        let outside = drawn(
            pos2(0.5, 0.5),
            pos2(1.4, -0.3),
            AspectRatio::Free,
            None,
            1.5,
            1.5,
        );
        assert!(close(
            outside,
            Rect::from_min_max(pos2(0.5, 0.0), pos2(1.0, 0.5))
        ));
    }

    #[test]
    fn a_drag_with_a_ratio_keeps_the_shape_in_pixels() {
        // A 3:2 picture; a 1:1 drag must be square in pixels, so narrower than high in shares.
        let aspect = 1.5;
        let rect = drawn(
            pos2(0.1, 0.1),
            pos2(0.4, 0.3),
            AspectRatio::Square,
            None,
            aspect,
            aspect,
        );
        let pixels = rect.size() * vec2(aspect, 1.0);
        assert!((pixels.x - pixels.y).abs() < 1e-4, "{pixels:?}");
        assert!((rect.min - pos2(0.1, 0.1)).length() < 1e-6);
    }

    #[test]
    fn the_drag_direction_turns_the_shape() {
        let wide = drawn(
            pos2(0.1, 0.1),
            pos2(0.5, 0.2),
            AspectRatio::ThreeTwo,
            None,
            1.0,
            1.0,
        );
        assert!((wide.width() / wide.height() - 1.5).abs() < 1e-4);
        let tall = drawn(
            pos2(0.1, 0.1),
            pos2(0.2, 0.5),
            AspectRatio::ThreeTwo,
            None,
            1.0,
            1.0,
        );
        assert!((tall.height() / tall.width() - 1.5).abs() < 1e-4);
        let original = drawn(
            pos2(0.0, 0.0),
            pos2(0.1, 0.5),
            AspectRatio::Original,
            None,
            1.5,
            1.5,
        );
        assert!((original.width() * 1.5 / original.height() - 1.5).abs() < 1e-4);
    }

    #[test]
    fn a_drag_with_a_ratio_stays_inside_the_picture() {
        let rect = drawn(
            pos2(0.8, 0.5),
            pos2(2.0, 0.6),
            AspectRatio::SixteenNine,
            None,
            1.0,
            1.0,
        );
        assert!(rect.max.x <= 1.0 + 1e-6 && rect.max.y <= 1.0 + 1e-6);
        assert!((rect.width() / rect.height() - 16.0 / 9.0).abs() < 1e-3);
        let up_left = drawn(
            pos2(0.2, 0.2),
            pos2(-1.0, -1.0),
            AspectRatio::Square,
            None,
            1.0,
            1.0,
        );
        assert!(close(
            up_left,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(0.2, 0.2))
        ));
    }

    #[test]
    fn reshaping_fits_the_ratio_inside_the_old_selection() {
        let selection = Rect::from_min_max(pos2(0.2, 0.2), pos2(0.8, 0.4));
        let square = reshaped(selection, AspectRatio::Square, None, 1.0, 1.0);
        assert!((square.width() - 0.2).abs() < 1e-5 && (square.height() - 0.2).abs() < 1e-5);
        assert!((square.center() - selection.center()).length() < 1e-6);
        assert_eq!(
            reshaped(selection, AspectRatio::Free, None, 1.0, 1.0),
            selection
        );
    }

    #[test]
    fn reshaping_while_turned_makes_the_area_upright() {
        let wide = Rect::from_min_max(pos2(0.1, 0.1), pos2(0.9, 0.5));
        let tall = reshaped(wide, AspectRatio::ThreeTwo, Some(true), 1.0, 1.0);
        assert!(
            (tall.height() / tall.width() - 1.5).abs() < 1e-4,
            "{tall:?}"
        );
        assert!(tall.height() <= wide.height() + 1e-6);
    }

    #[test]
    fn applying_nests_inside_an_earlier_crop() {
        let mut crop = Crop {
            selection: Some(Rect::from_min_max(pos2(0.5, 0.5), pos2(1.0, 1.0))),
            applied: Some(Rect::from_min_max(pos2(0.2, 0.0), pos2(0.6, 0.4))),
            saved: true,
        };
        assert!(crop.apply());
        assert!(close(
            crop.applied.unwrap_or(Rect::NOTHING),
            Rect::from_min_max(pos2(0.4, 0.2), pos2(0.6, 0.4))
        ));
        assert!(crop.selection.is_none() && crop.is_unsaved());
        assert!(!crop.apply());
    }

    #[test]
    fn four_quarter_turns_bring_a_crop_back() {
        let start = Rect::from_min_max(pos2(0.1, 0.2), pos2(0.4, 0.9));
        let once = turned_cw(start);
        // The top left corner of the picture moves to the top right.
        assert!(close(
            once,
            Rect::from_min_max(pos2(0.1, 0.1), pos2(0.8, 0.4))
        ));
        let mut crop = Crop {
            selection: None,
            applied: Some(start),
            saved: false,
        };
        crop.rotate(4);
        assert_eq!(crop.applied, Some(start));
        crop.rotate(1);
        crop.rotate(3);
        assert!(close(crop.applied.unwrap_or(Rect::NOTHING), start));
    }

    #[test]
    fn moving_keeps_the_selection_inside() {
        let selection = Rect::from_min_max(pos2(0.1, 0.1), pos2(0.5, 0.3));
        let pushed = moved(selection, pos2(0.9, -0.2));
        assert!(close(
            pushed,
            Rect::from_min_max(pos2(0.6, 0.0), pos2(1.0, 0.2))
        ));
    }

    #[test]
    fn a_shape_chosen_upright_holds_whichever_way_the_drag_goes() {
        let rect = drawn(
            pos2(0.1, 0.1),
            pos2(0.9, 0.3),
            AspectRatio::SixteenNine,
            Some(true),
            1.0,
            1.0,
        );
        assert!(
            (rect.height() / rect.width() - 16.0 / 9.0).abs() < 1e-3,
            "{rect:?}"
        );
    }

    #[test]
    fn standing_up_swaps_the_sides_in_pixels_and_stays_inside() {
        // 16:9 in pixels on a 3:2 picture, in its middle.
        let aspect = 1.5;
        let wide = Rect::from_center_size(pos2(0.5, 0.5), vec2(0.4, 0.4 * aspect * 9.0 / 16.0));
        let tall = stood_up(wide, aspect);
        assert!(is_tall(tall, aspect) && !is_tall(wide, aspect));
        let pixels = tall.size() * vec2(aspect, 1.0);
        assert!(
            (pixels.y / pixels.x - 16.0 / 9.0).abs() < 1e-3,
            "{pixels:?}"
        );
        assert!((tall.center() - wide.center()).length() < 1e-5);
        // Too high to stand up whole: it shrinks and stays inside.
        let broad = Rect::from_min_max(pos2(0.0, 0.3), pos2(1.0, 0.7));
        let up = stood_up(broad, aspect);
        assert!(
            up.min.y >= -1e-6
                && up.max.y <= 1.0 + 1e-6
                && up.min.x >= -1e-6
                && up.max.x <= 1.0 + 1e-6
        );
        let pixels = up.size() * vec2(aspect, 1.0);
        assert!((pixels.y / pixels.x - 1.5 / 0.4).abs() < 1e-3, "{pixels:?}");
    }

    #[test]
    fn labels_swap_their_sides_when_upright() {
        assert_eq!(AspectRatio::SixteenNine.label_for(true), "9:16");
        assert_eq!(AspectRatio::SixteenNine.label_for(false), "16:9");
        assert_eq!(AspectRatio::Square.label_for(true), "1:1");
        assert_eq!(AspectRatio::Original.label_for(true), "Original");
    }

    #[test]
    fn the_phone_shape_stands_upright_unless_turned() {
        let wide_drag = drawn(
            pos2(0.1, 0.1),
            pos2(0.9, 0.3),
            AspectRatio::Phone,
            None,
            1.5,
            1.5,
        );
        let pixels = wide_drag.size() * vec2(1.5, 1.0);
        assert!(
            (pixels.y / pixels.x - 19.5 / 9.0).abs() < 1e-3,
            "{pixels:?}"
        );
        let turned = drawn(
            pos2(0.1, 0.1),
            pos2(0.9, 0.3),
            AspectRatio::Phone,
            Some(false),
            1.5,
            1.5,
        );
        let pixels = turned.size() * vec2(1.5, 1.0);
        assert!(
            (pixels.x / pixels.y - 19.5 / 9.0).abs() < 1e-3,
            "{pixels:?}"
        );
        assert_eq!(AspectRatio::Phone.label_for(true), "Phone");
        assert_eq!(AspectRatio::from_label("phone"), Some(AspectRatio::Phone));
    }

    #[test]
    fn the_original_shape_stands_as_the_picture_unless_turned() {
        // A tall drag on a 3:2 picture keeps 3:2; turned, the same drag makes it 2:3.
        let own = drawn(
            pos2(0.0, 0.0),
            pos2(0.1, 0.5),
            AspectRatio::Original,
            None,
            1.5,
            1.5,
        );
        assert!(
            (own.width() * 1.5 / own.height() - 1.5).abs() < 1e-4,
            "{own:?}"
        );
        let turned = drawn(
            pos2(0.0, 0.0),
            pos2(0.1, 0.5),
            AspectRatio::Original,
            Some(true),
            1.5,
            1.5,
        );
        assert!(
            (turned.height() / (turned.width() * 1.5) - 1.5).abs() < 1e-4,
            "{turned:?}"
        );
        // A portrait picture's own shape stays upright.
        let portrait = drawn(
            pos2(0.0, 0.0),
            pos2(0.9, 0.1),
            AspectRatio::Original,
            None,
            0.75,
            0.75,
        );
        assert!(
            (portrait.width() * 0.75 / portrait.height() - 0.75).abs() < 1e-4,
            "{portrait:?}"
        );
    }

    #[test]
    fn ratios_parse_from_their_labels() {
        for ratio in AspectRatio::ALL {
            assert_eq!(AspectRatio::from_label(ratio.label()), Some(ratio));
        }
        assert_eq!(AspectRatio::from_label("free"), Some(AspectRatio::Free));
        assert_eq!(AspectRatio::from_label("2:1"), None);
    }
}
