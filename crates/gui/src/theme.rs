//! Apparence : une palette sobre, claire et sombre, et quelques composants réutilisés.
use dirscope_core::lang::tr;
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Stroke, TextStyle, Theme, Ui, Vec2, Visuals};

pub const ACCENT: Color32 = Color32::from_rgb(64, 132, 246);
const R: CornerRadius = CornerRadius::same(7);

fn visuals(dark: bool) -> Visuals {
    let c = Color32::from_rgb;
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    // fond, surface, contrôle, survol, bordure, texte, texte discret
    let (bg, card, ctl, hover, line, text, weak) = if dark {
        (c(20, 22, 27), c(29, 32, 39), c(43, 47, 57), c(56, 62, 75), c(48, 53, 64), c(226, 229, 235), c(153, 160, 174))
    } else {
        (c(244, 245, 248), c(255, 255, 255), c(232, 235, 241), c(218, 223, 233), c(217, 221, 229), c(31, 36, 46), c(94, 102, 117))
    };
    v.panel_fill = bg;
    v.window_fill = card;
    v.faint_bg_color = if dark { c(24, 27, 33) } else { c(249, 250, 252) };
    v.extreme_bg_color = if dark { c(37, 41, 50) } else { c(235, 238, 243) };
    v.window_stroke = Stroke::new(1.0_f32, line);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(9);
    v.weak_text_color = Some(weak);
    v.warn_fg_color = if dark { c(245, 180, 80) } else { c(165, 95, 0) };
    v.selection.bg_fill = if dark { c(38, 84, 158) } else { c(193, 217, 253) };
    v.selection.stroke = Stroke::new(1.0_f32, if dark { Color32::WHITE } else { c(16, 52, 112) });
    v.striped = true;
    let w = &mut v.widgets;
    for (s, fill, fg) in [
        (&mut w.noninteractive, card, text),
        (&mut w.inactive, ctl, text),
        (&mut w.hovered, hover, text),
        (&mut w.active, hover, text),
        (&mut w.open, hover, text),
    ] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.bg_stroke = Stroke::NONE;
        s.fg_stroke = Stroke::new(1.0_f32, fg);
        s.corner_radius = R;
        s.expansion = 0.0;
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, line);
    v
}

pub fn install(ctx: &egui::Context) {
    // Police du système sous Windows, pour un rendu natif ; sinon celle d'egui.
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        if let Ok(data) = std::fs::read(std::path::Path::new(&dir).join("Fonts\\segoeui.ttf")) {
            let mut f = egui::FontDefinitions::default();
            f.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
            f.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
            ctx.set_fonts(f);
        }
    }
    ctx.set_visuals_of(Theme::Dark, visuals(true));
    ctx.set_visuals_of(Theme::Light, visuals(false));
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(11.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.menu_margin = Margin::same(8);
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        for (t, size) in [(TextStyle::Body, 13.5), (TextStyle::Button, 13.5), (TextStyle::Small, 11.5), (TextStyle::Heading, 22.0)] {
            s.text_styles.insert(t, FontId::proportional(size));
        }
    });
}

/// Surface encadrée.
pub fn card(ui: &Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(ui.visuals().window_stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
}

pub fn primary(ui: &mut Ui, on: bool, text: &str) -> Response {
    ui.add_enabled(on, egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(Color32::from_rgb(38, 104, 218)))
}

pub fn danger(ui: &mut Ui, on: bool, text: &str) -> Response {
    ui.add_enabled(on, egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(Color32::from_rgb(192, 52, 56)))
}

/// Bouton réduit à une icône ; le libellé reste accessible au survol.
pub fn icon(ui: &mut Ui, on: bool, glyph: &str, label: &str) -> Response {
    ui.add_enabled(on, egui::Button::new(RichText::new(glyph).size(15.0)).min_size(Vec2::splat(30.0)))
        .on_hover_text(label)
        .on_disabled_hover_text(label)
}

/// Barre d'occupation : orange au-delà de 75 %, rouge au-delà de 90 %.
pub fn usage(ui: &mut Ui, used: u64, total: u64, width: f32) {
    let f = (used as f64 / total.max(1) as f64).min(1.0) as f32;
    let color = match f {
        f if f > 0.9 => Color32::from_rgb(222, 72, 72),
        f if f > 0.75 => Color32::from_rgb(228, 146, 44),
        _ => ACCENT,
    };
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 4.0, ui.visuals().extreme_bg_color);
    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, Vec2::new((r.width() * f).max(8.0), 8.0)), 4.0, color);
}

/// Groupe d'options exclusives.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, &str)]) {
    egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(CornerRadius::same(9)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Ordre de lecture conservé même dans une barre alignée à droite.
        ui.horizontal(|ui| {
            let n = items.len();
            let flip = ui.layout().prefer_right_to_left();
            for (v, label) in (0..n).map(|i| &items[if flip { n - 1 - i } else { i }]) {
                ui.selectable_value(value, *v, *label);
            }
        });
    });
}

