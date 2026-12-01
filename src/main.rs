// Sem janela de console no Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod usage;

use chrono::{DateTime, Datelike, Local, Utc};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Shape, Stroke,
    Vec2,
};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use usage::{Usage, Window};

// ---------- aparência ----------
const COMPACT: Vec2 = vec2(250.0, 38.0);
const COMPACT_V: Vec2 = vec2(46.0, 150.0); // pílula vertical (laterais)
const EXPANDED: Vec2 = vec2(380.0, 232.0);
const MARGIN: f32 = 8.0;
const ANIM_SECS: f32 = 0.22;

const BG: Color32 = Color32::from_rgb(0, 0, 0);
const ACCENT: Color32 = Color32::from_rgb(217, 119, 87); // laranja Claude
const TEXT: Color32 = Color32::from_rgb(245, 245, 247);
const DIM: Color32 = Color32::from_rgb(142, 142, 147);
const TRACK: Color32 = Color32::from_rgb(44, 44, 46);
const BORDER: Color32 = Color32::from_rgb(58, 58, 60);

// ---------- posição na tela ----------
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dock {
    TopLeft,
    TopCenter,
    TopRight,
    SideLeft,
    SideRight,
}

impl Dock {
    const ALL: [Dock; 5] = [
        Dock::TopLeft,
        Dock::TopCenter,
        Dock::TopRight,
        Dock::SideLeft,
        Dock::SideRight,
    ];

    fn key(self) -> &'static str {
        match self {
            Dock::TopLeft => "top-left",
            Dock::TopCenter => "top-center",
            Dock::TopRight => "top-right",
            Dock::SideLeft => "side-left",
            Dock::SideRight => "side-right",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Dock::TopLeft => "topo · esquerda",
            Dock::TopCenter => "topo · centro",
            Dock::TopRight => "topo · direita",
            Dock::SideLeft => "lateral · esquerda",
            Dock::SideRight => "lateral · direita",
        }
    }

    fn from_key(k: &str) -> Option<Dock> {
        Dock::ALL.into_iter().find(|d| d.key() == k.trim())
    }

    fn config_path() -> Option<std::path::PathBuf> {
        let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME"))?;
        Some(std::path::PathBuf::from(base).join("claude-island").join("position.txt"))
    }

    fn load() -> Dock {
        std::env::var("CLAUDE_ISLAND_POSITION")
            .ok()
            .or_else(|| Dock::config_path().and_then(|p| std::fs::read_to_string(p).ok()))
            .and_then(|k| Dock::from_key(&k))
            .unwrap_or(Dock::TopCenter)
    }

    fn save(self) {
        if let Some(p) = Dock::config_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, self.key());
        }
    }

    /// Posição da janela (canto superior esquerdo) para o tamanho atual.
    fn position(self, screen: Vec2, size: Vec2) -> Pos2 {
        let left = MARGIN;
        let right = screen.x - size.x - MARGIN;
        let mid_x = (screen.x - size.x) / 2.0;
        let mid_y = (screen.y - size.y) / 2.0;
        let p = match self {
            Dock::TopLeft => pos2(left, MARGIN),
            Dock::TopCenter => pos2(mid_x, MARGIN),
            Dock::TopRight => pos2(right, MARGIN),
            Dock::SideLeft => pos2(left, mid_y),
            Dock::SideRight => pos2(right, mid_y),
        };
        pos2(p.x.round(), p.y.round())
    }
}

fn level_color(p: f32) -> Color32 {
    if p < 50.0 {
        Color32::from_rgb(48, 209, 88) // verde
    } else if p < 80.0 {
        Color32::from_rgb(255, 159, 10) // âmbar
    } else {
        Color32::from_rgb(255, 69, 58) // vermelho
    }
}

// ---------- estado compartilhado com a thread de consulta ----------
#[derive(Default)]
struct Shared {
    usage: Option<Usage>,
    error: Option<String>,
    updated: Option<Instant>,
}

struct IslandApp {
    shared: Arc<Mutex<Shared>>,
    refresh_tx: Sender<()>,
    pinned: bool,
    last_size: Vec2,
    last_pos: Option<Pos2>,
    dock: Dock,
}

