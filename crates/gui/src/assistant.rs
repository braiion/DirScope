//! Fenêtre « IA » : partager l'analyse avec un assistant, et le connecter.
use crate::format::date;
use crate::theme;
use dirscope_core::export::human;
use dirscope_core::lang::tr;
use dirscope_core::{share, sys, tf, Tree};
use eframe::egui::{self, RichText};
use std::path::PathBuf;

pub struct Assistant {
    /// Date et taille du fichier partagé, s'il existe.
    shared: Option<(u32, u64)>,
    error: Option<String>,
    copied: bool,
}

fn state() -> Option<(u32, u64)> {
    let m = std::fs::metadata(share::file()?).ok()?;
    let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((at as u32, m.len()))
}

fn beside(name: &str) -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name(name)).filter(|p| p.is_file())
}

impl Assistant {
    pub fn new() -> Self {
        Self { shared: state(), error: None, copied: false }
    }

    /// Renvoie vrai quand la fenêtre se ferme.
    pub fn show(&mut self, ctx: &egui::Context, tree: &Tree, space: Option<(u64, u64)>) -> bool {
        let mut close = false;
        let modal = egui::Modal::new("ia".into()).show(ctx, |ui| {
            ui.set_max_width(600.0);
            ui.heading(tr("Demander conseil à une IA", "Ask an AI for advice"));
            ui.label(tr(
                "Votre assistant (Claude, par exemple) lit cette analyse et vous dit ce qui prend de la place et ce qui semble inutile. Il ne peut rien supprimer par DirScope : c'est vous qui décidez.",
                "Your assistant (Claude, for example) reads this analysis and tells you what takes up space and what looks unused. It cannot delete anything through DirScope: you decide.",
            ));
            ui.add_space(10.0);
            ui.strong(tr("1. Partager l'analyse", "1. Share the analysis"));
            ui.label(tr(
                "Sont partagés : les noms de dossiers et de fichiers, leurs tailles et leurs dates. Jamais leur contenu.",
                "What is shared: folder and file names, sizes and dates. Never their content.",
            ));
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr(
                    "⚠ Ce que l'assistant lit est envoyé à son éditeur. Les noms de fichiers sensibles reconnus (paie, banque, mots de passe…) sont masqués, mais ce tri n'est pas parfait et les noms de dossiers restent visibles.",
                    "⚠ Whatever the assistant reads is sent to its provider. File names recognised as sensitive (payslips, bank, passwords…) are hidden, but this is not perfect and folder names stay visible.",
                ),
            );
            ui.horizontal(|ui| {
                let text = if self.shared.is_some() { tr("Partager cette analyse à la place", "Share this analysis instead") } else { tr("Partager cette analyse", "Share this analysis") };
                if theme::primary(ui, true, text).clicked() {
                    let r = share::file().ok_or_else(|| std::io::ErrorKind::NotFound.into()).and_then(|f| share::save(tree, space, &f));
                    self.error = r.err().map(|e| e.to_string());
                    self.shared = state();
                }
                if self.shared.is_some() && ui.button(tr("Arrêter le partage", "Stop sharing")).clicked() {
                    self.error = share::file().and_then(|f| std::fs::remove_file(f).err()).map(|e| e.to_string());
                    self.shared = state();
                }
            });
            match (&self.error, self.shared) {
                (Some(e), _) => {
                    ui.colored_label(theme::risk_color(ui, dirscope_core::advice::Risk::High), e);
                }
                (None, Some((at, size))) => {
                    let (at, size) = (date(at), human(size));
                    ui.label(
                        RichText::new(tf!(
                            "✔ Une analyse est partagée depuis le {at} ({size} sur ce PC). Elle le reste, même DirScope fermé, jusqu'à « Arrêter le partage ».",
                            "✔ An analysis has been shared since {at} ({size} on this PC). It stays shared, even with DirScope closed, until you stop sharing."
                        ))
                        .strong(),
                    );
                }
                _ => {
                    ui.weak(tr("Rien n'est partagé pour l'instant.", "Nothing is shared at the moment."));
                }
            }
            ui.add_space(10.0);
            ui.strong(tr("2. Connecter l'assistant (une seule fois)", "2. Connect the assistant (only once)"));
            let cli = beside(if cfg!(windows) { "dirscope-cli.exe" } else { "dirscope-cli" });
            if let Some(b) = beside("dirscope-ai.mcpb") {
                ui.label(tr(
                    "Claude pour ordinateur : affichez le fichier d'installation, puis double-cliquez dessus.",
                    "Claude desktop app: show the installation file, then double-click it.",
                ));
                if ui.button(tr("Afficher le fichier d'installation", "Show the installation file")).clicked() {
                    self.error = sys::reveal(&b).err().map(|e| e.to_string());
                }
            }
            if let Some(cli) = cli {
                let cli = cli.display().to_string();
                ui.label(tr("Autres assistants compatibles MCP : copiez la configuration dans leurs réglages.", "Other MCP-compatible assistants: copy the configuration into their settings."));
                ui.horizontal(|ui| {
                    if ui.button(tr("Copier la configuration", "Copy the configuration")).clicked() {
                        let path = cli.replace('\\', "\\\\").replace('"', "\\\"");
                        ui.ctx().copy_text(format!("{{\n  \"mcpServers\": {{\n    \"dirscope\": {{\n      \"command\": \"{path}\",\n      \"args\": [\"mcp\"]\n    }}\n  }}\n}}"));
                        self.copied = true;
                    }
                    if ui.button(tr("Copier la commande Claude Code", "Copy the Claude Code command")).clicked() {
                        ui.ctx().copy_text(format!("claude mcp add --scope user dirscope -- \"{cli}\" mcp"));
                        self.copied = true;
                    }
                    if self.copied {
                        ui.weak(tr("Copié", "Copied"));
                    }
                });
            } else {
                ui.weak(tr("dirscope-cli est introuvable : gardez-le dans le même dossier que DirScope.", "dirscope-cli not found: keep it in the same folder as DirScope."));
            }
            ui.add_space(10.0);
            ui.strong(tr("3. Poser la question", "3. Ask"));
            ui.label(tr("« Regarde mon disque avec DirScope : qu'est-ce qui prend de la place pour rien ? »", "“Look at my disk with DirScope: what is taking up space for nothing?”"));
            ui.add_space(10.0);
            close = ui.button(tr("Fermer", "Close")).clicked();
        });
        close || modal.should_close()
    }
}
