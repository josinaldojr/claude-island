//! Ícone na bandeja do sistema com o menu de configurações.

use crate::config::{Accent, Config, Dock, Theme};
use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub struct Tray {
    icon: TrayIcon,
    checks: Vec<(String, CheckMenuItem)>,
}

/// Ícone 32x32: círculo escuro com a faísca na cor de destaque.
fn make_icon(accent: [u8; 3]) -> Option<Icon> {
    const N: u32 = 32;
    let c = (N as f32 - 1.0) / 2.0;
    let mut px = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let mut rgba = [0u8; 4];
            if d <= 15.5 {
                rgba = [18, 18, 20, 255];
            }
            if d <= 11.5 {
                for i in 0..3 {
                    let a = i as f32 * std::f32::consts::PI / 3.0;
                    let (ux, uy) = (a.cos(), a.sin());
                    let dist = (dx * uy - dy * ux).abs();
                    if dist <= 1.7 {
                        rgba = [accent[0], accent[1], accent[2], 255];
                    }
                }
            }
            let o = ((y * N + x) * 4) as usize;
            px[o..o + 4].copy_from_slice(&rgba);
        }
    }
    Icon::from_rgba(px, N, N).ok()
}

fn checked(id: &str, cfg: &Config, autostart: bool, hidden: bool) -> Option<bool> {
    let (kind, val) = id.split_once(':').unwrap_or((id, ""));
    Some(match kind {
        "dock" => cfg.position.key() == val,
        "monitor" => val.parse::<usize>().ok()? == cfg.monitor,
        "theme" => (cfg.theme == Theme::Dark) == (val == "dark"),
        "accent" => cfg.accent.key() == val,
        "autohide" => cfg.auto_hide,
        "notify" => cfg.notifications,
        "memaudit" => cfg.memory_audit,
        "autostart" => autostart,
        "hide" => hidden,
        _ => return None,
    })
}

impl Tray {
    pub fn new(cfg: &Config, monitor_count: usize, autostart: bool, hotkey_ok: bool) -> Option<Tray> {
        let mut checks: Vec<(String, CheckMenuItem)> = Vec::new();
        let mut check = |id: String, text: &str| -> CheckMenuItem {
            let item = CheckMenuItem::with_id(id.clone(), text, true, false, None);
            checks.push((id, item.clone()));
            item
        };

        let menu = Menu::new();

        let toggle = MenuItem::with_id("toggle", "Expandir / recolher", true, None);
        let hide = check("hide".into(), "Ocultar ilha");
        let refresh = MenuItem::with_id("refresh", "Atualizar agora", true, None);
        menu.append_items(&[&toggle, &hide, &refresh, &PredefinedMenuItem::separator()]).ok()?;

        let pos = Submenu::new("Posição", true);
        for d in Dock::PRESETS {
            pos.append(&check(format!("dock:{}", d.key()), d.label())).ok()?;
        }
        pos.append(&check("dock:free".into(), "livre (arraste a ilha)")).ok()?;
        menu.append(&pos).ok()?;

        if monitor_count > 1 {
            let mon = Submenu::new("Monitor", true);
            for i in 0..monitor_count {
                let label = if i == 0 { "Monitor 1 (principal)".to_string() } else { format!("Monitor {}", i + 1) };
                mon.append(&check(format!("monitor:{i}"), &label)).ok()?;
            }
            menu.append(&mon).ok()?;
        }

        let theme = Submenu::new("Tema", true);
        theme.append(&check("theme:dark".into(), "Escuro")).ok()?;
        theme.append(&check("theme:light".into(), "Claro")).ok()?;
        menu.append(&theme).ok()?;

        let accent = Submenu::new("Cor de destaque", true);
        for a in Accent::ALL {
            accent.append(&check(format!("accent:{}", a.key()), a.label())).ok()?;
        }
        menu.append(&accent).ok()?;

        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&check("autohide".into(), "Ocultar quando ocioso")).ok()?;
        menu.append(&check("memaudit".into(), "Auditar memórias do Claude")).ok()?;
        menu.append(&MenuItem::with_id("memscan", "Auditar memória agora", true, None)).ok()?;
        menu.append(&MenuItem::with_id("review", "Revisar memória…", true, None)).ok()?;
        menu.append(&MenuItem::with_id("lessons", "Abrir lições propostas", true, None)).ok()?;
        menu.append(&check("notify".into(), &format!("Notificar em {:.0}% e {:.0}%", cfg.warn_at, cfg.critical_at))).ok()?;
        #[cfg(windows)]
        const AUTOSTART_LABEL: &str = "Iniciar com o Windows";
        #[cfg(target_os = "macos")]
        const AUTOSTART_LABEL: &str = "Iniciar com o macOS";
        #[cfg(not(any(windows, target_os = "macos")))]
        const AUTOSTART_LABEL: &str = "Iniciar com o sistema";
        menu.append(&check("autostart".into(), AUTOSTART_LABEL)).ok()?;

        let hk = if hotkey_ok {
            format!("Atalho: {}", cfg.hotkey)
        } else {
            format!("Atalho {} indisponível", cfg.hotkey)
        };
        menu.append(&MenuItem::with_id("noop", hk, false, None)).ok()?;
        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&MenuItem::with_id("quit", "Sair", true, None)).ok()?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Claude Island")
            .with_icon(make_icon(cfg.accent.rgb())?)
            .build()
            .ok()?;

        let tray = Tray { icon, checks };
        tray.sync(cfg, autostart, false);
        Some(tray)
    }

    /// Atualiza as marcações do menu conforme o estado atual.
    pub fn sync(&self, cfg: &Config, autostart: bool, hidden: bool) {
        for (id, item) in &self.checks {
            if let Some(c) = checked(id, cfg, autostart, hidden) {
                item.set_checked(c);
            }
        }
        if let Some(icon) = make_icon(cfg.accent.rgb()) {
            let _ = self.icon.set_icon(Some(icon));
        }
    }

    pub fn set_tooltip(&self, text: &str) {
        let _ = self.icon.set_tooltip(Some(text));
    }
}
