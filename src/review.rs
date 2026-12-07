//! Janela "Revisar memória": problemas encontrados pelo auditor e lições propostas.
//! Cada ação é um clique explícito; as que não têm volta pedem uma segunda confirmação.

use crate::actions;
use crate::memory::{self, Issue, Kind, Report, Severity};
use eframe::egui::{self, Color32, RichText, ViewportBuilder, ViewportId};
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;

const RED: Color32 = Color32::from_rgb(255, 69, 58);
const AMBER: Color32 = Color32::from_rgb(255, 159, 10);
const GREEN: Color32 = Color32::from_rgb(48, 209, 88);

#[derive(Default)]
pub struct Review {
    pub open: bool,
    /// texto de "How to apply" digitado, por lesson_id
    how: HashMap<String, String>,
    /// ação aguardando a segunda confirmação
    confirm: Option<String>,
    msg: Option<(String, bool)>,
}

/// Botão com confirmação em dois cliques quando `needs_confirm`.
fn guarded(ui: &mut egui::Ui, st: &mut Review, key: &str, label: &str, needs_confirm: bool) -> bool {
    let asking = st.confirm.as_deref() == Some(key);
    let text = if asking { format!("Confirmar: {label}?") } else { label.to_string() };
    let mut b = egui::Button::new(text);
    if asking {
        b = b.fill(RED.gamma_multiply(0.45));
    }
    if !ui.add(b).clicked() {
        return false;
    }
    if needs_confirm && !asking {
        st.confirm = Some(key.to_string());
        return false;
    }
    st.confirm = None;
    true
}

fn outcome(st: &mut Review, tx: &Sender<()>, r: actions::Result<String>) {
    match r {
        Ok(m) => {
            st.msg = Some((m, true));
            let _ = tx.send(()); // reescaneia para refletir a mudança
        }
        Err(e) => st.msg = Some((e, false)),
    }
}

fn issue_row(ui: &mut egui::Ui, st: &mut Review, tx: &Sender<()>, dir: &Path, i: &Issue) {
    let col = if i.severity() == Severity::Error { RED } else { AMBER };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("●").color(col));
        ui.label(RichText::new(format!("{} · {}", i.project, i.summary())));
    });
    let key = |a: &str| format!("{a}:{}:{}", i.project, i.file);
    let protected = std::fs::read_to_string(dir.join(&i.file)).is_ok_and(|t| actions::is_protected(&t));
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        match i.kind {
            Kind::Secret | Kind::Injection => {
                if guarded(ui, st, &key("arquivar"), "Arquivar", protected) {
                    outcome(st, tx, actions::archive(dir, &i.file, true).map(|_| format!("{} arquivada", i.file)));
                }
                if guarded(ui, st, &key("apagar"), "Apagar", true) {
                    outcome(st, tx, actions::delete(dir, &i.file, i.kind).map(|_| format!("{} apagada", i.file)));
                }
            }
            Kind::Duplicate => {
                if guarded(ui, st, &key("arquivar"), "Arquivar duplicata", protected) {
                    outcome(st, tx, actions::archive(dir, &i.file, true).map(|_| format!("{} arquivada", i.file)));
                }
            }
            Kind::IndexMissingFile => {
                if guarded(ui, st, &key("indice"), "Remover do índice", false) {
                    outcome(st, tx, actions::drop_index_entry(dir, &i.file).map(|_| "linha removida do índice".into()));
                }
            }
            Kind::Orphan => {
                if guarded(ui, st, &key("incluir"), "Incluir no índice", false) {
                    outcome(st, tx, actions::add_to_index(dir, &i.file).map(|_| format!("{} incluída no índice", i.file)));
                }
                if guarded(ui, st, &key("arquivar"), "Arquivar", protected) {
                    outcome(st, tx, actions::archive(dir, &i.file, true).map(|_| format!("{} arquivada", i.file)));
                }
            }
            Kind::BadFrontmatter | Kind::TooLarge | Kind::IndexTooLong => {}
        }
        if i.kind != Kind::IndexMissingFile && ui.button("Abrir").clicked() {
            crate::sys::open_path(&dir.join(&i.file));
        }
    });
    ui.add_space(6.0);
}

impl Review {
    pub fn show(&mut self, ctx: &egui::Context, rep: &Report, tx: &Sender<()>) {
        if !self.open {
            return;
        }
        let mut close = false;
        let builder = ViewportBuilder::default()
            .with_title("Claude Island · Revisar memória")
            .with_inner_size([600.0, 580.0])
            .with_min_inner_size([420.0, 320.0]);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("claude-island-review"), builder, |ui, _| {
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                close = true;
            }
            // o fundo do app é transparente (ilha); aqui pintamos o fundo normal
            ui.painter().rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(8.0);
                ui.heading("Revisar memória");
                ui.label(format!("{} memórias · {} problema(s) · {} lição(ões) proposta(s)", rep.memories, rep.issues.len(), rep.lessons.len()));
                if let Some((m, ok)) = &self.msg {
                    ui.colored_label(if *ok { GREEN } else { RED }, m);
                }
                ui.separator();

                ui.label(RichText::new("Problemas").strong());
                if rep.issues.is_empty() {
                    ui.label("Nenhum problema encontrado.");
                }
                for i in &rep.issues {
                    match rep.dirs.get(&i.project) {
                        Some(dir) => issue_row(ui, self, tx, dir, i),
                        None => {
                            ui.label(i.summary());
                        }
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.label(RichText::new("Lições propostas").strong());
                ui.label(RichText::new("Aprovar grava uma memória `feedback` e inclui no índice. Nada é gravado sem o seu clique.").weak());
                if rep.lessons.is_empty() {
                    ui.label("Nenhuma lição pendente.");
                }
                for l in &rep.lessons {
                    ui.add_space(6.0);
                    let tag = if l.recurrent() { format!("×{} em {} sessões", l.count, l.sessions) } else { format!("{}x", l.count) };
                    ui.label(RichText::new(format!("{} · {tag} · {}", l.kind.label(), l.project)).color(if l.recurrent() { AMBER } else { Color32::GRAY }));
                    ui.label(&l.excerpt);
                    let how = self.how.entry(l.id.clone()).or_default();
                    ui.add(egui::TextEdit::singleline(how).hint_text("How to apply: o que fazer diferente?").desired_width(f32::INFINITY));
                    let ready = !how.trim().is_empty();
                    let how_text = how.clone();
                    ui.horizontal(|ui| {
                        let dir = rep.dirs.get(&l.project);
                        if ui.add_enabled(ready && dir.is_some(), egui::Button::new("Aprovar")).clicked()
                            && let Some(dir) = dir
                        {
                            let r = actions::approve_lesson(dir, l, &how_text).map(|f| format!("lição registrada em {f}"));
                            if r.is_ok() {
                                self.how.remove(&l.id);
                            }
                            outcome(self, tx, r);
                        }
                        if guarded(ui, self, &format!("descartar:{}", l.id), "Descartar", true) {
                            memory::dismiss(&l.id);
                            self.how.remove(&l.id);
                            outcome(self, tx, Ok("lição descartada".into()));
                        }
                    });
                }
                ui.add_space(12.0);
            });
        });
        if close {
            self.open = false;
            self.confirm = None;
        }
    }
}