fn spawn_worker(
    ctx: egui::Context,
    shared: Arc<Mutex<Shared>>,
    interval: Duration,
) -> Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    // mostra a última leitura salva enquanto a primeira consulta não volta
    if let Some(u) = usage::cached() {
        shared.lock().unwrap().usage = Some(u);
    }
    std::thread::spawn(move || {
        let mut limited_streak: u32 = 0;
        loop {
        let result = usage::fetch();
        let mut wait = interval;
        {
            let mut s = shared.lock().unwrap();
            match result {
                Ok(u) => {
                    limited_streak = 0;
                    s.usage = Some(u);
                    s.error = None;
                    s.updated = Some(Instant::now());
                }
                Err(e) => {
                    if e.rate_limited {
                        // espera o que o servidor pediu ou dobra a cada 429 (máx. 15 min)
                        limited_streak = (limited_streak + 1).min(6);
                        let backoff = interval * 2u32.pow(limited_streak);
                        wait = e.retry_after.unwrap_or(backoff).max(backoff).min(Duration::from_secs(900));
                    }
                    s.error = Some(e.msg);
                }
            }
        }
        ctx.request_repaint();
        match rx.recv_timeout(wait) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        }
    });
    tx
}

// ---------- formatação ----------
fn fmt_until(t: DateTime<Utc>) -> String {
    let secs = (t - Utc::now()).num_seconds();
    if secs <= 0 {
        return "agora".into();
    }
    let (d, h, m) = (secs / 86_400, (secs % 86_400) / 3600, (secs % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{}m", m.max(1))
    }
}

fn weekday_pt(t: &DateTime<Local>) -> &'static str {
    ["seg", "ter", "qua", "qui", "sex", "sáb", "dom"][t.weekday().num_days_from_monday() as usize]
}

fn reset_text(w: &Window, weekly: bool) -> String {
    match w.resets_at {
        None => "sem uso nesta janela".into(),
        Some(t) if weekly => {
            let local = t.with_timezone(&Local);
            format!(
                "reinicia {} {} · em {}",
                weekday_pt(&local),
                local.format("%H:%M"),
                fmt_until(t)
            )
        }
        Some(t) => format!(
            "reinicia em {} · {}",
            fmt_until(t),
            t.with_timezone(&Local).format("%H:%M")
        ),
    }
}

// ---------- desenho ----------
fn spark(p: &egui::Painter, c: Pos2, r: f32, col: Color32) {
    for i in 0..6 {
        let a = i as f32 * std::f32::consts::PI / 6.0;
        let d = vec2(a.cos(), a.sin()) * r;
        p.line_segment([c - d, c + d], Stroke::new(r * 0.32, col));
    }
}

fn ring(p: &egui::Painter, c: Pos2, r: f32, pct: f32, col: Color32) {
    p.circle_stroke(c, r, Stroke::new(2.5, TRACK));
    let frac = (pct / 100.0).clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    let n = ((64.0 * frac) as usize).max(2);
    let start = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + std::f32::consts::TAU * frac * i as f32 / n as f32;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(2.5, col)));
}

fn bar(p: &egui::Painter, rect: Rect, pct: f32, col: Color32) {
    p.rect_filled(rect, CornerRadius::same(3), TRACK);
    let w = rect.width() * (pct / 100.0).clamp(0.0, 1.0);
    if w > 0.5 {
        let fill = Rect::from_min_size(rect.min, vec2(w.max(6.0), rect.height()));
        p.rect_filled(fill, CornerRadius::same(3), col);
    }
}