/// Choix de la langue, retenu pour la prochaine fois.
pub fn language(ui: &mut Ui) {
    let mut en = dirscope_core::lang::english();
    let before = en;
    segmented(ui, &mut en, &[(false, "FR"), (true, "EN")]);
    if en != before {
        crate::settings::set_english(en);
        ui.ctx().request_repaint();
    }
}

pub fn theme_button(ui: &mut Ui) {
    let dark = ui.visuals().dark_mode;
    if icon(ui, true, if dark { "☀" } else { "🌙" }, if dark { tr("Thème clair", "Light theme") } else { tr("Thème sombre", "Dark theme") }).clicked() {
        ui.ctx().set_theme(if dark { Theme::Light } else { Theme::Dark });
    }
}

/// Pictogramme de dossier ou de fichier.
pub fn kind_icon(ui: &mut Ui, dir: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), egui::Sense::hover());
    let p = ui.painter();
    let at = |x: f32, y: f32| r.min + Vec2::new(x, y);
    if dir {
        let (back, front) = (Color32::from_rgb(206, 148, 44), Color32::from_rgb(240, 186, 80));
        p.rect_filled(egui::Rect::from_min_max(at(1.0, 2.5), at(8.0, 8.0)), 1.5, back);
        p.rect_filled(egui::Rect::from_min_max(at(1.0, 5.0), at(15.0, 13.5)), 2.0, front);
    } else {
        let c = ui.visuals().weak_text_color();
        p.rect_stroke(egui::Rect::from_min_max(at(3.0, 1.5), at(13.0, 14.5)), 2.0, Stroke::new(1.2_f32, c), egui::StrokeKind::Inside);
        for y in [5.5, 8.0, 10.5] {
            p.line_segment([at(5.5, y), at(10.5, y)], Stroke::new(1.0_f32, c));
        }
    }
}

pub fn risk_color(ui: &Ui, r: dirscope_core::advice::Risk) -> Color32 {
    use dirscope_core::advice::Risk::*;
    let dark = ui.visuals().dark_mode;
    match (r, dark) {
        (Low, true) => Color32::from_rgb(104, 208, 142),
        (Low, false) => Color32::from_rgb(22, 122, 62),
        (Check, true) => Color32::from_rgb(245, 186, 92),
        (Check, false) => Color32::from_rgb(158, 92, 0),
        (High, true) => Color32::from_rgb(255, 128, 124),
        (High, false) => Color32::from_rgb(184, 38, 42),
    }
}

/// Étiquette colorée.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    let g = ui.painter().layout_no_wrap(text.into(), FontId::proportional(12.0), color);
    let (r, _) = ui.allocate_exact_size(g.size() + Vec2::new(14.0, 5.0), egui::Sense::hover());
    ui.painter().rect_filled(r, r.height() / 2.0, color.gamma_multiply(0.16));
    ui.painter().galley(r.min + Vec2::new(7.0, 2.5), g, color);
}

/// Indice sur 100, avec jauge.
pub fn score(ui: &mut Ui, v: u8) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(52.0, 18.0), egui::Sense::hover());
    let p = ui.painter();
    p.text(r.left_center(), egui::Align2::LEFT_CENTER, v, FontId::proportional(13.5), ui.visuals().text_color());
    let bar = egui::Rect::from_min_size(r.min + Vec2::new(26.0, 6.0), Vec2::new(26.0, 6.0));
    p.rect_filled(bar, 3.0, ui.visuals().extreme_bg_color);
    p.rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new(26.0 * v as f32 / 100.0, 6.0)), 3.0, ACCENT);
}

/// Barre d'avancement pleine largeur.
pub fn progress(ui: &mut Ui, f: f32, height: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), egui::Sense::hover());
    let round = height / 2.0;
    ui.painter().rect_filled(r, round, ui.visuals().extreme_bg_color);
    if f > 0.0 {
        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, Vec2::new((r.width() * f).max(height), height)), round, ACCENT);
    }
}

/// Case à cocher carrée et bien visible.
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
    ui.scope(|ui| {
        let line = Stroke::new(1.5_f32, if *on { ACCENT } else { ui.visuals().weak_text_color() });
        let checked = *on;
        ui.spacing_mut().icon_width = 18.0;
        ui.spacing_mut().icon_spacing = 8.0;
        let w = &mut ui.visuals_mut().widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            s.corner_radius = CornerRadius::same(4);
            s.bg_stroke = line;
            if checked {
                s.bg_fill = ACCENT;
                s.fg_stroke = Stroke::new(2.0_f32, Color32::WHITE);
            }
        }
        // La couleur du trait est aussi celle du texte : on fixe ce dernier.
        let color = ui.visuals().noninteractive().fg_stroke.color;
        ui.visuals_mut().override_text_color = Some(color);
        ui.checkbox(on, text)
    })
    .inner
}
