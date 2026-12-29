use crate::format::{count, date, human};
use crate::job::Job;
use crate::map::{self, MapView};
use crate::theme;
use dirscope_core::advice::{self, Advice, Risk, Suggestion};
use dirscope_core::dupes::DupeGroup;
use dirscope_core::tree::*;
use dirscope_core::treemap::Weight;
use dirscope_core::scan::{overall, Scans};
use dirscope_core::{dupes, export, scan_many, sys, Engine, Progress, ScanOptions, Stage};
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOP: usize = 1000;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Tree,
    Top,
    Unused,
    Dupes,
    Search,
}

#[derive(PartialEq, Clone, Copy)]
enum Order {
    Index,
    Size,
    Age,
}

struct Outcome {
    tree: Tree,
    scans: Scans,
    elapsed: Duration,
    /// (total, libre) cumulés si seuls des volumes entiers ont été analysés.
    space: Option<(u64, u64)>,
}

/// Analyse en cours, avec un suivi par emplacement.
struct Scanning {
    paths: Arc<Vec<PathBuf>>,
    progress: Arc<Vec<Progress>>,
    job: Job<io::Result<Outcome>>,
}

impl Scanning {
    fn fraction(&self) -> f32 {
        overall(&self.progress)
    }

    fn estimated(&self) -> bool {
        self.progress.iter().any(|p| p.stage() == Stage::Folders)
    }
}

impl Drop for Scanning {
    fn drop(&mut self) {
        self.progress.iter().for_each(|p| p.cancel.store(true, Relaxed));
    }
}

pub struct App {
    volumes: Vec<sys::Volume>,
    /// Disques cochés.
    checked: HashSet<PathBuf>,
    title: String,
    folder: String,
    elevated: bool,
    scanning: Option<Scanning>,
    results: Option<Results>,
    message: Option<String>,
}

struct Results {
    paths: Vec<PathBuf>,
    tree: Arc<Tree>,
    scans: Scans,
    elapsed: Duration,
    space: Option<(u64, u64)>,
    stats: Vec<ExtStat>,
    dirs: u64,
    colors: Vec<[u8; 3]>,
    rows: Vec<(u32, u16)>,
    top: Vec<u32>,
    query: String,
    found: Vec<u32>,
    dupes: Option<Vec<DupeGroup>>,
    dupe_rows: Vec<(u32, u32)>, // (groupe, nœud ou NONE pour l'en-tête)
    dupe_job: Option<Job<io::Result<Vec<DupeGroup>>>>,
    /// Suppression en cours ; le booléen indique une suppression définitive.
    trash_job: Option<(u32, PathBuf, bool, Job<io::Result<()>>)>,
    confirm: Option<Confirm>,
    unused: Option<Vec<Suggestion>>,
    unused_days: u16,
    unused_order: Order,
    tracks_access: Option<bool>,
    selected: Option<u32>,
    scroll: bool,
    zoom: u32,
    tab: Tab,
    weight: Weight,
    highlight: Option<u16>,
    map: MapView,
}

/// Suppression en attente d'accord. `checked` : case à cocher exigée pour les éléments sensibles
/// et pour toute suppression définitive.
struct Confirm {
    node: u32,
    forever: bool,
    advice: Advice,
    checked: bool,
}

/// Action demandée par l'utilisateur sur un élément.
enum Cmd {
    Open(u32),
    Reveal(u32),
    Copy(u32),
    Trash(u32),
    Destroy(u32),
    Zoom(u32),
}

impl App {
    pub fn new(cc: &eframe::CreationContext, start: Vec<PathBuf>) -> Self {
        theme::install(&cc.egui_ctx);
        let mut a = Self {
            volumes: sys::volumes(),
            checked: HashSet::new(),
            title: String::new(),
            folder: String::new(),
            elevated: sys::is_elevated(),
            scanning: None,
            results: None,
            message: None,
        };
        if !start.is_empty() {
            a.start(&cc.egui_ctx, start);
        }
        a
    }

    fn start(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let progress: Arc<Vec<Progress>> = Arc::new(paths.iter().map(|_| Progress::default()).collect());
        let paths = Arc::new(paths);
        let (list, track) = (paths.clone(), progress.clone());
        let job = Job::spawn(ctx, move |_| {
            let clock = Instant::now();
            let (tree, scans) = scan_many(&list, &ScanOptions::default(), &track)?;
            let elapsed = clock.elapsed();
            let space = (scans.iter().filter(|s| s.1.is_ok()))
                .map(|s| sys::volume_space(&s.0))
                .try_fold((0, 0), |a, v| v.map(|v| (a.0 + v.0, a.1 + v.1)));
            Ok(Outcome { tree, scans, elapsed, space })
        });
        self.message = None;
        self.results = None;
        self.scanning = Some(Scanning { paths, progress, job });
    }

