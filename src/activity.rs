//! Detecta se o Claude Code está em uso agora: alguma conversa
//! (`projects/*/*.jsonl`) foi escrita nos últimos segundos.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

const ACTIVE_WINDOW: Duration = Duration::from_secs(60);

fn projects_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("projects"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

fn newest_write() -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    for proj in std::fs::read_dir(projects_dir()?).ok()?.flatten() {
        let Ok(files) = std::fs::read_dir(proj.path()) else { continue };
        for f in files.flatten() {
            if f.path().extension().is_some_and(|e| e == "jsonl") {
                if let Ok(m) = f.metadata().and_then(|m| m.modified()) {
                    if newest.is_none_or(|n| m > n) {
                        newest = Some(m);
                    }
                }
            }
        }
    }
    newest
}

pub fn spawn(ctx: eframe::egui::Context) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let out = flag.clone();
    std::thread::spawn(move || loop {
        let active = newest_write()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age < ACTIVE_WINDOW);
        if out.swap(active, Ordering::Relaxed) != active {
            ctx.request_repaint();
        }
        std::thread::sleep(Duration::from_secs(4));
    });
    flag
}
