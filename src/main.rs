// Sem janela de console no Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod activity;
mod actions;
mod config;
mod history;
mod lessons;
mod memory;
mod review;
mod sessions;
mod sys;
mod tray;
mod usage;

use chrono::{DateTime, Datelike, Local, TimeZone, Utc};
use config::{Accent, Config, Dock, FreePos, Theme};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Shape, Stroke,
    Vec2,
};
use global_hotkey::{hotkey::HotKey, GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use history::{History, Projection, Sample, Which};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use usage::{Usage, Window};

// ---------- aparência ----------
const COMPACT: Vec2 = vec2(250.0, 38.0);
const COMPACT_V: Vec2 = vec2(46.0, 150.0); // pílula vertical (laterais)
const MINI_H: Vec2 = vec2(96.0, 8.0); // faixa fina quando ocioso
const MINI_V: Vec2 = vec2(8.0, 96.0);
const EXPANDED: Vec2 = vec2(380.0, 292.0);
const MARGIN: f32 = 8.0;
const SNAP: f32 = 56.0; // distância de encaixe magnético ao arrastar
const ANIM_SECS: f32 = 0.36;
const CTX_HEADER_H: f32 = 22.0; // título da seção "Contexto"
const CTX_ROW_H: f32 = 19.0;

const AMBER: Color32 = Color32::from_rgb(255, 159, 10);

#[derive(Clone, Copy)]
struct Pal {
    bg: Color32,
    text: Color32,
    dim: Color32,
    track: Color32,
    border: Color32,
    accent: Color32,
}

fn palette(theme: Theme, accent: Accent) -> Pal {
    let [r, g, b] = accent.rgb();
    let accent = Color32::from_rgb(r, g, b);
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match theme {
        Theme::Dark => Pal {
            bg: c(0, 0, 0),
            text: c(245, 245, 247),
            dim: c(142, 142, 147),
            track: c(44, 44, 46),
            border: c(58, 58, 60),
            accent,
        },
        Theme::Light => Pal {
            bg: c(250, 250, 252),
            text: c(28, 28, 30),
            dim: c(110, 110, 116),
            track: c(222, 222, 226),
            border: c(200, 200, 206),
            accent,
        },
        Theme::Midnight => Pal {
            bg: c(10, 14, 30),
            text: c(232, 236, 255),
            dim: c(125, 135, 170),
            track: c(30, 38, 70),
            border: c(45, 55, 95),
            accent,
        },
        Theme::Dracula => Pal {
            bg: c(40, 42, 54),
            text: c(248, 248, 242),
            dim: c(160, 164, 190),
            track: c(68, 71, 90),
            border: c(98, 114, 164),
            accent,
        },
        Theme::Nord => Pal {
            bg: c(46, 52, 64),
            text: c(236, 239, 244),
            dim: c(129, 142, 164),
            track: c(67, 76, 94),
            border: c(76, 86, 106),
            accent,
        },
        Theme::Solarized => Pal {
            bg: c(0, 43, 54),
            text: c(238, 232, 213),
            dim: c(131, 148, 150),
            track: c(7, 54, 66),
            border: c(88, 110, 117),
            accent,
        },
        // verde-pinheiro com destaque vermelho (ignora a cor de destaque escolhida)
        Theme::Natal => Pal {
            bg: c(12, 43, 27),
            text: c(255, 248, 235),
            dim: c(168, 196, 172),
            track: c(30, 70, 48),
            border: c(150, 40, 45),
            accent: c(230, 57, 70),
        },
    }
}

/// Vermelho para segredos/injeção; âmbar para o resto.
fn mem_color(errors: usize) -> Color32 {
    if errors > 0 { Color32::from_rgb(255, 69, 58) } else { AMBER }
}

/// Fileira de luzinhas piscando na borda superior (tema Natal).
fn xmas_lights(p: &egui::Painter, pill: Rect, radius: f32, time: f32, alpha: f32) {
    const COLORS: [Color32; 4] = [
        Color32::from_rgb(230, 57, 70),
        Color32::from_rgb(48, 209, 88),
        Color32::from_rgb(255, 214, 10),
        Color32::from_rgb(100, 180, 255),
    ];
    let (x0, x1) = (pill.left() + radius.max(10.0), pill.right() - radius.max(10.0));
    let n = (((x1 - x0) / 16.0) as usize).max(2);
    for i in 0..=n {
        let x = x0 + (x1 - x0) * i as f32 / n as f32;
        let tw = 0.35 + 0.65 * ((time * 2.6 + i as f32 * 1.7).sin() * 0.5 + 0.5);
        p.circle_filled(pos2(x, pill.top() + 3.0), 1.7, COLORS[i % 4].gamma_multiply(tw * alpha));
    }
}

// ---------- Papai Noel em pixel art (tema Natal) ----------
const SLEIGH: [&str; 8] = [
    ".........w......",
    "........rrr.....",
    "........sss.....",
    "....gg..www.....",
    "...gggg.rrrr....",
    "RRRRRRRRRRRRRRR.",
    ".RRRRRRRRRRRRRRy",
    "yyyyyyyyyyyyyyyy",
];

/// Rena virada para a direita; as 2 colunas da esquerda são as rédeas.
fn reindeer_rows(frame: usize, rudolph: bool) -> Vec<String> {
    let legs: [&str; 2] = if frame == 0 { [".bb...bb...", ".b.....b..."] } else { ["..b.b.b....", "..b.b.b...."] };
    let body = [
        ".......a.a.",
        ".......aaa.",
        if rudolph { "......bbbbN" } else { "......bbbbk" },
        ".bbbbbbbbb.",
        ".bbbbbbb...",
        ".bbbbbbb...",
        legs[0],
        legs[1],
    ];
    body.iter()
        .enumerate()
        .map(|(i, r)| format!("{}{}", if i == 3 { "yy" } else { ".." }, r))
        .collect()
}

fn sprite_color(ch: char) -> Option<Color32> {
    Some(match ch {
        'b' => Color32::from_rgb(156, 102, 62),
        'a' => Color32::from_rgb(226, 205, 160),
        'N' => Color32::from_rgb(255, 70, 70),
        'k' => Color32::from_rgb(60, 40, 30),
        'w' => Color32::from_rgb(250, 250, 250),
        'r' => Color32::from_rgb(222, 40, 48),
        's' => Color32::from_rgb(255, 205, 170),
        'R' => Color32::from_rgb(170, 28, 38),
        'y' => Color32::from_rgb(255, 206, 70),
        'g' => Color32::from_rgb(60, 170, 90),
        _ => return None,
    })
}

/// Desenha um sprite: `f` = direção da frente, `n` = direção do "para cima" (ambos eixos unitários).
/// `anchor` é o centro da base do sprite.
fn draw_sprite(mesh: &mut egui::Mesh, rows: &[String], anchor: Pos2, f: Vec2, n: Vec2, px: f32, ppp: f32, alpha: f32) {
    let snap = |v: f32| (v * ppp).round() / ppp;
    let cols = rows[0].chars().count() as f32;
    let anchor = pos2(snap(anchor.x), snap(anchor.y));
    for (cy, row) in rows.iter().enumerate() {
        for (cx, ch) in row.chars().enumerate() {
            let Some(col) = sprite_color(ch) else { continue };
            let fwd = (cx as f32 + 0.5 - cols / 2.0) * px;
            let up = (rows.len() as f32 - cy as f32 - 0.5) * px;
            let c = anchor + f * fwd + n * up;
            let min = pos2(snap(c.x - px / 2.0), snap(c.y - px / 2.0));
            // malha sem suavização: rect_filled "esmaece" retângulos de 1-2 px
            mesh.add_colored_rect(Rect::from_min_size(min, vec2(px, px)), col.gamma_multiply(alpha));
        }
    }
}

fn pixel_size(ppp: f32) -> f32 {
    (1.4 * ppp).round().max(1.0) / ppp
}

/// Horizontal: trenó + 3 renas (a da frente é o Rudolph) indo e voltando pela borda de baixo.
/// Saem por uma ponta, somem um instante e voltam pela outra, em sentido contrário.
fn santa_sleigh(p: &egui::Painter, pill: Rect, radius: f32, time: f64, ppp: f32, alpha: f32) {
    let px = pixel_size(ppp);
    let frame = ((time * 5.5) as i64 & 1) as usize;
    let units: [Vec<String>; 4] = [
        reindeer_rows(frame, true),
        reindeer_rows(frame, false),
        reindeer_rows(frame, false),
        SLEIGH.iter().map(|s| s.to_string()).collect(),
    ];
    let train_len: f32 = units.iter().map(|r| r[0].chars().count() as f32 * px).sum();

    // faixa por onde o comboio anda; as pontas ficam antes da curva do canto
    let inset = radius * 0.7;
    let lane = Rect::from_min_max(pos2(pill.left() + inset, pill.top()), pos2(pill.right() - inset, pill.bottom()));
    let speed = 34.0_f64;
    let dist = (lane.width() + train_len) as f64;
    let leg_t = dist / speed + 0.9; // percurso + pausa invisível
    let leg = (time / leg_t) as i64;
    let u = (time - leg as f64 * leg_t) * speed;
    if u > dist {
        return;
    }
    let u = u as f32;
    let right = leg % 2 == 0;
    let (head_x, fx) = if right { (lane.left() + u, 1.0) } else { (lane.right() - u, -1.0) };
    let (f, n) = (vec2(fx, 0.0), vec2(0.0, -1.0));
    let y = pill.bottom() - 3.0;

    let mut mesh = egui::Mesh::default();
    let mut behind = 0.0_f32;
    for rows in &units {
        let cols = rows[0].chars().count() as f32;
        let cx = head_x - fx * (behind + cols / 2.0) * px;
        behind += cols;
        draw_sprite(&mut mesh, rows, pos2(cx, y), f, n, px, ppp, alpha);
    }
    p.with_clip_rect(lane).add(Shape::mesh(mesh));
}

/// Vertical: só o Papai Noel, subindo por uma chaminé de tijolos na lateral da pílula.
fn santa_chimney(p: &egui::Painter, pill: Rect, radius: f32, time: f64, ppp: f32, alpha: f32) {
    let px = pixel_size(ppp);
    let snap = |v: f32| (v * ppp).round() / ppp;
    let frame = ((time * 4.0) as i64 & 1) as usize;
    let (a, b) = if frame == 0 { ("..kk.....", "......kk.") } else { (".....kk..", ".kk......") };
    let santa: Vec<String> = [
        "....w....", "...rrr...", "..wwwww..", "s..sss..s", "r.wwwww.r", ".rrrrrrr.", "..rkkkr..", "..rrrrr..", a, b,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    // a chaminé: faixa de tijolos na borda esquerda
    let w = 11.0 * px;
    let margin = radius * 0.55;
    let x0 = snap(pill.left() + 3.0);
    let lane = Rect::from_min_max(pos2(x0, pill.top() + margin), pos2(x0 + w, pill.bottom() - margin));
    let clip = p.with_clip_rect(lane);
    let mut mesh = egui::Mesh::default();
    mesh.add_colored_rect(lane, Color32::from_rgb(40, 38, 30).gamma_multiply(alpha * 0.5));
    let (bw, bh) = (5.0 * px, 2.0 * px);
    let mut row = 0;
    let mut y = lane.top();
    while y < lane.bottom() {
        let shift = if row % 2 == 0 { 0.0 } else { 3.0 * px };
        let mut x = lane.left() - shift;
        while x < lane.right() {
            let r = Rect::from_min_size(pos2(snap(x), snap(y)), vec2(bw, bh));
            mesh.add_colored_rect(r, Color32::from_rgb(110, 56, 46).gamma_multiply(alpha * 0.45));
            x += bw + px;
        }
        y += bh + px;
        row += 1;
    }

    // Noel sobe da boca da chaminé (embaixo) até sair pelo topo; recomeça após uma pausa
    let speed = 22.0_f64;
    let h = santa.len() as f32 * px;
    let dist = (lane.height() + h) as f64;
    let cycle = dist / speed + 0.8;
    let u = ((time % cycle) * speed).min(dist) as f32;
    let anchor = pos2(lane.center().x, lane.bottom() + h - u);
    draw_sprite(&mut mesh, &santa, anchor, vec2(1.0, 0.0), vec2(0.0, -1.0), px, ppp, alpha);
    clip.add(Shape::mesh(mesh));
}

/// Curva de mola: passa um pouco do alvo e assenta (ease-out-back).
fn spring(t: f32) -> f32 {
    const C1: f32 = 1.7;
    let u = t - 1.0;
    1.0 + (C1 + 1.0) * u * u * u + C1 * u * u
}

fn level_color(p: f32) -> Color32 {
    if p < 50.0 {
        Color32::from_rgb(48, 209, 88) // verde
    } else if p < 80.0 {
        AMBER
    } else {
        Color32::from_rgb(255, 69, 58) // vermelho
    }
}

// ---------- estado compartilhado com as threads ----------
#[derive(Clone, Copy, Default)]
struct AlertSettings {
    enabled: bool,
    warn: f32,
    crit: f32,
}

#[derive(Default)]
struct Shared {
    usage: Option<Usage>,
    error: Option<String>,
    updated: Option<Instant>,
    history: History,
    alerts: AlertSettings,
}

enum Ev {
    Menu(String),
    TrayClick,
    Hotkey,
}

struct Drag {
    last: Pos2,
    since: Instant,
}

struct IslandApp {
    shared: Arc<Mutex<Shared>>,
    refresh_tx: Sender<()>,
    memory: Arc<Mutex<memory::Report>>,
    memory_tx: Sender<()>,
    review: review::Review,
    cfg: Config,
    pal: Pal,
    pinned: bool,
    hidden: bool,
    autostart: bool,
    monitors: Vec<sys::MonitorArea>,
    activity: Arc<AtomicBool>,
    sessions: sessions::Shared,
    ev_rx: Receiver<Ev>,
    tray: Option<tray::Tray>,
    _hotkey: Option<GlobalHotKeyManager>,
    last_size: Vec2,
    last_pos: Option<Pos2>,
    drag: Option<Drag>,
    last_tooltip: String,
}

// ---------- consulta em segundo plano + alertas ----------
fn check_alert(last: &mut Option<u8>, name: &str, w: &Window, weekly: bool, al: AlertSettings) {
    let lvl = |p: f32| if p >= al.crit { 2u8 } else if p >= al.warn { 1 } else { 0 };
    let now = lvl(w.percent);
    match *last {
        None => *last = Some(now), // primeira leitura: só define a linha de base
        Some(prev) if now > prev => {
            *last = Some(now);
            if al.enabled {
                let body = if now == 2 {
                    format!("Quase no limite. {}", reset_text(w, weekly))
                } else {
                    reset_text(w, weekly)
                };
                sys::notify(&format!("Claude Code: {name} em {:.0}%", w.percent), &body);
            }
        }
        Some(prev) if now < prev => {
            // histerese de 3 pontos para não repetir o alerta oscilando no limiar
            let thr = if prev == 2 { al.crit } else { al.warn };
            if w.percent < thr - 3.0 {
                *last = Some(now);
            }
        }
        _ => {}
    }
}

fn spawn_worker(ctx: egui::Context, shared: Arc<Mutex<Shared>>, interval: Duration) -> Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    // mostra a última leitura salva enquanto a primeira consulta não volta
    if let Some(u) = usage::cached() {
        shared.lock().unwrap().usage = Some(u);
    }
    std::thread::spawn(move || {
        let mut limited_streak: u32 = 0;
        let mut levels: [Option<u8>; 2] = [None, None];
        loop {
            let result = usage::fetch();
            let mut wait = interval;
            {
                let mut s = shared.lock().unwrap();
                match result {
                    Ok(u) => {
                        limited_streak = 0;
                        s.history.push(Sample {
                            t: Utc::now().timestamp(),
                            p5: u.five_hour.as_ref().map_or(-1.0, |w| w.percent),
                            p7: u.seven_day.as_ref().map_or(-1.0, |w| w.percent),
                        });
                        let al = s.alerts;
                        if let Some(w) = &u.five_hour {
                            check_alert(&mut levels[0], "sessão de 5h", w, false, al);
                        }
                        if let Some(w) = &u.seven_day {
                            check_alert(&mut levels[1], "limite semanal", w, true, al);
                        }
                        s.usage = Some(u);
                        s.error = None;
                        s.updated = Some(Instant::now());
                    }
                    Err(e) => {
                        if e.rate_limited {
                            // espera o que o servidor pediu ou dobra a cada 429 (máx. 15 min)
                            limited_streak = (limited_streak + 1).min(6);
                            let backoff = interval * 2u32.pow(limited_streak);
                            wait = e
                                .retry_after
                                .unwrap_or(backoff)
                                .max(backoff)
                                .min(Duration::from_secs(900));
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
    } else if secs < 600 {
        format!("{m}m {:02}s", secs % 60) // contagem regressiva ao vivo
    } else {
        format!("{m}m")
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

fn projection_text(p: Projection, weekly: bool, now: i64) -> (String, Option<Color32>) {
    match p {
        Projection::Unknown => ("ritmo: coletando dados…".into(), None),
        Projection::Holds => ("no ritmo atual, dura até reiniciar".into(), None),
        Projection::Hits(t) => {
            let local = Local.timestamp_opt(t, 0).single();
            let when = match local {
                Some(l) if weekly || (t - now) > 12 * 3600 => format!("{} {}", weekday_pt(&l), l.format("%H:%M")),
                Some(l) => l.format("%H:%M").to_string(),
                None => "?".into(),
            };
            let col = if t - now < 3600 { Color32::from_rgb(255, 69, 58) } else { AMBER };
            (format!("no ritmo atual, esgota {when}"), Some(col))
        }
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

fn ring(p: &egui::Painter, c: Pos2, r: f32, pct: f32, col: Color32, track: Color32) {
    p.circle_stroke(c, r, Stroke::new(2.5, track));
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

fn bar(p: &egui::Painter, rect: Rect, pct: f32, col: Color32, track: Color32) {
    p.rect_filled(rect, CornerRadius::same(3), track);
    let w = rect.width() * (pct / 100.0).clamp(0.0, 1.0);
    if w > 0.5 {
        let fill = Rect::from_min_size(rect.min, vec2(w.max(6.0), rect.height()));
        p.rect_filled(fill, CornerRadius::same(3), col);
    }
}

/// Mini-gráfico do histórico (últimas horas/dias).
fn sparkline(p: &egui::Painter, rect: Rect, pts: &[(i64, f32)], t0: i64, t1: i64, col: Color32, track: Color32) {
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, track));
    if pts.len() < 2 {
        return;
    }
    let span = (t1 - t0).max(1) as f32;
    let poly: Vec<Pos2> = pts
        .iter()
        .map(|(t, v)| {
            pos2(
                rect.left() + rect.width() * ((*t - t0) as f32 / span).clamp(0.0, 1.0),
                rect.bottom() - rect.height() * (v / 100.0).clamp(0.0, 1.0),
            )
        })
        .collect();
    p.add(Shape::line(poly, Stroke::new(1.4, col)));
}

/// Mini-esquema de tela mostrando onde a ilha fica.
fn dock_icon(p: &egui::Painter, rect: Rect, dock: Dock, active: bool, hovered: bool, a: f32, pal: Pal) {
    let frame = if active { pal.accent } else if hovered { pal.text } else { pal.dim };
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
        Dock::Free => Rect::from_center_size(pos2(m.center().x + 1.0, m.center().y + 1.0), vec2(w, h)),
    };
    p.rect_filled(r, CornerRadius::same(1), frame.gamma_multiply(a));
}

fn monitor_rect(m: &sys::MonitorArea, ppp: f32) -> Rect {
    m.to_rect(ppp)
}

// ---------- posicionamento ----------
impl IslandApp {
    /// Área útil do monitor escolhido, em pontos.
    fn area(&self, ctx: &egui::Context) -> Option<Rect> {
        let ppp = ctx.pixels_per_point();
        if let Some(m) = self.monitors.get(self.cfg.monitor).or(self.monitors.first()) {
            return Some(monitor_rect(m, ppp));
        }
        ctx.input(|i| i.viewport().monitor_size).map(|m| Rect::from_min_size(Pos2::ZERO, m))
    }

    fn target_pos(&self, area: Rect, size: Vec2, margin: f32) -> Pos2 {
        let left = area.left() + margin;
        let right = area.right() - size.x - margin;
        let top = area.top() + margin;
        let mid_x = area.center().x - size.x / 2.0;
        let mid_y = area.center().y - size.y / 2.0;
        let p = match self.cfg.position {
            Dock::TopLeft => pos2(left, top),
            Dock::TopCenter => pos2(mid_x, top),
            Dock::TopRight => pos2(right, top),
            Dock::SideLeft => pos2(left, mid_y),
            Dock::SideRight => pos2(right, mid_y),
            Dock::Free => {
                let f = self.cfg.free.unwrap_or(FreePos { right: false, x: MARGIN, y: MARGIN });
                let x = if f.right { area.right() - f.x - size.x } else { area.left() + f.x };
                let y = area.top() + f.y;
                pos2(
                    x.clamp(area.left(), (area.right() - size.x).max(area.left())),
                    y.clamp(area.top(), (area.bottom() - size.y).max(area.top())),
                )
            }
        };
        pos2(p.x.round(), p.y.round())
    }

    fn place_window(&mut self, ctx: &egui::Context, size: Vec2, margin: f32) {
        if (size - self.last_size).length() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            self.last_size = size;
        }
        if self.drag.is_some() {
            return; // o sistema está movendo a janela
        }
        if let Some(area) = self.area(ctx) {
            let pos = self.target_pos(area, size, margin);
            if self.last_pos.is_none_or(|p| (p - pos).length() > 0.5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                self.last_pos = Some(pos);
            }
        }
    }

    fn free_from_rect(&self, area: Rect, outer: Rect) -> FreePos {
        let right = outer.center().x > area.center().x;
        let mut x = if right { area.right() - outer.right() } else { outer.left() - area.left() };
        let mut y = outer.top() - area.top();
        if x < MARGIN + SNAP {
            x = MARGIN;
        }
        if y < MARGIN + SNAP {
            y = MARGIN;
        }
        FreePos { right, x, y }
    }

    /// Fim do arrasto: encaixa nos cantos/centro/laterais ou guarda posição livre.
    fn finish_drag(&mut self, ctx: &egui::Context, outer: Rect) {
        let c = outer.center();
        let ppp = ctx.pixels_per_point();
        if let Some(i) = self.monitors.iter().position(|m| monitor_rect(m, ppp).contains(c)) {
            self.cfg.monitor = i;
        }
        let Some(area) = self.area(ctx) else { return };
        let near_l = outer.left() - area.left() < MARGIN + SNAP;
        let near_r = area.right() - outer.right() < MARGIN + SNAP;
        let near_t = outer.top() - area.top() < MARGIN + SNAP;
        let mid_x = (c.x - area.center().x).abs() < SNAP;
        let mid_y = (c.y - area.center().y).abs() < SNAP;
        let preset = if near_t && mid_x {
            Some(Dock::TopCenter)
        } else if near_t && near_l {
            Some(Dock::TopLeft)
        } else if near_t && near_r {
            Some(Dock::TopRight)
        } else if mid_y && near_l {
            Some(Dock::SideLeft)
        } else if mid_y && near_r {
            Some(Dock::SideRight)
        } else {
            None
        };
        match preset {
            Some(d) => self.cfg.position = d,
            None => {
                self.cfg.free = Some(self.free_from_rect(area, outer));
                self.cfg.position = Dock::Free;
            }
        }
        self.last_pos = None; // reposiciona já com o encaixe
        self.cfg.save();
        self.sync_tray();
    }

    fn update_drag(&mut self, ctx: &egui::Context) {
        let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else { return };
        let cur = outer.min;
        let mut finished = false;
        if let Some(d) = &mut self.drag {
            if (d.last - cur).length() > 0.5 {
                d.last = cur;
                d.since = Instant::now();
            } else if d.since.elapsed() > Duration::from_millis(900) {
                finished = true;
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if finished {
            self.drag = None;
            self.finish_drag(ctx, outer);
        }
    }

    // ---------- bandeja / atalho / config ----------
    fn sync_tray(&mut self) {
        self.pal = palette(self.cfg.theme, self.cfg.accent);
        if let Some(t) = &self.tray {
            t.sync(&self.cfg, self.autostart, self.hidden);
        }
        let mut s = self.shared.lock().unwrap();
        s.alerts = AlertSettings {
            enabled: self.cfg.notifications,
            warn: self.cfg.warn_at,
            crit: self.cfg.critical_at,
        };
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                Ev::Hotkey | Ev::TrayClick => {
                    self.hidden = false;
                    self.pinned = !self.pinned;
                    self.sync_tray();
                }
                Ev::Menu(id) => self.on_menu(&id, ctx),
            }
        }
    }

    fn on_menu(&mut self, id: &str, ctx: &egui::Context) {
        let (kind, val) = id.split_once(':').unwrap_or((id, ""));
        let mut save = true;
        match kind {
            "toggle" => {
                self.hidden = false;
                self.pinned = !self.pinned;
                save = false;
            }
            "hide" => {
                self.hidden = !self.hidden;
                save = false;
            }
            "refresh" => {
                let _ = self.refresh_tx.send(());
                save = false;
            }
            "memscan" => {
                let _ = self.memory_tx.send(());
                save = false;
            }
            "review" => {
                self.review.open = true;
                save = false;
            }
            "lessons" => {
                if let Some(p) = memory::proposals_path().filter(|p| p.exists()) {
                    sys::open_path(&p);
                } else {
                    sys::notify("Claude Island", "Nenhuma lição proposta por enquanto.");
                }
                save = false;
            }
            "memaudit" => self.cfg.memory_audit = !self.cfg.memory_audit,
            "dock" => {
                if let Some(d) = Dock::from_key(val) {
                    if d == Dock::Free && self.cfg.free.is_none() {
                        if let (Some(area), Some(outer)) = (self.area(ctx), ctx.input(|i| i.viewport().outer_rect)) {
                            self.cfg.free = Some(self.free_from_rect(area, outer));
                        } else {
                            self.cfg.free = Some(FreePos { right: false, x: MARGIN, y: 100.0 });
                        }
                    }
                    self.cfg.position = d;
                    self.last_pos = None;
                }
            }
            "monitor" => {
                if let Ok(i) = val.parse::<usize>() {
                    self.cfg.monitor = i;
                    self.last_pos = None;
                }
            }
            "theme" => {
                if let Some(t) = Theme::from_key(val) {
                    self.cfg.theme = t;
                }
            }
            "accent" => {
                if let Some(a) = Accent::ALL.into_iter().find(|a| a.key() == val) {
                    self.cfg.accent = a;
                }
            }
            "autohide" => self.cfg.auto_hide = !self.cfg.auto_hide,
            "notify" => self.cfg.notifications = !self.cfg.notifications,
            "autostart" => {
                self.autostart = !self.autostart;
                sys::set_autostart(self.autostart);
                save = false;
            }
            "quit" => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                save = false;
            }
            _ => save = false,
        }
        if save {
            self.cfg.save();
        }
        self.sync_tray();
    }
}

impl eframe::App for IslandApp {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0] // fundo totalmente transparente
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_events(&ctx);
        if self.review.open {
            let rep = self.memory.lock().unwrap().clone();
            self.review.show(&ctx, &rep, &self.memory_tx);
        }
        self.update_drag(&ctx);

        let pal = self.pal;
        let dock = self.cfg.position;
        let vertical = dock.is_vertical();
        let (warn, crit) = (self.cfg.warn_at, self.cfg.critical_at);
        let now = Utc::now().timestamp();
        let active = self.activity.load(Ordering::Relaxed);

        // ----- dados -----
        let (usage, error, updated) = {
            let s = self.shared.lock().unwrap();
            (s.usage.clone(), s.error.clone(), s.updated)
        };
        let mem = if self.cfg.memory_audit { Some(self.memory.lock().unwrap().clone()) } else { None };
        let mem_errors = mem.as_ref().map_or(0, |r| r.errors());
        let mem_issues = mem.as_ref().map_or(0, |r| r.issues.len());
        let five = usage.as_ref().and_then(|u| u.five_hour.clone());
        let week = usage.as_ref().and_then(|u| u.seven_day.clone());
        let raw5 = five.as_ref().map_or(0.0, |w| w.percent);
        let raw7 = week.as_ref().map_or(0.0, |w| w.percent);
        let worst = raw5.max(raw7);
        let lvl: u8 = if worst >= crit { 2 } else if worst >= warn { 1 } else { 0 };

        // ----- estado de expansão -----
        // O ponteiro também é lido direto do sistema: a faixa fina (modo ocioso)
        // não recebe eventos de mouse de forma confiável.
        let ppp = ctx.pixels_per_point();
        let over_window = ctx.input(|i| i.viewport().outer_rect).zip(sys::cursor_pos(ppp)).is_some_and(|(r, (cx, cy))| {
            r.expand2(vec2(1.0, 3.0)).contains(pos2(cx, cy))
        });
        let hovered = !self.hidden && (ctx.input(|i| i.pointer.hover_pos().is_some()) || over_window);
        let t = ctx.animate_bool_with_time(Id::unique("expand"), hovered || self.pinned, ANIM_SECS);
        // expande com mola (passa um pouco do tamanho e assenta); recolhe suave, sem ricochete
        let ease = if hovered || self.pinned { spring(t) } else { 1.0 - (1.0 - t).powi(3) };
        let ease_c = ease.min(1.0);
        // entrada em cascata: cada bloco do conteúdo aparece (e desliza) um pouco depois do anterior
        let stage = |i: f32| ((ease_c - (0.28 + i * 0.1)) / 0.3).clamp(0.0, 1.0);
        let want_mini = self.cfg.auto_hide && !hovered && !self.pinned && lvl == 0 && !self.hidden;
        let m = ctx.animate_bool_with_time(Id::unique("mini"), want_mini, 0.25);

        let compact = if vertical { COMPACT_V } else { COMPACT };
        let mini = if vertical { MINI_V } else { MINI_H };
        let base = compact + (mini - compact) * m;
        let ctx_sessions = self.sessions.lock().unwrap().clone();
        let mut expanded = EXPANDED;
        if !ctx_sessions.is_empty() {
            expanded.y += CTX_HEADER_H + CTX_ROW_H * ctx_sessions.len() as f32;
        }
        let mut size = base + (expanded - base) * ease;
        if self.hidden {
            size = vec2(1.0, 1.0);
        }
        self.place_window(&ctx, size, MARGIN * (1.0 - m));

        if self.hidden {
            return; // ilha oculta: só a bandeja/atalho trazem de volta
        }

        // tooltip da bandeja
        if let Some(tr) = &self.tray {
            let mut tip = if usage.is_some() {
                format!("Claude Island\n5h {raw5:.0}% · 7d {raw7:.0}%")
            } else {
                "Claude Island".to_string()
            };
            if mem_issues > 0 {
                tip.push_str(&format!("\nMemória: {mem_issues} problema(s)"));
            }
            let recurrent = mem.as_ref().map_or(0, |r| r.recurrent_lessons());
            if recurrent > 0 {
                tip.push_str(&format!("\n{recurrent} lição(ões) recorrente(s)"));
            }
            if tip != self.last_tooltip {
                tr.set_tooltip(&tip);
                self.last_tooltip = tip;
            }
        }

        let p5 = ctx.animate_value_with_time(Id::unique("p5"), raw5, 0.6);
        let p7 = ctx.animate_value_with_time(Id::unique("p7"), raw7, 0.6);

        // histórico + projeção só quando o conteúdo expandido está visível
        let a = stage(0.0);
        let mut series5 = Vec::new();
        let mut series7 = Vec::new();
        let (mut proj5, mut proj7) = (Projection::Unknown, Projection::Unknown);
        if a > 0.0 {
            let s = self.shared.lock().unwrap();
            series5 = s.history.series(Which::Five, now - 5 * 3600, 80);
            series7 = s.history.series(Which::Week, now - 7 * 86400, 80);
            let full5 = s.history.series(Which::Five, now - 3600, 400);
            let full7 = s.history.series(Which::Week, now - 12 * 3600, 800);
            proj5 = history::project(&full5, now, five.as_ref().and_then(|w| w.resets_at).map(|d| d.timestamp()), 45 * 60);
            proj7 = history::project(&full7, now, week.as_ref().and_then(|w| w.resets_at).map(|d| d.timestamp()), 12 * 3600);
        }

        // ----- pílula -----
        let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
        let painter = ui.painter_at(rect);
        let base_r = base.x.min(base.y) / 2.0;
        let radius = (base_r + (26.0 - base_r) * ease_c) as u8;
        // 1px de folga: evita franjas claras do antialiasing na borda da janela transparente
        let pill_rect = rect.shrink(1.0);
        painter.rect_filled(pill_rect, CornerRadius::same(radius), pal.bg);

        let natal = self.cfg.theme == Theme::Natal;
        if natal && m < 0.99 {
            xmas_lights(&painter, pill_rect, radius as f32, ctx.input(|i| i.time) as f32, 1.0 - m);
        }
        // trenó e renas só quando há altura suficiente (some na faixa fina)
        if natal && m < 0.5 {
            let (t, r, a) = (ctx.input(|i| i.time), radius as f32, 1.0 - m * 2.0);
            if pill_rect.width() < pill_rect.height() * 0.6 {
                santa_chimney(&painter, pill_rect, r, t, ppp, a);
            } else {
                santa_sleigh(&painter, pill_rect, r, t, ppp, a);
            }
        }

        // modo ocioso: a faixa fina leva a cor do pior limite
        if m > 0.01 {
            painter.rect_filled(pill_rect, CornerRadius::same(radius), level_color(worst).gamma_multiply(m));
        }
        // alerta: borda âmbar (>= warn) ou vermelha pulsante (>= crit)
        if lvl >= 1 {
            let pulse = if lvl >= 2 { 0.55 + 0.4 * (ctx.input(|i| i.time) as f32 * 3.5).sin() } else { 0.7 };
            painter.rect_stroke(
                pill_rect.shrink(0.75),
                CornerRadius::same(radius),
                Stroke::new(1.6, level_color(worst).gamma_multiply(pulse * (1.0 - m))),
                egui::StrokeKind::Inside,
            );
        }

        let pill = ui.interact(rect, Id::unique("pill"), Sense::click_and_drag());
        if pill.clicked() {
            self.pinned = !self.pinned;
        }
        if pill.secondary_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if pill.drag_started() && self.drag.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            self.drag = Some(Drag {
                last: ctx.input(|i| i.viewport().outer_rect).map_or(Pos2::ZERO, |r| r.min),
                since: Instant::now(),
            });
        }

        let small = FontId::proportional(11.5);
        let body = FontId::proportional(13.0);
        let big = FontId::proportional(20.0);
        let time = ctx.input(|i| i.time) as f32;
        let dot_alpha = 0.55 + 0.45 * (time * 4.0).sin().abs();
        let green = Color32::from_rgb(48, 209, 88);

        // ----- conteúdo compacto -----
        let a_compact = (1.0 - ease * 2.5).clamp(0.0, 1.0) * (1.0 - m * 3.0).clamp(0.0, 1.0);
        if a_compact > 0.0 {
            let cy = rect.center().y;
            if vertical {
                let cx = rect.center().x;
                spark(&painter, pos2(cx, 18.0), 6.0, pal.accent.gamma_multiply(a_compact));
                if active {
                    painter.circle_filled(pos2(cx + 12.0, 10.0), 2.5, green.gamma_multiply(a_compact * dot_alpha));
                }
                if mem_issues > 0 {
                    painter.circle_filled(pos2(cx - 12.0, 10.0), 2.5, mem_color(mem_errors).gamma_multiply(a_compact));
                }
                if five.is_none() && week.is_none() {
                    let msg = if error.is_some() { "⚠" } else { "…" };
                    painter.text(pos2(cx, cy), Align2::CENTER_CENTER, msg, body.clone(), pal.dim.gamma_multiply(a_compact));
                } else {
                    for (y0, label, pct) in [(40.0, "5h", p5), (94.0, "7d", p7)] {
                        let col = level_color(pct);
                        painter.text(pos2(cx, y0), Align2::CENTER_CENTER, label, small.clone(), pal.dim.gamma_multiply(a_compact));
                        ring(&painter, pos2(cx, y0 + 16.0), 7.0, pct, col.gamma_multiply(a_compact), pal.track);
                        painter.text(
                            pos2(cx, y0 + 34.0),
                            Align2::CENTER_CENTER,
                            format!("{:.0}%", pct),
                            body.clone(),
                            pal.text.gamma_multiply(a_compact),
                        );
                    }
                    if error.is_some() {
                        painter.circle_filled(pos2(cx, rect.bottom() - 10.0), 2.5, AMBER.gamma_multiply(a_compact));
                    }
                }
            } else {
                spark(&painter, pos2(20.0, cy), 6.0, pal.accent.gamma_multiply(a_compact));
                if active {
                    painter.circle_filled(pos2(33.0, cy - 7.0), 2.5, green.gamma_multiply(a_compact * dot_alpha));
                }
                if mem_issues > 0 {
                    painter.circle_filled(pos2(33.0, cy + 7.0), 2.5, mem_color(mem_errors).gamma_multiply(a_compact));
                }

                if five.is_none() && week.is_none() {
                    let msg = if error.is_some() { "⚠ sem dados" } else { "carregando…" };
                    painter.text(
                        pos2(rect.right() - 18.0, cy),
                        Align2::RIGHT_CENTER,
                        msg,
                        body.clone(),
                        pal.dim.gamma_multiply(a_compact),
                    );
                } else {
                    for (x, label, pct) in [(118.0, "5h", p5), (196.0, "7d", p7)] {
                        let col = level_color(pct);
                        ring(&painter, pos2(x - 32.0, cy), 7.0, pct, col.gamma_multiply(a_compact), pal.track);
                        painter.text(pos2(x - 20.0, cy), Align2::LEFT_CENTER, label, small.clone(), pal.dim.gamma_multiply(a_compact));
                        painter.text(
                            pos2(x + 30.0, cy),
                            Align2::RIGHT_CENTER,
                            format!("{:.0}%", pct),
                            body.clone(),
                            pal.text.gamma_multiply(a_compact),
                        );
                    }
                    if error.is_some() {
                        // ponto âmbar = dados antigos, última consulta falhou
                        painter.circle_filled(pos2(rect.right() - 14.0, cy), 3.0, AMBER.gamma_multiply(a_compact));
                    }
                }
            }
        }

        // ----- conteúdo expandido -----
        let mut soonest_reset = i64::MAX;
        if a > 0.0 {
            let l = rect.left() + 22.0;
            let r = rect.right() - 22.0;
            let slide = |a: f32| 8.0 * (1.0 - a) * (1.0 - a);
            let mut y = 24.0 + slide(a);

            spark(&painter, pos2(l + 6.0, y), 6.0, pal.accent.gamma_multiply(a));
            painter.text(pos2(l + 20.0, y), Align2::LEFT_CENTER, "Claude Code", FontId::proportional(14.0), pal.text.gamma_multiply(a));
            if active {
                painter.circle_filled(pos2(l + 108.0, y), 3.0, green.gamma_multiply(a * dot_alpha));
                painter.text(pos2(l + 116.0, y), Align2::LEFT_CENTER, "em uso", small.clone(), green.gamma_multiply(a * 0.9));
            }
            let status = match (&error, updated) {
                (Some(e), _) => e.clone(),
                (None, Some(t)) => {
                    let s = t.elapsed().as_secs();
                    if s < 60 { "atualizado agora".into() } else { format!("atualizado há {}min", s / 60) }
                }
                _ => "carregando…".into(),
            };
            let status_col = if error.is_some() { AMBER } else { pal.dim };
            painter.text(pos2(r, y), Align2::RIGHT_CENTER, status, small.clone(), status_col.gamma_multiply(a));
            y += 24.0 - slide(a);

            for (idx, (title, win, pct, weekly, series, proj, span)) in [
                ("Sessão · 5 horas", &five, p5, false, &series5, proj5, 5 * 3600),
                ("Semana · 7 dias", &week, p7, true, &series7, proj7, 7 * 86400),
            ]
            .into_iter()
            .enumerate()
            {
                let a = stage(1.0 + idx as f32);
                let dy = slide(a);
                y += dy;
                let col = level_color(pct);
                painter.text(pos2(l, y + 9.0), Align2::LEFT_CENTER, title, body.clone(), pal.text.gamma_multiply(a));
                painter.text(
                    pos2(r, y + 9.0),
                    Align2::RIGHT_CENTER,
                    if win.is_some() { format!("{:.0}%", pct) } else { "—".into() },
                    big.clone(),
                    col.gamma_multiply(a),
                );
                y += 24.0;
                bar(&painter, Rect::from_min_max(pos2(l, y), pos2(r, y + 6.0)), pct, col.gamma_multiply(a), pal.track.gamma_multiply(a));
                y += 16.0;

                // reinício (destacado na reta final) + gráfico do histórico
                let secs_left = win.as_ref().and_then(|w| w.resets_at).map(|t| (t - Utc::now()).num_seconds());
                if let Some(s) = secs_left {
                    soonest_reset = soonest_reset.min(s);
                }
                let rt_col = if secs_left.is_some_and(|s| s > 0 && s < 600) { pal.accent } else { pal.dim };
                let rt = win.as_ref().map_or("—".into(), |w| reset_text(w, weekly));
                painter.text(pos2(l, y), Align2::LEFT_CENTER, rt, small.clone(), rt_col.gamma_multiply(a));
                sparkline(
                    &painter,
                    Rect::from_min_max(pos2(r - 84.0, y - 8.0), pos2(r, y + 8.0)),
                    series,
                    now - span,
                    now,
                    col.gamma_multiply(a * 0.9),
                    pal.track.gamma_multiply(a),
                );
                y += 15.0;

                // projeção de consumo
                let (txt, pc) = projection_text(proj, weekly, now);
                painter.text(pos2(l, y), Align2::LEFT_CENTER, txt, small.clone(), pc.unwrap_or(pal.dim).gamma_multiply(a * 0.9));
                y += 19.0 - dy;
            }

            // limites por modelo (se o plano tiver) + contexto: 4º bloco da cascata
            let a = stage(3.0);
            y += slide(a);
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
                    pal.dim.gamma_multiply(a),
                );
            }

            // memória do Claude: resumo da auditoria
            if let Some(rep) = &mem {
                let (txt, col) = if !rep.scanned {
                    ("Memória · verificando…".to_string(), pal.dim)
                } else if rep.issues.is_empty() {
                    (format!("Memória · {} itens · tudo certo", rep.memories), pal.dim)
                } else {
                    let top = rep.top().map(|i| i.summary()).unwrap_or_default();
                    (format!("Memória · {} problema(s) · {top}", rep.issues.len()), mem_color(mem_errors))
                };
                let my = rect.bottom() - 44.0;
                let galley = painter.layout(txt, small.clone(), col.gamma_multiply(a), r - l);
                painter.galley(pos2(l, my - 7.0), galley, col);
            }

            // lição de erro mais relevante (reincidente primeiro)
            if let Some(les) = mem.as_ref().and_then(|r| r.lessons.first()) {
                let tag = if les.recurrent() { format!("×{} em {} sessões", les.count, les.sessions) } else { les.kind.label().to_string() };
                let txt = format!("Lição · {tag} · {}", les.excerpt);
                let col = if les.recurrent() { AMBER } else { pal.dim };
                let ly = rect.bottom() - 62.0;
                let galley = painter.layout(txt, small.clone(), col.gamma_multiply(a), r - l);
                painter.galley(pos2(l, ly - 7.0), galley, col);
            }

            // clicar no resumo de memória/lição abre a revisão
            if self.cfg.memory_audit {
                let hit = Rect::from_min_max(pos2(l, rect.bottom() - 70.0), pos2(r, rect.bottom() - 37.0));
                if ui.interact(hit, Id::unique("review_open"), Sense::click()).clicked() {
                    self.review.open = true;
                }
            }

            // janela de contexto de cada sessão aberta
            if !ctx_sessions.is_empty() {
                let top = y + if extras.is_empty() { 0.0 } else { 22.0 };
                painter.text(pos2(l, top), Align2::LEFT_CENTER, "Contexto · sessões abertas", small.clone(), pal.dim.gamma_multiply(a));
                let mut ry = top + CTX_HEADER_H - 4.0;
                for s in &ctx_sessions {
                    let pct = s.percent();
                    let col = level_color(pct);
                    let mut name = s.name.clone();
                    if name.chars().count() > 15 {
                        name = name.chars().take(14).collect::<String>() + "…";
                    }
                    if s.active {
                        painter.circle_filled(pos2(l + 3.0, ry), 2.5, green.gamma_multiply(a * dot_alpha));
                    }
                    painter.text(pos2(l + 11.0, ry), Align2::LEFT_CENTER, name, small.clone(), pal.text.gamma_multiply(a));
                    painter.text(
                        pos2(r, ry),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}% · {}", pct, sessions::fmt_tokens(s.used)),
                        small.clone(),
                        col.gamma_multiply(a),
                    );
                    bar(
                        &painter,
                        Rect::from_min_max(pos2(l + 118.0, ry - 2.5), pos2(r - 86.0, ry + 2.5)),
                        pct,
                        col.gamma_multiply(a),
                        pal.track.gamma_multiply(a),
                    );
                    ry += CTX_ROW_H;
                }
            }

            // separador + rodapé: seletor de posição e ações
            let a = stage(4.0);
            let fy = rect.bottom() - 20.0 + slide(a);
            painter.line_segment(
                [pos2(l, fy - 16.0), pos2(r, fy - 16.0)],
                Stroke::new(1.0, pal.border.gamma_multiply(a * 0.7)),
            );

            let mut hovered_dock = None;
            let mut ix = l;
            for d in Dock::PRESETS {
                let ir = Rect::from_min_size(pos2(ix, fy - 7.0), vec2(20.0, 14.0));
                let resp = ui.interact(ir.expand(3.0), Id::unique(("dock", d.key())), Sense::click());
                if resp.hovered() {
                    hovered_dock = Some(d);
                }
                dock_icon(&painter, ir, d, d == self.cfg.position, resp.hovered(), a, pal);
                if resp.clicked() && d != self.cfg.position {
                    self.cfg.position = d;
                    self.last_pos = None;
                    self.cfg.save();
                    self.sync_tray();
                }
                ix += 26.0;
            }
            painter.text(
                pos2(ix + 4.0, fy),
                Align2::LEFT_CENTER,
                hovered_dock.unwrap_or(self.cfg.position).label(),
                small.clone(),
                pal.dim.gamma_multiply(a),
            );

            let mut x = r;
            for (label, id) in [("sair", "quit"), ("atualizar", "refresh")] {
                let galley = painter.layout_no_wrap(label.into(), small.clone(), pal.dim);
                let br = Rect::from_min_size(pos2(x - galley.size().x, fy - 8.0), vec2(galley.size().x, 16.0));
                let resp = ui.interact(br.expand(3.0), Id::unique(id), Sense::click());
                let c = if resp.hovered() { pal.text } else { pal.dim };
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

        // ----- quando redesenhar -----
        if natal && m < 0.99 {
            ctx.request_repaint_after(Duration::from_millis(50)); // luzinhas piscando + trenó andando
        }
        let animating = (t > 0.0 && t < 1.0) || (m > 0.0 && m < 1.0);
        if animating || lvl >= 2 {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if active || want_mini {
            // 'want_mini': sem eventos de mouse na faixa fina, então consulta o cursor
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if a > 0.0 && soonest_reset < 600 {
            ctx.request_repaint_after(Duration::from_secs(1)); // contagem regressiva ao vivo
        } else {
            // mantém contagens regressivas em dia
            ctx.request_repaint_after(Duration::from_secs(20));
        }
    }
}

// ---------- inicialização ----------
fn setup_hotkey(hotkey: &str, tx: Sender<Ev>, ctx: egui::Context) -> (Option<GlobalHotKeyManager>, bool) {
    let Ok(hk) = hotkey.parse::<HotKey>() else { return (None, false) };
    let Ok(manager) = GlobalHotKeyManager::new() else { return (None, false) };
    let id = hk.id();
    if manager.register(hk).is_err() {
        return (Some(manager), false); // atalho já usado por outro programa
    }
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.id == id && e.state == HotKeyState::Pressed {
            let _ = tx.send(Ev::Hotkey);
            ctx.request_repaint();
        }
    }));
    (Some(manager), true)
}

fn main() -> eframe::Result {
    let cfg = Config::load();
    let first_size = if cfg.position.is_vertical() { COMPACT_V } else { COMPACT };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Claude Island")
            .with_inner_size(first_size)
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
            sys::configure_window(cc);
            let ctx = cc.egui_ctx.clone();

            let shared = Arc::new(Mutex::new(Shared {
                history: History::load(Utc::now().timestamp()),
                alerts: AlertSettings { enabled: cfg.notifications, warn: cfg.warn_at, crit: cfg.critical_at },
                ..Default::default()
            }));
            let refresh_tx = spawn_worker(ctx.clone(), shared.clone(), Duration::from_secs(cfg.interval));
            let activity = activity::spawn(ctx.clone());
            let notify_on = cfg.notifications && cfg.memory_audit;
            let (memory, memory_tx) = memory::spawn(ctx.clone(), move |errors| {
                if notify_on {
                    sys::notify("Claude Island: memória", &format!("{errors} problema(s) grave(s) nas memórias do Claude"));
                }
            });
            let sessions = sessions::spawn(ctx.clone());

            // eventos da bandeja e do atalho global chegam por um único canal
            let (ev_tx, ev_rx) = mpsc::channel::<Ev>();
            {
                let (tx, ctx) = (ev_tx.clone(), ctx.clone());
                MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                    let _ = tx.send(Ev::Menu(e.id.0.clone()));
                    ctx.request_repaint();
                })));
            }
            {
                let (tx, ctx) = (ev_tx.clone(), ctx.clone());
                TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        let _ = tx.send(Ev::TrayClick);
                        ctx.request_repaint();
                    }
                }));
            }
            let (hotkey, hotkey_ok) = setup_hotkey(&cfg.hotkey, ev_tx, ctx.clone());

            let monitors = sys::monitors();
            let autostart = sys::autostart_enabled();
            let tray = tray::Tray::new(&cfg, monitors.len(), autostart, hotkey_ok);

            Ok(Box::new(IslandApp {
                shared,
                refresh_tx,
                memory,
                memory_tx,
                review: review::Review::default(),
                pal: palette(cfg.theme, cfg.accent),
                cfg,
                pinned: false,
                hidden: false,
                autostart,
                monitors,
                activity,
                sessions,
                ev_rx,
                tray,
                _hotkey: hotkey,
                last_size: first_size,
                last_pos: None,
                drag: None,
                last_tooltip: String::new(),
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::spring;

    #[test]
    fn spring_overshoots_then_settles() {
        assert!(spring(0.0).abs() < 1e-6);
        assert!((spring(1.0) - 1.0).abs() < 1e-6);
        let peak = (0..=100).map(|i| spring(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(peak > 1.03 && peak < 1.15, "pico {peak}");
    }
}