    /// Avancement visible jusque dans la barre des tâches.
    fn update_title(&mut self, ctx: &egui::Context) {
        let t = match &self.scanning {
            Some(s) => format!("{:.0} % – DirScope", s.fraction() * 100.0),
            None => "DirScope".into(),
        };
        if t != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
            self.title = t;
        }
    }

    /// Une analyse ou une suppression est en cours.
    fn locked(&self) -> bool {
        self.scanning.is_some() || self.results.as_ref().is_some_and(|r| r.trash_job.is_some())
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(scan) = &self.scanning {
            match scan.job.poll() {
                None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Some(r) => {
                    match r {
                        Ok(Ok(o)) => {
                            let failed: Vec<String> = (o.scans.iter())
                                .filter_map(|(p, r)| r.as_ref().err().map(|e| format!("{} n'a pas pu être analysé : {e}", p.display())))
                                .collect();
                            if !failed.is_empty() {
                                self.message = Some(failed.join("\n"));
                            }
                            self.results = Some(Results::new(scan.paths.to_vec(), o));
                        }
                        Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                        Ok(Err(e)) => self.message = Some(format!("Analyse impossible : {e}")),
                        Err(()) => self.message = Some("L'analyse s'est arrêtée sur une erreur interne.".into()),
                    }
                    self.scanning = None;
                }
            }
        }
        if let Some(r) = &mut self.results {
            r.poll(ctx, &mut self.message);
        }
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        let mut go: Vec<PathBuf> = vec![];
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width().min(900.0);
            let side = (ui.available_width() - width) / 2.0;
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.add_space(28.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("DirScope").size(28.0).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), theme::theme_button);
                    });
                    ui.label(RichText::new("Choisissez un ou plusieurs disques, ou un dossier, pour voir ce qui prend de la place.").weak().size(15.0));
                    ui.add_space(18.0);
                    let columns = if width > 640.0 { 2 } else { 1 };
                    for pair in self.volumes.chunks(columns) {
                        ui.columns(columns, |cols| {
                            for (ui, v) in cols.iter_mut().zip(pair) {
                                let mut on = self.checked.contains(&v.path);
                                if volume_card(ui, v, &mut on) {
                                    go = vec![v.path.clone()];
                                }
                                if on {
                                    self.checked.insert(v.path.clone());
                                } else {
                                    self.checked.remove(&v.path);
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if self.volumes.len() > 1 {
                        self.selection_row(ui, &mut go);
                    }
                    ui.add_space(14.0);
                    theme::card(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.strong("Un dossier précis");
                        ui.horizontal(|ui| {
                            let room = (ui.available_width() - 220.0).max(120.0);
                            let e = ui.add(
                                egui::TextEdit::singleline(&mut self.folder)
                                    .desired_width(room)
                                    .margin(egui::vec2(10.0, 7.0))
                                    .hint_text("Chemin du dossier, ou déposez-le ici"),
                            );
                            if ui.button("Parcourir…").clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                    self.folder = p.display().to_string();
                                    go = vec![p];
                                }
                            }
                            let enter = e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let filled = !self.folder.trim().is_empty();
                            if (theme::primary(ui, filled, "Analyser").clicked() || enter) && filled {
                                go = vec![self.folder.trim().into()];
                            }
                        });
                    });
                    if cfg!(windows) && !self.elevated {
                        ui.add_space(10.0);
                        theme::card(ui).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.strong("Analyse accélérée");
                            ui.label("En administrateur, un disque NTFS entier se lit directement par sa table de fichiers.");
                            if ui.button("Relancer en administrateur").clicked() {
                                match sys::relaunch_elevated(&[]) {
                                    Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                                    Err(e) => self.message = Some(format!("Relance impossible : {e}")),
                                }
                            }
                        });
                    }
                    ui.add_space(20.0);
                });
            });
        });
        if !go.is_empty() {
            self.start(ui.ctx(), go);
        }
    }

    /// Choix de plusieurs disques à analyser ensemble.
    fn selection_row(&mut self, ui: &mut egui::Ui, go: &mut Vec<PathBuf>) {
        let picked: Vec<&sys::Volume> = self.volumes.iter().filter(|v| self.checked.contains(&v.path)).collect();
        let all = picked.len() == self.volumes.len();
        ui.horizontal(|ui| {
            let label = match picked.len() {
                0 => "Analyser les disques cochés".to_owned(),
                1 => "Analyser le disque coché".to_owned(),
                n => format!("Analyser les {n} disques ensemble"),
            };
            if theme::primary(ui, !picked.is_empty(), &label).clicked() {
                *go = picked.iter().map(|v| v.path.clone()).collect();
            }
            if picked.is_empty() {
                ui.weak("Cochez les disques à analyser en même temps.");
            } else {
                let used: u64 = picked.iter().map(|v| v.total.saturating_sub(v.free)).sum();
                ui.weak(format!("{} occupés", human(used)));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(if all { "Tout décocher" } else { "Tout cocher" }).clicked() {
                    self.checked.clear();
                    if !all {
                        self.checked.extend(self.volumes.iter().map(|v| v.path.clone()));
                    }
                }
            });
        });
    }

    fn progress(&mut self, ui: &mut egui::Ui) {
        let Some(scan) = &self.scanning else { return };
        let many = scan.paths.len() > 1;
        let mut stop = false;
        let width = ui.available_width().min(620.0);
        let side = (ui.available_width() - width) / 2.0;
        // Hauteur approximative du bloc, pour le centrer.
        let tall = 250.0 + if many { 62.0 * scan.paths.len() as f32 } else { 0.0 };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(((ui.available_height() - tall) / 2.0).max(16.0));
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    let f = scan.fraction();
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.heading(if many { format!("Analyse de {} disques", scan.paths.len()) } else { format!("Analyse de {}", scan.paths[0].display()) });
                            ui.weak(if many { "Tous en même temps".to_owned() } else { stage_text(&scan.progress[0]) });
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let r = ui.label(RichText::new(percent_text(f, scan.estimated())).size(34.0).strong());
                            if scan.estimated() {
                                r.on_hover_text("Estimation : sans lecture NTFS directe, le contenu exact n'est connu qu'à la fin.");
                            }
                        });
                    });
                    theme::progress(ui, f, 12.0);
                    ui.add_space(4.0);
                    let sum = |g: fn(&Progress) -> u64| scan.progress.iter().map(g).sum::<u64>();
                    ui.horizontal(|ui| {
                        ui.label(format!("{} éléments", count(sum(|p| p.files.load(Relaxed) + p.dirs.load(Relaxed)))));
                        ui.weak("·");
                        ui.label(human(sum(|p| p.bytes.load(Relaxed))));
                        ui.weak("·");
                        ui.label(format!("{} s", scan.job.started.elapsed().as_secs()));
                    });
                    if many {
                        ui.add_space(10.0);
                        theme::card(ui).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for (k, (path, p)) in scan.paths.iter().zip(scan.progress.iter()).enumerate() {
                                if k > 0 {
                                    ui.add_space(8.0);
                                }
                                ui.horizontal(|ui| {
                                    ui.strong(path.display().to_string());
                                    ui.weak(stage_text(p));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.strong(match p.stage() {
                                            Stage::Failed => "Échec".into(),
                                            s => percent_text(p.fraction(), s == Stage::Folders),
                                        });
                                    });
                                });
                                theme::progress(ui, p.fraction(), 6.0);
                            }
                        });
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        stop = ui.button("Annuler").clicked();
                        ui.weak("Rien n'est modifié sur le disque.");
                    });
                });
            });
        });
        if stop {
            self.scanning = None;
        }
    }
}

fn percent_text(f: f32, estimated: bool) -> String {
    format!("{}{:.0} %", if estimated { "≈ " } else { "" }, f * 100.0)
}

fn stage_text(p: &Progress) -> String {
    match p.stage() {
        Stage::Waiting => "En attente".into(),
        Stage::Table => "Lecture NTFS directe".into(),
        Stage::Folders => "Parcours des dossiers".into(),
        Stage::Building => "Classement par taille…".into(),
        Stage::Done => format!("Terminé, {} éléments", count(p.files.load(Relaxed) + p.dirs.load(Relaxed))),
        Stage::Failed => "Lecture impossible".into(),
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        self.update_title(ctx);
        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(p) = dropped.filter(|_| !self.locked()) {
            // Un fichier déposé désigne son dossier.
            let dir = if p.is_dir() { Some(p) } else { p.parent().map(Into::into) };
            if let Some(d) = dir {
                self.start(ctx, vec![d]);
            }
        }
        let (mut home, mut again) = (false, None);
        if let Some(r) = &mut self.results {
            egui::TopBottomPanel::top("barre").show(ctx, |ui| r.toolbar(ui, &mut home, &mut again, &mut self.message));
        }
        if let Some(m) = self.message.clone() {
            egui::TopBottomPanel::top("message").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(ui.visuals().warn_fg_color, m);
                    if ui.small_button("Fermer").clicked() {
                        self.message = None;
                    }
                });
            });
        }
        if let Some(r) = &mut self.results {
            r.show(ctx, &mut self.message);
        } else {
            egui::CentralPanel::default().show(ctx, |ui| if self.scanning.is_some() { self.progress(ui) } else { self.home(ui) });
        }
        if home {
            self.results = None;
            self.message = None;
            self.volumes = sys::volumes();
            self.checked.retain(|p| self.volumes.iter().any(|v| v.path == *p));
        } else if let Some(p) = again {
            self.start(ctx, p);
        }
    }
}

