//! Configuração única em `%APPDATA%\claude-island\config.toml` (Windows) ou
//! `~/Library/Application Support/claude-island/config.toml` (macOS).
//! Variáveis de ambiente (`CLAUDE_ISLAND_INTERVAL`, `CLAUDE_ISLAND_POSITION`)
//! continuam valendo e têm prioridade sobre o arquivo.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Dock {
    TopLeft,
    TopCenter,
    TopRight,
    SideLeft,
    SideRight,
    /// Posição livre (arrastada pelo usuário); ver `Config::free`.
    Free,
}

impl Dock {
    pub const PRESETS: [Dock; 5] = [
        Dock::TopLeft,
        Dock::TopCenter,
        Dock::TopRight,
        Dock::SideLeft,
        Dock::SideRight,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Dock::TopLeft => "top-left",
            Dock::TopCenter => "top-center",
            Dock::TopRight => "top-right",
            Dock::SideLeft => "side-left",
            Dock::SideRight => "side-right",
            Dock::Free => "free",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Dock::TopLeft => "topo · esquerda",
            Dock::TopCenter => "topo · centro",
            Dock::TopRight => "topo · direita",
            Dock::SideLeft => "lateral · esquerda",
            Dock::SideRight => "lateral · direita",
            Dock::Free => "livre",
        }
    }

    pub fn from_key(k: &str) -> Option<Dock> {
        [Dock::Free]
            .into_iter()
            .chain(Dock::PRESETS)
            .find(|d| d.key() == k.trim())
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, Dock::SideLeft | Dock::SideRight)
    }
}

/// Posição livre, ancorada na borda esquerda ou direita do monitor.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
pub struct FreePos {
    pub right: bool,
    /// distância até a borda ancorada
    pub x: f32,
    /// distância até o topo
    pub y: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    Dark,
    Light,
    Midnight,
    Dracula,
    Nord,
    Solarized,
    Natal,
}

impl Theme {
    pub const ALL: [Theme; 7] = [
        Theme::Dark,
        Theme::Light,
        Theme::Midnight,
        Theme::Dracula,
        Theme::Nord,
        Theme::Solarized,
        Theme::Natal,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::Midnight => "midnight",
            Theme::Dracula => "dracula",
            Theme::Nord => "nord",
            Theme::Solarized => "solarized",
            Theme::Natal => "natal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "Escuro",
            Theme::Light => "Claro",
            Theme::Midnight => "Meia-noite",
            Theme::Dracula => "Dracula",
            Theme::Nord => "Nord",
            Theme::Solarized => "Solarized",
            Theme::Natal => "Natal 🎄",
        }
    }

    pub fn from_key(k: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.key() == k)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Accent {
    Claude,
    Blue,
    Green,
    Purple,
    Pink,
}

impl Accent {
    pub const ALL: [Accent; 5] = [Accent::Claude, Accent::Blue, Accent::Green, Accent::Purple, Accent::Pink];

    pub fn key(self) -> &'static str {
        match self {
            Accent::Claude => "claude",
            Accent::Blue => "blue",
            Accent::Green => "green",
            Accent::Purple => "purple",
            Accent::Pink => "pink",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Accent::Claude => "Laranja (Claude)",
            Accent::Blue => "Azul",
            Accent::Green => "Verde",
            Accent::Purple => "Roxo",
            Accent::Pink => "Rosa",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Accent::Claude => [217, 119, 87],
            Accent::Blue => [10, 132, 255],
            Accent::Green => [48, 209, 88],
            Accent::Purple => [191, 90, 242],
            Accent::Pink => [255, 55, 95],
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub position: Dock,
    /// 0 = monitor principal, 1 = segundo, ...
    pub monitor: usize,
    pub theme: Theme,
    pub accent: Accent,
    /// segundos entre consultas (mínimo 30)
    pub interval: u64,
    /// notificação do sistema ao cruzar `warn_at` e `critical_at`
    pub notifications: bool,
    pub warn_at: f32,
    pub critical_at: f32,
    /// atalho global que expande/recolhe a ilha, ex.: "ctrl+alt+i"
    pub hotkey: String,
    /// quando ocioso, vira uma faixa fina que expande ao passar o mouse
    pub auto_hide: bool,
    /// audita as memórias do Claude Code e avisa quando há problemas
    pub memory_audit: bool,
    // tabelas do TOML precisam vir por último
    pub free: Option<FreePos>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            position: Dock::TopCenter,
            monitor: 0,
            theme: Theme::Dark,
            accent: Accent::Claude,
            interval: 60,
            notifications: true,
            warn_at: 80.0,
            critical_at: 95.0,
            hotkey: "ctrl+alt+i".into(),
            auto_hide: false,
            memory_audit: true,
            free: None,
        }
    }
}

pub fn dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA")?;
        return Some(PathBuf::from(base).join("claude-island"));
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("claude-island"),
        );
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(base).join("claude-island"));
        }
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".config").join("claude-island"))
    }
}

fn path() -> Option<PathBuf> {
    dir().map(|d| d.join("config.toml"))
}

impl Config {
    pub fn load() -> Config {
        let mut cfg: Config = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_else(|| {
                // migra o position.txt das versões anteriores
                let mut c = Config::default();
                if let Some(d) = dir()
                    .and_then(|d| std::fs::read_to_string(d.join("position.txt")).ok())
                    .and_then(|k| Dock::from_key(&k))
                {
                    c.position = d;
                }
                c
            });

        if let Some(d) = std::env::var("CLAUDE_ISLAND_POSITION").ok().and_then(|k| Dock::from_key(&k)) {
            cfg.position = d;
        }
        if let Some(i) = std::env::var("CLAUDE_ISLAND_INTERVAL").ok().and_then(|s| s.parse::<u64>().ok()) {
            cfg.interval = i;
        }
        cfg.interval = cfg.interval.max(30);
        cfg.warn_at = cfg.warn_at.clamp(1.0, 100.0);
        cfg.critical_at = cfg.critical_at.clamp(cfg.warn_at, 100.0);
        if cfg.position == Dock::Free && cfg.free.is_none() {
            cfg.position = Dock::TopCenter;
        }
        cfg
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = std::fs::write(p, text);
        }
    }
}
