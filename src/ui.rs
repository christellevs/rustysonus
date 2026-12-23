//! Look of the app: colours, type and a few small widgets.

use eframe::egui::*;

pub const INK: Color32 = Color32::from_rgb(43, 37, 64);
pub const SOFT: Color32 = Color32::from_rgb(98, 91, 120);
pub const LINE: Color32 = Color32::from_rgb(214, 207, 230);
pub const TINT: Color32 = Color32::from_rgb(246, 243, 253);
pub const LILAC: Color32 = Color32::from_rgb(205, 182, 240);
pub const PEACH: Color32 = Color32::from_rgb(253, 238, 230);
pub const HOT: Color32 = Color32::from_rgb(189, 63, 34);

pub fn apply(ctx: &Context) {
    ctx.set_theme(Theme::Light);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        *v = Visuals::light();
        v.override_text_color = Some(INK);
        v.panel_fill = Color32::WHITE;
        v.window_fill = Color32::WHITE;
        v.extreme_bg_color = Color32::WHITE;
        v.selection.bg_fill = LILAC;
        v.selection.stroke = Stroke::new(1.0, INK);
        v.slider_trailing_fill = true;
        v.window_shadow = Shadow { offset: [0, 4], blur: 24, spread: 0, color: Color32::from_black_alpha(24) };
        v.window_stroke = Stroke::new(1.0, LINE);
        let r = CornerRadius::same(8);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = r;
            w.expansion = 0.0;
            w.weak_bg_fill = Color32::WHITE;
            w.bg_stroke = Stroke::new(1.0, LINE);
            w.fg_stroke = Stroke::new(1.2, INK);
        }
        v.widgets.inactive.bg_fill = Color32::from_rgb(228, 222, 242);
        v.widgets.hovered.bg_fill = LILAC;
        v.widgets.active.bg_fill = LILAC;
        v.widgets.hovered.weak_bg_fill = TINT;
        v.widgets.active.weak_bg_fill = Color32::from_rgb(236, 229, 250);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, SOFT);
        s.spacing.item_spacing = vec2(10.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 150.0;
        for (t, size) in [(TextStyle::Body, 15.0), (TextStyle::Button, 15.0), (TextStyle::Small, 13.0), (TextStyle::Heading, 26.0)] {
            s.text_styles.insert(t, FontId::proportional(size));
        }
    });
}

pub fn soft(t: impl Into<String>) -> RichText {
    RichText::new(t).color(SOFT).size(13.5)
}

/// A button that stays filled while on.
pub fn toggle(ui: &mut Ui, on: bool, text: &str, alert: bool) -> Response {
    let mut b = Button::new(text);
    if on {
        b = b.fill(if alert { PEACH } else { Color32::from_rgb(236, 229, 250) }).stroke(Stroke::new(1.3, if alert { HOT } else { INK }));
    }
    ui.add(b)
}

pub fn meter(ui: &mut Ui, level: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 8.0), Sense::hover());
    let x = ((20.0 * level.max(1e-5).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
    ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(236, 232, 245));
    let mut fill = rect;
    fill.set_width(rect.width() * x);
    ui.painter().rect_filled(fill, 4.0, if level > 0.9 { HOT } else { LILAC });
}

pub fn card<R>(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(fill)
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, secret: bool) -> Response {
    let l = ui.label(label);
    ui.add(TextEdit::singleline(value).hint_text(hint).password(secret).desired_width(f32::INFINITY).margin(vec2(10.0, 8.0))).labelled_by(l.id)
}

/// The one thing to press on a screen.
pub fn main_button(ui: &mut Ui, text: &str, width: f32) -> Response {
    ui.add(Button::new(RichText::new(text).size(17.0).strong()).fill(Color32::from_rgb(236, 229, 250)).stroke(Stroke::new(1.3, INK)).min_size(vec2(width, 44.0)))
}