impl Results {
    fn new(paths: Vec<PathBuf>, o: Outcome) -> Self {
        let mut r = Self {
            paths,
            tree: Arc::new(o.tree),
            scans: o.scans,
            elapsed: o.elapsed,
            space: o.space,
            stats: vec![],
            dirs: 0,
            colors: vec![],
            rows: vec![],
            top: vec![],
            query: String::new(),
            found: vec![],
            dupes: None,
            dupe_rows: vec![],
            dupe_job: None,
            trash_job: None,
            confirm: None,
            unused: None,
            unused_days: 365,
            unused_order: Order::Index,
            tracks_access: sys::tracks_access(),
            selected: None,
            scroll: false,
            zoom: 0,
            tab: Tab::Tree,
            weight: Weight::Alloc,
            highlight: None,
            map: MapView::default(),
        };
        r.stats = r.tree.ext_stats();
        r.colors = map::ext_colors(&r.tree, &r.stats);
        r.refresh();
        r
    }

    /// Recalcule tout ce qui dérive de l'arbre. Les couleurs restent stables après une suppression.
    fn refresh(&mut self) {
        self.stats = self.tree.ext_stats();
        self.dirs = self.tree.dir_count();
        self.top = self.tree.top_files(TOP);
        self.found = self.tree.search(&self.query, TOP);
        self.unused = None;
        self.map.invalidate();
        self.flatten();
    }

    fn flatten(&mut self) {
        self.rows.clear();
        let mut stack = vec![(0u32, 0u16)];
        while let Some((i, depth)) = stack.pop() {
            self.rows.push((i, depth));
            if self.tree.nodes[i as usize].has(F_EXPANDED) {
                stack.extend(self.tree.children(i).rev().map(|c| (c, depth.saturating_add(1))));
            }
        }
    }

    fn flatten_dupes(&mut self) {
        self.dupe_rows.clear();
        for (g, d) in self.dupes.iter().flatten().enumerate() {
            self.dupe_rows.push((g as u32, NONE));
            self.dupe_rows.extend(d.files.iter().map(|&f| (g as u32, f)));
        }
    }

    /// Modifie l'arbre ; sans effet tant qu'une recherche de doublons le lit.
    fn edit(&mut self, f: impl FnOnce(&mut Tree)) {
        if let Some(t) = Arc::get_mut(&mut self.tree) {
            f(t);
        }
    }

    fn select(&mut self, i: u32) {
        self.selected = Some(i);
        self.scroll = true;
        self.edit(|t| {
            let mut p = t.nodes[i as usize].parent;
            while p != NONE {
                t.nodes[p as usize].flags |= F_EXPANDED;
                p = t.nodes[p as usize].parent;
            }
        });
        self.flatten();
    }

