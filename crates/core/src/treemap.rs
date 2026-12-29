//! Treemap « squarified » à coussins : mise en page bornée par le nombre de pixels, rendu parallèle.
use crate::tree::*;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// Coefficients du paraboloïde de la surface : 2·a·x + b en x et en y.
#[derive(Clone, Copy, Default)]
struct Surface {
    ax: f32,
    bx: f32,
    ay: f32,
    by: f32,
}

impl Surface {
    fn ridge(mut self, r: &Rect, h: f32) -> Self {
        let (kx, ky) = (4.0 * h / r.w(), 4.0 * h / r.h());
        self.ax -= kx;
        self.bx += kx * (r.x0 + r.x1);
        self.ay -= ky;
        self.by += ky * (r.y0 + r.y1);
        self
    }
}

pub struct Tile {
    pub rect: Rect,
    pub node: u32,
    surface: Surface,
}

#[derive(Default)]
pub struct Layout {
    pub tiles: Vec<Tile>,
    /// Rectangles des dossiers affichés, du plus grand au plus petit.
    pub dirs: Vec<(u32, Rect)>,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Weight {
    #[default]
    Alloc,
    Logical,
}

impl Weight {
    pub fn of(self, n: &Node) -> u64 {
        match self {
            Weight::Alloc => n.alloc,
            Weight::Logical => n.logical,
        }
    }
}

const RIDGE: f32 = 0.5;
const RIDGE_FALLOFF: f32 = 0.75;

pub fn layout(tree: &Tree, root: u32, width: usize, height: usize, weight: Weight) -> Layout {
    let mut out = Layout { width, height, ..Default::default() };
    if width == 0 || height == 0 || weight.of(&tree.nodes[root as usize]) == 0 {
        return out;
    }
    let full = Rect { x0: 0.0, y0: 0.0, x1: width as f32, y1: height as f32 };
    let mut queue = std::collections::VecDeque::from([(root, full, Surface::default(), RIDGE)]);
    let mut kids: Vec<(u32, u64)> = vec![];
    while let Some((i, r, surf, h)) = queue.pop_front() {
        let n = &tree.nodes[i as usize];
        // Un dossier de quelques pixels se dessine comme une seule tuile : le coût dépend
        // de la taille de l'image, pas du nombre de fichiers.
        if !n.is_dir() || n.child_count == 0 || r.w().min(r.h()) < 1.5 || r.w() * r.h() < 32.0 {
            out.tiles.push(Tile { rect: r, node: i, surface: if i == root { surf.ridge(&r, h) } else { surf } });
            continue;
        }
        out.dirs.push((i, r));
        kids.clear();
        kids.extend(
            tree.children(i).map(|c| (c, weight.of(&tree.nodes[c as usize]))).take_while(|k| weight == Weight::Logical || k.1 > 0),
        );
        if weight == Weight::Logical {
            kids.sort_unstable_by_key(|k| std::cmp::Reverse(k.1));
        }
        squarify(&kids, r, |c, cr| {
            let s = surf.ridge(&cr, h);
            queue.push_back((c, cr, s, h * RIDGE_FALLOFF));
        });
    }
    out
}

fn squarify(kids: &[(u32, u64)], mut r: Rect, mut emit: impl FnMut(u32, Rect)) {
    let mut left: f64 = kids.iter().map(|k| k.1 as f64).sum();
    if left <= 0.0 {
        return;
    }
    let mut i = 0;
    while i < kids.len() && kids[i].1 > 0 {
        let (w, h) = (r.w() as f64, r.h() as f64);
        // Reste invisible : inutile de placer un million de fichiers dans un dixième de pixel.
        if w * h < 1.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let side = w.min(h);
        let scale = w * h / left;
        let biggest = kids[i].1 as f64 * scale;
        let (mut row, mut worst, mut j) = (0.0, f64::MAX, i);
        while j < kids.len() && kids[j].1 > 0 {
            let a = kids[j].1 as f64 * scale;
            let s = row + a;
            let ratio = (side * side * biggest / (s * s)).max(s * s / (side * side * a));
            if ratio > worst {
                break;
            }
            (worst, row) = (ratio, s);
            j += 1;
        }
        let horizontal = w >= h;
        let last = j == kids.len();
        let thick = if last { w.max(h) } else { row / side } as f32;
        let (a0, a1) = if horizontal { (r.y0, r.y1) } else { (r.x0, r.x1) };
        let mut acc = 0.0;
        let mut p0 = a0;
        for (k, &(node, weight)) in kids[i..j].iter().enumerate() {
            acc += weight as f64 * scale;
            let p1 = if i + k + 1 == j { a1 } else { a0 + (acc / row * side) as f32 };
            let c = if horizontal {
                Rect { x0: r.x0, x1: r.x0 + thick, y0: p0, y1: p1 }
            } else {
                Rect { x0: p0, x1: p1, y0: r.y0, y1: r.y0 + thick }
            };
            if c.w() > 0.0 && c.h() > 0.0 {
                emit(node, c);
            }
            p0 = p1;
        }
        if horizontal {
            r.x0 += thick;
        } else {
            r.y0 += thick;
        }
        left -= row / scale;
        i = j;
    }
}

impl Layout {
    /// Élément affiché en (x, y).
    pub fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.tiles.iter().find(|t| t.rect.contains(x, y)).map(|t| t.node)
    }