/// Mini-esquema de tela mostrando onde a ilha fica.
fn dock_icon(p: &egui::Painter, rect: Rect, dock: Dock, active: bool, hovered: bool, a: f32) {
    let frame = if active { ACCENT } else if hovered { TEXT } else { DIM };
    p.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.2, frame.gamma_multiply(a)),
        egui::StrokeKind::Inside,
    );
    let (w, h) = (7.0, 3.0);
    let (vw, vh) = (3.0, 7.0);
    let m = rect.shrink(2.5);
    let r = match dock {
        Dock::TopLeft => Rect::from_min_size(m.left_top(), vec2(w, h)),
        Dock::TopCenter => Rect::from_center_size(pos2(m.center().x, m.top() + h / 2.0), vec2(w, h)),
        Dock::TopRight => Rect::from_min_size(pos2(m.right() - w, m.top()), vec2(w, h)),
        Dock::SideLeft => Rect::from_center_size(pos2(m.left() + vw / 2.0, m.center().y), vec2(vw, vh)),
        Dock::SideRight => Rect::from_center_size(pos2(m.right() - vw / 2.0, m.center().y), vec2(vw, vh)),
    };
    p.rect_filled(r, CornerRadius::same(1), frame.gamma_multiply(a));
}

impl IslandApp {
    fn place_window(&mut self, ctx: &egui::Context, size: Vec2) {
        if (size - self.last_size).length() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            self.last_size = size;
        }
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        if let Some(m) = monitor {
            let pos = self.dock.position(m, size);
            if self.last_pos.is_none_or(|p| (p - pos).length() > 0.5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                self.last_pos = Some(pos);
            }
        }
    }
}