    fn poll(&mut self, ctx: &egui::Context, message: &mut Option<String>) {
        if let Some(j) = &self.dupe_job {
            match j.poll() {
                None => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
                Some(r) => {
                    match r {
                        Ok(Ok(g)) => self.dupes = Some(g),
                        Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                        Ok(Err(e)) => *message = Some(format!("Recherche de doublons impossible : {e}")),
                        Err(()) => *message = Some("La recherche de doublons s'est arrêtée sur une erreur interne.".into()),
                    }
                    self.dupe_job = None;
                    self.flatten_dupes();
                }
            }
        }
        if let Some((i, path, forever, j)) = &self.trash_job {
            if let Some(r) = j.poll() {
                let (i, path, forever) = (*i, path.clone(), *forever);
                self.trash_job = None;
                // Le disque fait foi : on ne retire l'élément de l'affichage que s'il a vraiment disparu.
                let gone = matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound);
                match r {
                    Ok(Err(e)) if forever && !gone && self.tree.nodes[i as usize].is_dir() => {
                        *message = Some(format!("{} : {e}. Une partie a pu être détruite, actualisez l'analyse (F5).", path.display()));
                    }
                    Ok(Err(e)) => *message = Some(format!("{} : {e}", path.display())),
                    Err(()) => *message = Some("La suppression s'est arrêtée sur une erreur interne.".into()),
                    Ok(Ok(())) if !gone => *message = Some(format!("{} est toujours présent.", path.display())),
                    _ => {}
                }
                if gone {
                    self.forget(i);
                }
            }
        }
    }

    fn forget(&mut self, i: u32) {
        let parent = self.tree.nodes[i as usize].parent;
        if self.tree.is_ancestor(i, self.zoom) {
            self.zoom = parent;
        }
        let tree = &self.tree;
        for g in self.dupes.iter_mut().flatten() {
            g.files.retain(|&f| !tree.is_ancestor(i, f));
        }
        if let Some(d) = &mut self.dupes {
            d.retain(|g| g.files.len() > 1);
        }
        let mut moves = vec![];
        self.edit(|t| moves = t.remove(i));
        let fix = |x: u32| moves.iter().fold(x, |x, m| m.apply(x));
        self.zoom = fix(self.zoom);
        self.selected = Some(fix(parent));
        for g in self.dupes.iter_mut().flatten() {
            g.files.iter_mut().for_each(|f| *f = fix(*f));
        }
        self.flatten_dupes();
        self.refresh();
    }

    fn busy(&self) -> bool {
        self.dupe_job.is_some() || self.trash_job.is_some()
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, home: &mut bool, again: &mut Option<Vec<PathBuf>>, message: &mut Option<String>) {
        ui.add_space(6.0);
        let free = self.trash_job.is_none();
        let (find, refresh) = ui.input_mut(|i| {
            (i.consume_key(egui::Modifiers::COMMAND, egui::Key::F), i.consume_key(egui::Modifiers::NONE, egui::Key::F5))
        });
        ui.horizontal(|ui| {
            *home = theme::icon(ui, free, "🏠", "Accueil").clicked();
            if theme::icon(ui, free, "⟲", "Actualiser (F5)").clicked() || (refresh && free) {
                *again = Some(self.paths.clone());
            }
            if theme::icon(ui, true, "💾", "Exporter en CSV").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_file_name("dirscope.csv").save_file() {
                    let r = std::fs::File::create(&p).and_then(|f| {
                        let mut w = io::BufWriter::new(f);
                        export::csv(&self.tree, &mut w)?;
                        io::Write::flush(&mut w)
                    });
                    *message = Some(match r {
                        Ok(()) => format!("Export écrit dans {}", p.display()),
                        Err(e) => format!("Export impossible : {e}"),
                    });
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme::theme_button(ui);
                if !self.query.is_empty() && ui.small_button("Effacer").clicked() {
                    self.query.clear();
                    self.found.clear();
                    self.tab = Tab::Tree;
                }
                let e = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id_salt("recherche")
                        .desired_width(240.0)
                        .margin(egui::vec2(10.0, 6.0))
                        .hint_text("🔍 Rechercher un nom (Ctrl+F)"),
                );
                if find {
                    e.request_focus();
                }
                if e.changed() {
                    self.found = self.tree.search(&self.query, TOP);
                    self.tab = if self.query.is_empty() { Tab::Tree } else { Tab::Search };
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let title: Vec<_> = self.tree.roots().map(|i| self.tree.display_path(i)).collect();
                    ui.add(egui::Label::new(RichText::new(title.join("  +  ")).size(16.0).strong()).truncate());
                });
            });
        });
        ui.add_space(4.0);
        self.summary(ui);
        ui.add_space(6.0);
    }

    /// Chiffres clés de l'analyse.
    fn summary(&self, ui: &mut egui::Ui) {
        let r = self.tree.nodes[0];
        let figure = |ui: &mut egui::Ui, value: String, label: &str| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(value).size(18.0).strong());
                ui.label(RichText::new(label).small().weak());
            });
            ui.add_space(18.0);
        };
        theme::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                figure(ui, human(r.alloc), "sur le disque");
                figure(ui, count(r.files as u64), "fichiers");
                figure(ui, count(self.dirs), "dossiers");
                let secs = self.elapsed.as_secs_f32();
                let reports = || self.scans.iter().filter_map(|s| s.1.as_ref().ok().map(|r| (&s.0, r)));
                let direct = reports().filter(|r| r.1.engine == Engine::Mft).count();
                let how = match direct {
                    0 => "parcours des dossiers",
                    n if n == reports().count() => "lecture NTFS directe",
                    _ => "lecture directe et parcours",
                };
                figure(ui, format!("{secs:.2} s").replace('.', ","), how);
                if let Some((total, free)) = self.space {
                    ui.vertical(|ui| {
                        ui.label(format!("{} libres sur {}", human(free), human(total)));
                        theme::usage(ui, total.saturating_sub(free), total, 210.0);
                    });
                    let gap = (total - free.min(total)).saturating_sub(r.alloc);
                    if gap > total / 100 {
                        ui.add_space(12.0);
                        figure(ui, human(gap), "non attribués");
                    }
                }
                ui.vertical(|ui| {
                    let errors: u64 = reports().map(|r| r.1.errors).sum();
                    if errors > 0 {
                        let s = if errors > 1 { "s" } else { "" };
                        ui.colored_label(ui.visuals().warn_fg_color, format!("{} dossier{s} illisible{s}", count(errors)))
                            .on_hover_text("Les droits actuels ne permettent pas de les ouvrir : leur taille n'est pas comptée.");
                    }
                    let why: Vec<String> =
                        reports().filter_map(|(p, r)| r.fallback.as_ref().map(|w| format!("{} : {w}", p.display()))).collect();
                    if !why.is_empty() {
                        ui.weak("Lecture NTFS directe indisponible").on_hover_text(why.join("\n"));
                    }
                });
            });
        });
    }

    /// Élément choisi et actions possibles, toujours au même endroit.
    fn selection_bar(&self, ui: &mut egui::Ui, cmd: &mut Option<Cmd>) {
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            if let Some(job) = &self.trash_job {
                ui.spinner();
                ui.label(if job.2 { "Suppression définitive…" } else { "Mise à la corbeille…" });
                return;
            }
            let Some(i) = self.selected else {
                ui.weak("Sélectionnez un élément dans la liste ou sur la carte pour l'ouvrir, le localiser ou le supprimer.");
                return;
            };
            let n = self.tree.nodes[i as usize];
            let real = !n.has(F_META);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if advice::is_protected(&self.tree, i) {
                    ui.weak("🔒 Protégé").on_hover_text("Windows, logiciel installé ou dossier d'organisation : DirScope n'y touche pas.");
                } else {
                    if theme::danger(ui, self.deletable(i), "Détruire…").on_hover_text("Suppression définitive, sans corbeille (Maj+Suppr)").clicked() {
                        *cmd = Some(Cmd::Destroy(i));
                    }
                    if ui.add_enabled(self.deletable(i), egui::Button::new("🗑 Corbeille…")).on_hover_text("Touche Suppr").clicked() {
                        *cmd = Some(Cmd::Trash(i));
                    }
                }
                let place = i != 0 || !self.tree.is_combined();
                if ui.add_enabled(place, egui::Button::new("Copier le chemin")).clicked() {
                    *cmd = Some(Cmd::Copy(i));
                }
                if ui.add_enabled(real, egui::Button::new("Localiser")).on_hover_text("Afficher dans l'explorateur").clicked() {
                    *cmd = Some(Cmd::Reveal(i));
                }
                if ui.add_enabled(real, egui::Button::new("Ouvrir")).clicked() {
                    *cmd = Some(Cmd::Open(i));
                }
                ui.strong(human(n.alloc));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(self.tree.display_path(i)).truncate());
                });
            });
        });
        ui.add_space(3.0);
    }

    fn show(&mut self, ctx: &egui::Context, message: &mut Option<String>) {
        let mut cmd = None;
        egui::TopBottomPanel::bottom("selection").show(ctx, |ui| self.selection_bar(ui, &mut cmd));
        egui::TopBottomPanel::bottom("carte").resizable(true).default_height(330.0).min_height(120.0).show(ctx, |ui| self.map_panel(ui, &mut cmd));
        egui::SidePanel::right("types").resizable(true).default_width(270.0).show(ctx, |ui| self.types(ui));
        egui::CentralPanel::default().show(ctx, |ui| {
            theme::segmented(
                ui,
                &mut self.tab,
                &[(Tab::Tree, "Arborescence"), (Tab::Top, "Plus gros fichiers"), (Tab::Unused, "Inutilisés"), (Tab::Dupes, "Doublons"), (Tab::Search, "Recherche")],
            );
            ui.add_space(4.0);
            match self.tab {
                Tab::Tree => self.tree_table(ui, &mut cmd),
                Tab::Top => self.flat_table(ui, false, &mut cmd),
                Tab::Search if self.query.is_empty() => {
                    ui.weak("Saisissez un nom dans la barre du haut.");
                }
                Tab::Search if self.found.is_empty() => {
                    ui.weak("Aucun élément ne porte ce nom.");
                }
                Tab::Search => self.flat_table(ui, true, &mut cmd),
                Tab::Unused => self.unused_panel(ui, &mut cmd),
                Tab::Dupes => self.dupes_panel(ui, &mut cmd),
            }
        });
        if self.confirm.is_none() && !ctx.wants_keyboard_input() {
            let (back, esc) = ctx.input(|i| (i.key_pressed(egui::Key::Backspace), i.key_pressed(egui::Key::Escape)));
            let up = self.tree.nodes[self.zoom as usize].parent;
            if back && up != NONE {
                self.zoom = up;
            }
            if esc {
                self.selected = None;
                self.highlight = None;
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Delete)) && !ctx.wants_keyboard_input() && self.confirm.is_none() {
            if let Some(s) = self.selected.filter(|&s| self.deletable(s)) {
                cmd = Some(if ctx.input(|i| i.modifiers.shift) { Cmd::Destroy(s) } else { Cmd::Trash(s) });
            }
        }
        if let Some(c) = cmd {
            self.run(ctx, c, message);
        }
        self.confirm_window(ctx);
    }

    fn deletable(&self, i: u32) -> bool {
        !self.busy() && !advice::is_protected(&self.tree, i)
    }

    fn run(&mut self, ctx: &egui::Context, c: Cmd, message: &mut Option<String>) {
        let r = match c {
            Cmd::Open(i) => sys::open_path(&self.tree.path(i)),
            Cmd::Reveal(i) => sys::reveal(&self.tree.path(i)),
            Cmd::Copy(i) => {
                ctx.copy_text(self.tree.display_path(i));
                Ok(())
            }
            Cmd::Trash(i) | Cmd::Destroy(i) => {
                let forever = matches!(c, Cmd::Destroy(_));
                self.confirm = Some(Confirm { node: i, forever, advice: advice::advise(&self.tree, i), checked: false });
                Ok(())
            }
            Cmd::Zoom(i) => {
                self.zoom = i;
                Ok(())
            }
        };
        if let Err(e) = r {
            *message = Some(format!("Action impossible : {e}"));
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.confirm else { return };
        let (i, a, forever) = (c.node, &c.advice, c.forever);
        let ask = forever || a.risk == Risk::High;
        let n = self.tree.nodes[i as usize];
        let mut choice = None;
        let modal = egui::Modal::new("corbeille".into()).show(ctx, |ui| {
            ui.set_max_width(540.0);
            ui.heading(if forever { "Détruire définitivement ?" } else { "Mettre à la corbeille ?" });
            ui.add_space(6.0);
            ui.label(RichText::new(self.tree.display_path(i)).monospace());
            ui.label(if n.is_dir() {
                format!("Dossier de {} fichier{}, {}", count(n.files as u64), if n.files > 1 { "s" } else { "" }, human(n.alloc))
            } else {
                human(n.alloc)
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                risk_pill(ui, a.risk);
                ui.strong(a.kind.label());
            });
            ui.label(a.kind.advice());
            for (strong, text) in warnings(&self.tree, a) {
                let color = if strong { theme::risk_color(ui, Risk::High) } else { ui.visuals().warn_fg_color };
                ui.colored_label(color, format!("⚠ {text}"));
            }
            ui.add_space(6.0);
            if forever {
                ui.colored_label(theme::risk_color(ui, Risk::High), "⚠ Irréversible : l'élément ne passera pas par la corbeille.");
                ui.weak("L'espace est libéré tout de suite.");
            } else {
                ui.weak("Vous pourrez le restaurer depuis la corbeille. L'espace sera libéré quand elle sera vidée.");
            }
            if ask {
                let text = if forever { "J'ai vérifié le contenu et je veux le détruire" } else { "J'ai vérifié le contenu et je veux le supprimer" };
                theme::checkbox(ui, &mut c.checked, text);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::danger(ui, !ask || c.checked, if forever { "Détruire" } else { "Mettre à la corbeille" }).clicked() {
                    choice = Some(true);
                }
                if ui.button("Annuler").clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() {
            choice = choice.or(Some(false));
        }
        if let Some(yes) = choice {
            self.confirm = None;
            if yes && self.deletable(i) {
                let p = self.tree.path(i);
                let q = p.clone();
                // Second contrôle, sur le chemin réel du disque, juste avant d'agir.
                let job = Job::spawn(ctx, move |_| {
                    advice::check_deletable(&q)?;
                    if forever {
                        sys::destroy(&q)
                    } else {
                        sys::move_to_trash(&q)
                    }
                });
                self.trash_job = Some((i, p, forever, job));
            }
        }
    }

    fn unused_panel(&mut self, ui: &mut egui::Ui, cmd: &mut Option<Cmd>) {
        ui.horizontal(|ui| {
            ui.label("Sans activité depuis");
            let before = self.unused_days;
            theme::segmented(ui, &mut self.unused_days, &[(182, "6 mois"), (365, "1 an"), (730, "2 ans"), (1825, "5 ans")]);
            if before != self.unused_days {
                self.unused = None;
            }
            ui.add_space(10.0);
            ui.label("Trier par");
            let order = self.unused_order;
            theme::segmented(ui, &mut self.unused_order, &[(Order::Index, "Indice"), (Order::Size, "Taille"), (Order::Age, "Ancienneté")]);
            if self.unused.is_none() || order != self.unused_order {
                let tree = &self.tree;
                let mut l = self.unused.take().unwrap_or_else(|| advice::suggest(tree, self.unused_days, 1 << 20));
                let size = |s: &Suggestion| tree.nodes[s.node as usize].alloc;
                l.sort_by_key(|s| {
                    let age = s.advice.idle.unwrap_or(0) as u64;
                    let k = match self.unused_order {
                        Order::Index => (s.index as u64, size(s)),
                        Order::Size => (size(s), age),
                        Order::Age => (age, size(s)),
                    };
                    (std::cmp::Reverse(k), s.node)
                });
                self.unused = Some(l);
            }
        });
        let list = self.unused.as_deref().unwrap_or(&[]);
        let total: u64 = list.iter().map(|s| self.tree.nodes[s.node as usize].alloc).sum();
        ui.horizontal_wrapped(|ui| {
            if list.is_empty() {
                ui.label("Rien d'au moins 1 Mio n'est délaissé depuis aussi longtemps.");
            } else {
                ui.strong(human(total));
                ui.label(format!("dans {} élément{}. Rien n'est supprimé sans votre accord.", count(list.len() as u64), if list.len() > 1 { "s" } else { "" }));
            }
            ui.weak("🔒 Windows et Program Files exclus");
            if self.tracks_access == Some(false) {
                ui.colored_label(ui.visuals().warn_fg_color, "⚠ Ouvertures non enregistrées")
                    .on_hover_text("Ce PC ne note pas la date d'ouverture des fichiers. L'indice repose sur leur création et leur modification : un fichier seulement consulté peut paraître inutilisé.");
            } else {
                ui.weak("· Comment est-ce calculé ?").on_hover_text("Dernier signe d'activité : la plus récente des dates d'ouverture, de modification et de création. Un antivirus ou une sauvegarde peut rajeunir un fichier.");
            }
        });
        if list.is_empty() {
            return;
        }
        let can = self.selected.is_some_and(|s| self.deletable(s));
        let mut pick = None;
        table(ui, "t_inutilises")
            .column(Column::exact(64.0))
            .column(Column::remainder().at_least(180.0).clip(true))
            .column(Column::initial(84.0))
            .column(Column::initial(104.0))
            .column(Column::initial(104.0))
            .column(Column::initial(160.0).clip(true))
            .header(26.0, |mut h| {
                header(&mut h, "Indice", false);
                header(&mut h, "Élément", false);
                header(&mut h, "Sur disque", true);
                header(&mut h, "Inactif depuis", true);
                header(&mut h, "Avis", false);
                header(&mut h, "Nature", false);
            })
            .body(|b| {
                b.rows(26.0, list.len(), |mut row| {
                    let s = &list[row.index()];
                    let i = s.node;
                    let n = self.tree.nodes[i as usize];
                    row.set_selected(self.selected == Some(i));
                    row.col(|ui| theme::score(ui, s.index));
                    row.col(|ui| name_label(ui, &self.tree, i, true));
                    right(&mut row, human(n.alloc));
                    right(&mut row, s.advice.idle.map_or_else(String::new, age));
                    row.col(|ui| risk_pill(ui, s.advice.risk));
                    row.col(|ui| {
                        ui.add(egui::Label::new(s.advice.kind.label()).selectable(false).truncate());
                    });
                    let r = row.response().on_hover_ui(|ui| {
                        ui.set_max_width(420.0);
                        ui.strong(format!("Indice {} sur 100", s.index));
                        ui.label(format!("Dernier signe d'activité : {}", date(n.used_day as u32 * 86_400)));
                        ui.label(s.advice.kind.advice());
                        for (_, w) in warnings(&self.tree, &s.advice) {
                            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
                        }
                    });
                    if r.clicked() || r.secondary_clicked() {
                        pick = Some(i);
                    }
                    r.context_menu(|ui| menu(ui, &self.tree, i, can, cmd));
                });
            });
        if let Some(i) = pick {
            self.select(i);
        }
    }

    fn map_panel(&mut self, ui: &mut egui::Ui, cmd: &mut Option<Cmd>) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme::segmented(ui, &mut self.weight, &[(Weight::Alloc, "Sur disque"), (Weight::Logical, "Logique")]);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // Fil d'Ariane : les premiers niveaux cèdent la place si le chemin est long.
                    let mut chain = vec![];
                    let mut i = self.zoom;
                    while i != NONE {
                        chain.push(i);
                        i = self.tree.nodes[i as usize].parent;
                    }
                    chain.reverse();
                    let skip = chain.len().saturating_sub(5);
                    if skip > 0 {
                        chain.drain(1..=skip);
                    }
                    for (k, &i) in chain.iter().enumerate() {
                        if k > 0 {
                            ui.weak(if k == 1 && skip > 0 { "… ›" } else { "›" });
                        }
                        let last = k + 1 == chain.len();
                        if ui.add(egui::Button::new(self.tree.display_name(i)).selected(last).frame(last).truncate()).clicked() {
                            self.zoom = i;
                        }
                    }
                });
            });
        });
        let mut act = None;
        {
            let (tree, sel) = (&self.tree, self.selected);
            let can = sel.is_some_and(|s| self.deletable(s));
            let mut menu_cmd = None;
            let a = self.map.show(ui, tree, self.zoom, sel, self.weight, &self.colors, self.highlight, |ui| {
                if let Some(s) = sel {
                    menu(ui, tree, s, can, &mut menu_cmd);
                }
            });
            if menu_cmd.is_some() {
                *cmd = menu_cmd;
            }
            if a.is_some() {
                act = a;
            }
        }
        match act {
            Some(map::Action::Select(i) | map::Action::Menu(i)) => {
                self.tab = Tab::Tree;
                self.select(i);
            }
            Some(map::Action::Zoom(i)) => self.zoom = i,
            None => {}
        }
    }

    fn types(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong("Types de fichiers").on_hover_text("Cliquez sur un type pour le faire ressortir sur la carte");
            if self.highlight.is_some() && ui.small_button("Tout afficher").clicked() {
                self.highlight = None;
            }
        });
        let total = self.tree.nodes[0].alloc.max(1);
        let mut toggle = None;
        table(ui, "t_types")
            .column(Column::exact(14.0))
            .column(Column::remainder().at_least(50.0).clip(true))
            .column(Column::initial(76.0))
            .column(Column::initial(48.0))
            .header(26.0, |mut h| {
                h.col(|_| {});
                header(&mut h, "Type", false);
                header(&mut h, "Taille", true);
                header(&mut h, "Part", true);
            })
            .body(|b| {
                b.rows(26.0, self.stats.len(), |mut row| {
                    let s = self.stats[row.index()];
                    row.set_selected(self.highlight == Some(s.ext));
                    row.col(|ui| {
                        let [r, g, b] = self.colors[s.ext as usize];
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, Color32::from_rgb(r, g, b));
                    });
                    row.col(|ui| {
                        let n = self.tree.ext_name(s.ext);
                        ui.label(if n.is_empty() { "sans extension".into() } else { format!(".{n}") });
                    });
                    right(&mut row, human(s.alloc));
                    right(&mut row, percent(s.alloc, total));
                    if row.response().on_hover_text(format!("{} fichiers", count(s.files))).clicked() {
                        toggle = Some(s.ext);
                    }
                });
            });
        if let Some(e) = toggle {
            self.highlight = if self.highlight == Some(e) { None } else { Some(e) };
        }
    }

    fn tree_table(&mut self, ui: &mut egui::Ui, cmd: &mut Option<Cmd>) {
        let (mut toggle, mut pick) = (None, None);
        // Navigation au clavier
        if let Some(s) = self.selected.filter(|_| !ui.ctx().wants_keyboard_input() && self.confirm.is_none()) {
            let step = |k| ui.input(|i| i.key_pressed(k));
            let open = self.tree.nodes[s as usize].has(F_EXPANDED);
            let at = self.rows.iter().position(|r| r.0 == s);
            let near = |d: isize| at.and_then(|p| self.rows.get(p.checked_add_signed(d)?)).map(|r| r.0);
            if step(egui::Key::ArrowDown) {
                pick = near(1);
            } else if step(egui::Key::ArrowUp) {
                pick = near(-1);
            } else if step(egui::Key::ArrowRight) && !open || step(egui::Key::ArrowLeft) && open {
                toggle = Some(s);
            } else if step(egui::Key::ArrowLeft) {
                pick = Some(self.tree.nodes[s as usize].parent).filter(|&p| p != NONE);
            }
            self.scroll |= pick.is_some();
        }
        let mut t = table(ui, "t_arbre")
            .column(Column::remainder().at_least(180.0).clip(true))
            .column(Column::initial(96.0))
            .column(Column::initial(82.0))
            .column(Column::initial(82.0))
            .column(Column::initial(76.0))
            .column(Column::initial(80.0))
            .sense(Sense::click());
        if std::mem::take(&mut self.scroll) {
            let want = pick.or(self.selected);
            if let Some(p) = self.rows.iter().position(|r| Some(r.0) == want) {
                t = t.scroll_to_row(p, if pick.is_some() { None } else { Some(Align::Center) });
            }
        }
        let can = self.selected.is_some_and(|s| self.deletable(s));
        t.header(26.0, |mut h| {
            header(&mut h, "Nom", false);
            header(&mut h, "Part du dossier", false);
            header(&mut h, "Sur disque", true);
            header(&mut h, "Logique", true);
            header(&mut h, "Fichiers", true);
            header(&mut h, "Modifié", true);
        })
        .body(|b| {
            b.rows(26.0, self.rows.len(), |mut row| {
                let (i, depth) = self.rows[row.index()];
                let n = self.tree.nodes[i as usize];
                row.set_selected(self.selected == Some(i));
                row.col(|ui| {
                    ui.add_space(depth.min(40) as f32 * 14.0);
                    let (r, arrow) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), Sense::click());
                    if n.child_count > 0 {
                        egui::collapsing_header::paint_default_icon(ui, n.has(F_EXPANDED) as u8 as f32, &arrow.clone().with_new_rect(r.shrink(3.0)));
                        if arrow.clicked() {
                            toggle = Some(i);
                        }
                    }
                    name_label(ui, &self.tree, i, false);
                });
                row.col(|ui| {
                    let p = if n.parent == NONE { n.alloc } else { self.tree.nodes[n.parent as usize].alloc };
                    bar(ui, n.alloc, p);
                });
                right(&mut row, human(n.alloc));
                right(&mut row, human(n.logical));
                right(&mut row, if n.is_dir() { count(n.files as u64) } else { String::new() });
                right(&mut row, date(n.mtime));
                let r = row.response();
                if r.clicked() || r.secondary_clicked() {
                    pick = Some(i);
                }
                if r.double_clicked() && n.child_count > 0 {
                    toggle = Some(i);
                }
                r.context_menu(|ui| menu(ui, &self.tree, i, can, cmd));
            });
        });
        if pick.is_some() {
            self.selected = pick;
        }
        if let Some(i) = toggle {
            self.edit(|t| t.nodes[i as usize].flags ^= F_EXPANDED);
            self.flatten();
        }
    }

    fn flat_table(&mut self, ui: &mut egui::Ui, search: bool, cmd: &mut Option<Cmd>) {
        let list = if search { &self.found } else { &self.top };
        let can = self.selected.is_some_and(|s| self.deletable(s));
        let mut pick = None;
        if search && list.len() == TOP {
            ui.weak(format!("Les {TOP} plus gros résultats sont affichés."));
        }
        table(ui, "t_liste")
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(90.0))
            .column(Column::initial(90.0))
            .column(Column::initial(84.0))
            .sense(Sense::click())
            .header(26.0, |mut h| {
                header(&mut h, "Chemin", false);
                header(&mut h, "Sur disque", true);
                header(&mut h, "Logique", true);
                header(&mut h, "Modifié", true);
            })
            .body(|b| {
                b.rows(26.0, list.len(), |mut row| {
                    let i = list[row.index()];
                    let n = self.tree.nodes[i as usize];
                    row.set_selected(self.selected == Some(i));
                    row.col(|ui| name_label(ui, &self.tree, i, true));
                    right(&mut row, human(n.alloc));
                    right(&mut row, human(n.logical));
                    right(&mut row, date(n.mtime));
                    let r = row.response();
                    if r.clicked() || r.secondary_clicked() {
                        pick = Some(i);
                    }
                    r.context_menu(|ui| menu(ui, &self.tree, i, can, cmd));
                });
            });
        if let Some(i) = pick {
            self.select(i);
        }
    }

    fn dupes_panel(&mut self, ui: &mut egui::Ui, cmd: &mut Option<Cmd>) {
        if let Some(j) = &self.dupe_job {
            let (d, t) = (j.progress.done.load(Relaxed), j.progress.total.load(Relaxed));
            ui.label("Comparaison du contenu des fichiers de même taille…");
            ui.add(egui::ProgressBar::new(d as f32 / t.max(1) as f32).desired_width(420.0).text(format!("{} sur {}", human(d), human(t))));
            if ui.button("Annuler").clicked() {
                self.dupe_job = None;
            }
            return;
        }
        ui.horizontal(|ui| {
            if theme::primary(ui, !self.busy(), "Chercher les doublons").clicked() {
                let t = self.tree.clone();
                self.dupe_job = Some(Job::spawn(ui.ctx(), move |p| dupes::find(&t, 0, 1 << 20, 0, p)));
            }
            match &self.dupes {
                None => ui.weak("Fichiers d'au moins 1 Mio. Les fichiers en ligne (OneDrive…) ne sont pas téléchargés."),
                Some(d) if d.is_empty() => ui.label("Aucun doublon."),
                Some(d) => ui.label(format!("{} groupe{}, {} récupérables", count(d.len() as u64), if d.len() > 1 { "s" } else { "" }, human(d.iter().map(|g| g.wasted()).sum()))),
            };
        });
        let Some(groups) = &self.dupes else { return };
        let can = self.selected.is_some_and(|s| self.deletable(s));
        let mut pick = None;
        table(ui, "t_doublons")
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(100.0))
            .sense(Sense::click())
            .header(26.0, |mut h| {
                header(&mut h, "Fichiers identiques", false);
                header(&mut h, "Récupérable", true);
            })
            .body(|b| {
                b.rows(26.0, self.dupe_rows.len(), |mut row| {
                    let (g, i) = self.dupe_rows[row.index()];
                    let g = &groups[g as usize];
                    if i == NONE {
                        row.col(|ui| {
                            ui.strong(format!("{} exemplaires de {}", g.files.len(), human(g.size)));
                        });
                        right(&mut row, human(g.wasted()));
                        return;
                    }
                    row.set_selected(self.selected == Some(i));
                    row.col(|ui| {
                        ui.add_space(16.0);
                        name_label(ui, &self.tree, i, true);
                    });
                    row.col(|_| {});
                    let r = row.response();
                    if r.clicked() || r.secondary_clicked() {
                        pick = Some(i);
                    }
                    r.context_menu(|ui| menu(ui, &self.tree, i, can, cmd));
                });
            });
        if let Some(i) = pick {
            self.select(i);
        }
    }
}