    pub fn rect_of(&self, node: u32) -> Option<Rect> {
        let d = self.dirs.iter().find(|d| d.0 == node).map(|d| d.1);
        d.or_else(|| self.tiles.iter().find(|t| t.node == node).map(|t| t.rect))
    }

    /// Image RGBA de `width` × `height`. `color` donne la teinte d'un nœud.
    pub fn render(&self, background: [u8; 3], color: impl Fn(u32) -> [u8; 3] + Sync) -> Vec<u8> {
        const BAND: usize = 32;
        let (w, h) = (self.width, self.height);
        let mut px = vec![0u8; w * h * 4];
        if px.is_empty() {
            return px;
        }
        // Tuiles rangées par bande horizontale pour que chaque thread ne voie que les siennes.
        let mut bands: Vec<Vec<u32>> = vec![vec![]; h.div_ceil(BAND)];
        for (i, t) in self.tiles.iter().enumerate() {
            let (a, b) = (t.rect.y0.round() as usize, (t.rect.y1.round() as usize).min(h));
            if a < b && t.rect.x0.round() < t.rect.x1.round() {
                (a / BAND..=(b - 1) / BAND).for_each(|k| bands[k].push(i as u32));
            }
        }
        px.par_chunks_mut(BAND * w * 4).zip(bands).enumerate().for_each(|(k, (out, list))| {
            for p in out.chunks_exact_mut(4) {
                p.copy_from_slice(&[background[0], background[1], background[2], 255]);
            }
            let top = k * BAND;
            for i in list {
                let t = &self.tiles[i as usize];
                let (x0, x1) = (t.rect.x0.round() as usize, (t.rect.x1.round() as usize).min(w));
                let y0 = (t.rect.y0.round() as usize).max(top);
                let y1 = (t.rect.y1.round() as usize).min(top + BAND).min(h);
                let c = color(t.node).map(|v| v as f32);
                for y in y0..y1 {
                    let row = &mut out[((y - top) * w + x0) * 4..((y - top) * w + x1) * 4];
                    shade(row, x0, y, &t.surface, c);
                }
            }
        });
        px
    }
}

/// Éclairage lambertien d'une ligne de coussin. Boucle sans branche, vectorisée par le compilateur.
fn shade(row: &mut [u8], x0: usize, y: usize, s: &Surface, c: [f32; 3]) {
    // Lumière (-1, -1, 10) normalisée.
    const L: (f32, f32, f32) = (-0.09901475, -0.09901475, 0.9901475);
    const AMBIENT: f32 = 0.16;
    let ny = -(2.0 * s.ay * (y as f32 + 0.5) + s.by);
    let (fy, ly) = (ny * ny + 1.0, ny * L.1 + L.2);
    for (i, p) in row.chunks_exact_mut(4).enumerate() {
        let nx = -(2.0 * s.ax * ((x0 + i) as f32 + 0.5) + s.bx);
        let cos = (nx * L.0 + ly) / (nx * nx + fy).sqrt();
        let k = AMBIENT + (1.0 - AMBIENT) * cos.max(0.0);
        p[0] = (c[0] * k) as u8;
        p[1] = (c[1] * k) as u8;
        p[2] = (c[2] * k) as u8;
    }
}