impl eframe::App for IslandApp {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0] // fundo totalmente transparente
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // ----- expandir ao passar o mouse (ou fixado por clique) -----
        let hovered = ctx.input(|i| i.pointer.hover_pos().is_some());
        let t = ctx.animate_bool_with_time(Id::unique("expand"), hovered || self.pinned, ANIM_SECS);
        let ease = 1.0 - (1.0 - t).powi(3); // ease-out cúbico
        let vertical = matches!(self.dock, Dock::SideLeft | Dock::SideRight);
        let compact = if vertical { COMPACT_V } else { COMPACT };
        let size = compact + (EXPANDED - compact) * ease;
        self.place_window(&ctx, size);

        // ----- dados -----
        let (usage, error, updated) = {
            let s = self.shared.lock().unwrap();
            (s.usage.clone(), s.error.clone(), s.updated)
        };
        let five = usage.as_ref().and_then(|u| u.five_hour.clone());
        let week = usage.as_ref().and_then(|u| u.seven_day.clone());
        let p5 = ctx.animate_value_with_time(
            Id::unique("p5"),
            five.as_ref().map_or(0.0, |w| w.percent),
            0.6,
        );
        let p7 = ctx.animate_value_with_time(
            Id::unique("p7"),
            week.as_ref().map_or(0.0, |w| w.percent),
            0.6,
        );

        // ----- pílula -----
        let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
        let painter = ui.painter_at(rect);
        let base_r = compact.x.min(compact.y) / 2.0;
        let radius = (base_r + (26.0 - base_r) * ease) as u8;
        // 1px de folga: evita franjas claras do antialiasing na borda da janela transparente
        painter.rect_filled(rect.shrink(1.0), CornerRadius::same(radius), BG);

        let pill = ui.interact(rect, Id::unique("pill"), Sense::click());
        if pill.clicked() {
            self.pinned = !self.pinned;
        }
        if pill.secondary_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let small = FontId::proportional(11.5);
        let body = FontId::proportional(13.0);
        let big = FontId::proportional(20.0);

        // ----- conteúdo compacto -----
        let a_compact = (1.0 - ease * 2.5).clamp(0.0, 1.0);
        if a_compact > 0.0 {
            let cy = rect.center().y;
            if vertical {
                let cx = rect.center().x;
                spark(&painter, pos2(cx, 18.0), 6.0, ACCENT.gamma_multiply(a_compact));
                if five.is_none() && week.is_none() {
                    let msg = if error.is_some() { "⚠" } else { "…" };
                    painter.text(
                        pos2(cx, cy),
                        Align2::CENTER_CENTER,
                        msg,
                        body.clone(),
                        DIM.gamma_multiply(a_compact),
                    );
                } else {
                    for (y0, label, pct) in [(40.0, "5h", p5), (94.0, "7d", p7)] {
                        let col = level_color(pct);
                        painter.text(
                            pos2(cx, y0),
                            Align2::CENTER_CENTER,
                            label,
                            small.clone(),
                            DIM.gamma_multiply(a_compact),
                        );
                        ring(&painter, pos2(cx, y0 + 16.0), 7.0, pct, col.gamma_multiply(a_compact));
                        painter.text(
                            pos2(cx, y0 + 34.0),
                            Align2::CENTER_CENTER,
                            format!("{:.0}%", pct),
                            body.clone(),
                            TEXT.gamma_multiply(a_compact),
                        );
                    }
                    if error.is_some() {
                        painter.circle_filled(
                            pos2(cx, rect.bottom() - 10.0),
                            2.5,
                            Color32::from_rgb(255, 159, 10).gamma_multiply(a_compact),
                        );
                    }
                }
            } else {
            spark(&painter, pos2(20.0, cy), 6.0, ACCENT.gamma_multiply(a_compact));

            if five.is_none() && week.is_none() {
                let msg = if error.is_some() { "⚠ sem dados" } else { "carregando…" };
                painter.text(
                    pos2(rect.right() - 18.0, cy),
                    Align2::RIGHT_CENTER,
                    msg,
                    body.clone(),
                    DIM.gamma_multiply(a_compact),
                );
            } else {
                for (x, label, pct) in [(118.0, "5h", p5), (196.0, "7d", p7)] {
                    let col = level_color(pct);
                    ring(&painter, pos2(x - 32.0, cy), 7.0, pct, col.gamma_multiply(a_compact));
                    painter.text(
                        pos2(x - 20.0, cy),
                        Align2::LEFT_CENTER,
                        label,
                        small.clone(),
                        DIM.gamma_multiply(a_compact),
                    );
                    painter.text(
                        pos2(x + 30.0, cy),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}%", pct),
                        body.clone(),
                        TEXT.gamma_multiply(a_compact),
                    );
                }
                if error.is_some() {
                    // ponto âmbar = dados antigos, última consulta falhou
                    painter.circle_filled(
                        pos2(rect.right() - 14.0, cy),
                        3.0,
                        Color32::from_rgb(255, 159, 10).gamma_multiply(a_compact),
                    );
                }
            }
            }
        }

        // ----- conteúdo expandido -----
        let a = ((ease - 0.55) / 0.45).clamp(0.0, 1.0);
        if a > 0.0 {
            let l = rect.left() + 22.0;
            let r = rect.right() - 22.0;
            let mut y = 24.0;

            spark(&painter, pos2(l + 6.0, y), 6.0, ACCENT.gamma_multiply(a));
            painter.text(
                pos2(l + 20.0, y),
                Align2::LEFT_CENTER,
                "Claude Code",
                FontId::proportional(14.0),
                TEXT.gamma_multiply(a),
            );
            let status = match (&error, updated) {
                (Some(e), _) => e.clone(),
                (None, Some(t)) => {
                    let s = t.elapsed().as_secs();
                    if s < 60 { "atualizado agora".into() } else { format!("atualizado há {}min", s / 60) }
                }
                _ => "carregando…".into(),
            };
            let status_col = if error.is_some() { Color32::from_rgb(255, 159, 10) } else { DIM };
            painter.text(pos2(r, y), Align2::RIGHT_CENTER, status, small.clone(), status_col.gamma_multiply(a));
            y += 24.0;

            for (title, win, pct, weekly) in [
                ("Sessão · 5 horas", &five, p5, false),
                ("Semana · 7 dias", &week, p7, true),
            ] {
                let col = level_color(pct);
                painter.text(pos2(l, y + 9.0), Align2::LEFT_CENTER, title, body.clone(), TEXT.gamma_multiply(a));
                painter.text(
                    pos2(r, y + 9.0),
                    Align2::RIGHT_CENTER,
                    if win.is_some() { format!("{:.0}%", pct) } else { "—".into() },
                    big.clone(),
                    col.gamma_multiply(a),
                );
                y += 24.0;
                bar(&painter, Rect::from_min_max(pos2(l, y), pos2(r, y + 6.0)), pct, col.gamma_multiply(a));
                y += 16.0;
                let rt = win.as_ref().map_or("—".into(), |w| reset_text(w, weekly));
                painter.text(pos2(l, y), Align2::LEFT_CENTER, rt, small.clone(), DIM.gamma_multiply(a));
                y += 18.0;
            }

            // limites por modelo (se o plano tiver)
            let mut extras = Vec::new();
            if let Some(u) = &usage {
                if let Some(w) = &u.seven_day_opus {
                    extras.push(format!("Opus {:.0}%", w.percent));
                }
                if let Some(w) = &u.seven_day_sonnet {
                    extras.push(format!("Sonnet {:.0}%", w.percent));
                }
            }
            if !extras.is_empty() {
                painter.text(
                    pos2(l, y + 4.0),
                    Align2::LEFT_CENTER,
                    format!("7d por modelo: {}", extras.join(" · ")),
                    small.clone(),
                    DIM.gamma_multiply(a),
                );
            }

            // separador + rodapé: seletor de posição e ações
            let fy = rect.bottom() - 20.0;
            painter.line_segment(
                [pos2(l, fy - 16.0), pos2(r, fy - 16.0)],
                Stroke::new(1.0, BORDER.gamma_multiply(a * 0.7)),
            );

            let mut hovered_dock = None;
            let mut ix = l;
            for d in Dock::ALL {
                let ir = Rect::from_min_size(pos2(ix, fy - 7.0), vec2(20.0, 14.0));
                let resp = ui.interact(ir.expand(3.0), Id::unique(("dock", d.key())), Sense::click());
                if resp.hovered() {
                    hovered_dock = Some(d);
                }
                dock_icon(&painter, ir, d, d == self.dock, resp.hovered(), a);
                if resp.clicked() && d != self.dock {
                    self.dock = d;
                    self.last_pos = None;
                    d.save();
                }
                ix += 26.0;
            }
            painter.text(
                pos2(ix + 4.0, fy),
                Align2::LEFT_CENTER,
                hovered_dock.unwrap_or(self.dock).label(),
                small.clone(),
                DIM.gamma_multiply(a),
            );

            let mut x = r;
            for (label, id) in [("sair", "quit"), ("atualizar", "refresh")] {
                let galley = painter.layout_no_wrap(label.into(), small.clone(), DIM);
                let br = Rect::from_min_size(pos2(x - galley.size().x, fy - 8.0), vec2(galley.size().x, 16.0));
                let resp = ui.interact(br.expand(3.0), Id::unique(id), Sense::click());
                let c = if resp.hovered() { TEXT } else { DIM };
                painter.text(pos2(br.right(), fy), Align2::RIGHT_CENTER, label, small.clone(), c.gamma_multiply(a));
                if resp.clicked() {
                    match id {
                        "quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        _ => {
                            let _ = self.refresh_tx.send(());
                        }
                    }
                }
                x = br.left() - 14.0;
            }
        }

        if t > 0.0 && t < 1.0 {
            ctx.request_repaint();
        } else {
            // mantém contagens regressivas em dia
            ctx.request_repaint_after(Duration::from_secs(20));
        }
    }
}

/// Windows 11: remove a borda e o arredondamento que o DWM aplica à janela
/// (são eles que aparecem como contorno claro nos cantos da pílula).
#[cfg(windows)]
fn strip_dwm_frame(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    };
    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
    unsafe {
        let none = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &none as *const _ as *const _, 4);
        let pref = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const _ as *const _,
            4,
        );
    }
}

fn main() -> eframe::Result {
    let interval = std::env::var("CLAUDE_ISLAND_INTERVAL")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(60)
        .max(30);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Claude Island")
            .with_inner_size(COMPACT)
            .with_position(pos2(0.0, MARGIN))
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(
        "Claude Island",
        options,
        Box::new(move |cc| {
            #[cfg(windows)]
            strip_dwm_frame(cc);
            let shared = Arc::new(Mutex::new(Shared::default()));
            let refresh_tx =
                spawn_worker(cc.egui_ctx.clone(), shared.clone(), Duration::from_secs(interval));
            Ok(Box::new(IslandApp {
                shared,
                refresh_tx,
                pinned: false,
                last_size: COMPACT,
                last_pos: None,
                dock: Dock::load(),
            }))
        }),
    )
}