/// Carte d'un disque, à cocher ; renvoie vrai si l'analyse de ce seul disque est demandée.
fn volume_card(ui: &mut egui::Ui, v: &sys::Volume, on: &mut bool) -> bool {
    let mut frame = theme::card(ui);
    if *on {
        frame = frame.stroke(egui::Stroke::new(1.5_f32, theme::ACCENT));
    }
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::checkbox(ui, on, RichText::new(v.path.display().to_string()).size(17.0).strong()).on_hover_text("Cocher pour analyser plusieurs disques ensemble");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(&v.fs).small().weak()));
            });
            ui.add(egui::Label::new(RichText::new(if v.label.is_empty() { "Disque local" } else { &v.label }).weak()).truncate());
            ui.add_space(4.0);
            theme::usage(ui, v.total.saturating_sub(v.free), v.total, ui.available_width());
            ui.horizontal(|ui| {
                ui.label(format!("{} libres sur {}", human(v.free), human(v.total)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button("Analyser").on_hover_text("Ce disque seulement").clicked()).inner
            })
            .inner
        })
        .inner
}

/// « 3 ans », « 8 mois »
fn age(days: u16) -> String {
    match days {
        0..=1 => format!("{days} jour"),
        2..=59 => format!("{days} jours"),
        60..=729 => format!("{} mois", days as u32 * 12 / 365),
        _ => format!("{:.1} ans", days as f32 / 365.0).replace(".0", "").replace('.', ","),
    }
}

