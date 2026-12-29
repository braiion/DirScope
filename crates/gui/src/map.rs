//! Vue treemap : image recalculée seulement quand son contenu change.
use dirscope_core::lang::tr;
use dirscope_core::tree::*;
use dirscope_core::treemap::{self, Layout, Weight};
use eframe::egui::{self, Color32, Rect, Sense, Stroke, StrokeKind};

pub const PALETTE: [[u8; 3]; 12] = [
    [86, 134, 255], [255, 104, 92], [72, 201, 128], [255, 190, 60], [176, 116, 255], [52, 198, 214],
    [255, 134, 196], [166, 208, 66], [255, 146, 58], [112, 160, 190], [208, 148, 110], [140, 140, 230],
];
const OTHER: [u8; 3] = [128, 132, 142];

#[derive(Default)]
pub struct MapView {
    layout: Layout,
    texture: Option<egui::TextureHandle>,
    key: Option<Key>,
}

#[derive(PartialEq, Clone)]
struct Key {
    size: (usize, usize),
    root: u32,
    weight: Weight,
    highlight: Option<u16>,
}

pub enum Action {
    Select(u32),
    Zoom(u32),
    Menu(u32),
}

impl MapView {
    /// À appeler quand l'arbre ou les couleurs changent.
    pub fn invalidate(&mut self) {
        self.key = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        tree: &Tree,
        root: u32,
        selected: Option<u32>,
        weight: Weight,
        colors: &[[u8; 3]],
        highlight: Option<u16>,
        menu: impl FnOnce(&mut egui::Ui),
    ) -> Option<Action> {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let ppp = ui.ctx().pixels_per_point();
        let size = ((rect.width() * ppp) as usize, (rect.height() * ppp) as usize);
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        let key = Key { size, root, weight, highlight };
        if self.key.as_ref() != Some(&key) {
            self.layout = treemap::layout(tree, root, size.0, size.1, weight);
            let bg = [29, 32, 39];
            let px = self.layout.render(bg, |i| {
                // Un dossier trop petit pour être détaillé prend la couleur de son plus gros contenu.
                let mut n = &tree.nodes[i as usize];
                while n.child_count > 0 {
                    n = &tree.nodes[n.first_child as usize];
                }
                let c = if n.is_dir() { OTHER } else { colors[n.ext as usize] };
                match highlight {
                    Some(e) if n.is_dir() || n.ext != e => c.map(|v| (v as f32 * 0.22) as u8),
                    _ => c,
                }
            });
            let img = egui::ColorImage::from_rgba_unmultiplied([size.0, size.1], &px);
            match &mut self.texture {
                Some(t) => t.set(img, egui::TextureOptions::NEAREST),
                None => self.texture = Some(ui.ctx().load_texture("treemap", img, egui::TextureOptions::NEAREST)),
            }
            self.key = Some(key);
        }
        let painter = ui.painter_at(rect);
        let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(self.texture.as_ref().unwrap().id(), rect, uv, Color32::WHITE);
        let outline = |i: u32, color: Color32| {
            if let Some(r) = self.layout.rect_of(i) {
                let r = Rect::from_min_max(
                    rect.min + egui::vec2(r.x0, r.y0) / ppp,
                    rect.min + egui::vec2(r.x1, r.y1) / ppp,
                );
                let r = r.expand2((egui::Vec2::splat(4.0) - r.size()).max(egui::Vec2::ZERO) / 2.0);
                painter.rect_stroke(r, 0.0, Stroke::new(3.0_f32, Color32::BLACK), StrokeKind::Inside);
                painter.rect_stroke(r, 0.0, Stroke::new(1.5_f32, color), StrokeKind::Inside);
            }
        };
        // Noms des dossiers de premier niveau, quand la place le permet.
        for &(i, r) in self.layout.dirs.iter().filter(|d| tree.nodes[d.0 as usize].parent == root) {
            let (w, h) = (r.w() / ppp, r.h() / ppp);
            if w < 70.0 || h < 34.0 {
                continue;
            }
            let at = rect.min + egui::vec2(r.x0, r.y0) / ppp;
            painter.rect_stroke(
                Rect::from_min_size(at, egui::vec2(w, h)),
                0.0,
                Stroke::new(1.0_f32, Color32::from_black_alpha(150)),
                StrokeKind::Inside,
            );
            let mut job = egui::text::LayoutJob::simple_singleline(
                tree.display_name(i).into_owned(),
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(w - 22.0);
            let text = painter.layout_job(job);
            let tag = Rect::from_min_size(at + egui::vec2(5.0, 5.0), text.size() + egui::vec2(12.0, 4.0));
            painter.rect_filled(tag, 5.0, Color32::from_black_alpha(165));
            painter.galley(tag.min + egui::vec2(6.0, 2.0), text, Color32::WHITE);
        }
        if let Some(s) = selected {
            outline(s, Color32::WHITE);
        }
        let mut action = None;
        if let Some(p) = resp.hover_pos() {
            let q = (p - rect.min) * ppp;
            if let Some(i) = self.layout.hit(q.x, q.y) {
                if resp.double_clicked() {
                    // Descend d'un niveau vers l'élément visé.
                    let (mut child, mut up) = (i, tree.nodes[i as usize].parent);
                    while up != root && up != NONE {
                        (child, up) = (up, tree.nodes[up as usize].parent);
                    }
                    if tree.nodes[child as usize].is_dir() {
                        action = Some(Action::Zoom(child));
                    }
                } else if resp.secondary_clicked() {
                    action = Some(Action::Menu(i));
                } else if resp.clicked() {
                    action = Some(Action::Select(i));
                }
                let n = &tree.nodes[i as usize];
                if selected != Some(i) {
                    outline(i, Color32::from_rgb(150, 195, 255));
                }
                if !resp.context_menu_opened() {
                    resp.clone().on_hover_ui_at_pointer(|ui| {
                        ui.label(tree.display_path(i));
                        ui.strong(crate::format::human(weight.of(n)));
                        ui.weak(tr("Clic : sélectionner. Double-clic : entrer dans le dossier.", "Click: select. Double-click: enter the folder."));
                    });
                }
            }
        }
        resp.context_menu(menu);
        action
    }
}

/// Une couleur par extension : les plus volumineuses reçoivent la palette, les autres du gris.
pub fn ext_colors(tree: &Tree, stats: &[ExtStat]) -> Vec<[u8; 3]> {
    let mut c = vec![OTHER; tree.exts.list.len()];
    let named = stats.iter().filter(|s| s.ext != dirscope_core::names::NO_EXT);
    for (s, p) in named.zip(PALETTE) {
        c[s.ext as usize] = p;
    }
    c
}