/// Avertissements propres à cet élément ; vrai pour les plus importants.
fn warnings(tree: &Tree, a: &Advice) -> Vec<(bool, String)> {
    let mut w = vec![];
    let s = |n: u32| if n > 1 { "s" } else { "" };
    if a.sensitive > 0 {
        let e = a.example.map_or_else(String::new, |e| format!(", dont « {} »", tree.display_name(e)));
        w.push((true, format!("{} fichier{} peut-être sensible{} (identité, argent, mots de passe…){e}", a.sensitive, s(a.sensitive), s(a.sensitive))));
    }
    if a.system > 0 {
        w.push((true, format!("{} fichier{} marqué{} « système » par Windows", a.system, s(a.system), s(a.system))));
    }
    if a.unreadable > 0 {
        w.push((true, format!("{} dossier{} illisible{} : leur contenu n'a pas pu être vérifié", a.unreadable, s(a.unreadable), s(a.unreadable))));
    }
    if a.cloud > 0 {
        w.push((false, format!("{} fichier{} en ligne : la copie du cloud sera supprimée aussi", a.cloud, s(a.cloud))));
    }
    match a.idle {
        Some(d) if d < 90 => w.push((false, if d == 0 { "Utilisé aujourd'hui".into() } else { format!("Utilisé il y a {}", age(d)) })),
        None => w.push((false, "Date de dernière utilisation inconnue".into())),
        _ => {}
    }
    w
}

fn risk_pill(ui: &mut egui::Ui, r: Risk) {
    let text = match r {
        Risk::Low => "Peu risqué",
        Risk::Check => "À vérifier",
        Risk::High => "Sensible",
    };
    theme::pill(ui, text, theme::risk_color(ui, r));
}

fn table<'a>(ui: &'a mut egui::Ui, id: &str) -> TableBuilder<'a> {
    TableBuilder::new(ui).id_salt(id).striped(true).resizable(true).auto_shrink(false).sense(Sense::click()).cell_layout(Layout::left_to_right(Align::Center))
}

fn header(h: &mut egui_extras::TableRow, text: &str, to_right: bool) {
    h.col(|ui| {
        if to_right {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(text).small().weak()));
        } else {
            ui.label(RichText::new(text).small().weak());
        }
    });
}

fn right(row: &mut egui_extras::TableRow, text: String) {
    row.col(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.add(egui::Label::new(text).selectable(false).truncate()));
    });
}

fn percent(a: u64, b: u64) -> String {
    format!("{:.1} %", a as f64 * 100.0 / b.max(1) as f64).replace('.', ",")
}

fn bar(ui: &mut egui::Ui, a: u64, b: u64) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
    let f = (a as f64 / b.max(1) as f64).min(1.0) as f32;
    let p = ui.painter();
    p.rect_filled(r, 5.0, ui.visuals().extreme_bg_color);
    p.rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width() * f, r.height())), 5.0, theme::ACCENT.gamma_multiply(0.75));
    p.text(r.right_center() - egui::vec2(6.0, 0.0), egui::Align2::RIGHT_CENTER, percent(a, b), egui::FontId::proportional(11.5), ui.visuals().text_color());
}

fn name_label(ui: &mut egui::Ui, tree: &Tree, i: u32, full: bool) {
    let n = &tree.nodes[i as usize];
    theme::kind_icon(ui, n.is_dir());
    let mut t = RichText::new(if full { tree.display_path(i) } else { tree.display_name(i).into_owned() });
    if n.is_dir() {
        t = t.strong();
    }
    ui.add(egui::Label::new(t).selectable(false).truncate());
    for (f, s) in [
        (F_ERROR, "illisible"),
        (F_LINK, "lien"),
        (F_HARDLINK, "déjà compté"),
        (F_CLOUD, "en ligne"),
        (F_META, "système"),
    ] {
        if n.has(f) && !(i == 0 && tree.is_combined()) {
            ui.weak(s);
        }
    }
}

fn menu(ui: &mut egui::Ui, tree: &Tree, i: u32, can_delete: bool, cmd: &mut Option<Cmd>) {
    let mut item = |ui: &mut egui::Ui, on: bool, label: &str, c: Cmd| {
        if ui.add_enabled(on, egui::Button::new(label)).clicked() {
            *cmd = Some(c);
            ui.close();
        }
    };
    let n = &tree.nodes[i as usize];
    let real = !n.has(F_META);
    item(ui, real, "Ouvrir", Cmd::Open(i));
    item(ui, real, "Afficher dans l'explorateur", Cmd::Reveal(i));
    item(ui, !(i == 0 && tree.is_combined()), "Copier le chemin", Cmd::Copy(i));
    item(ui, n.child_count > 0, "Zoomer sur la carte", Cmd::Zoom(i));
    ui.separator();
    item(ui, can_delete, "Mettre à la corbeille…", Cmd::Trash(i));
    item(ui, can_delete, "Détruire définitivement…", Cmd::Destroy(i));
}
