//! Janela de contexto de cada sessão do Claude Code aberta.
//!
//! Cada conversa é um `projects/<pasta>/<id>.jsonl`. A última resposta do
//! assistente traz o `usage` da chamada: input + cache lido + cache criado é
//! exatamente o tamanho do contexto naquele momento. Sessões cujo arquivo foi
//! escrito há pouco tempo são tratadas como "abertas".

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Sessão sem escrita há mais tempo que isso deixa de aparecer.
const OPEN_WINDOW: Duration = Duration::from_secs(30 * 60);
/// Escrita há menos que isso = trabalhando agora.
const ACTIVE_WINDOW: Duration = Duration::from_secs(60);
const MAX_SESSIONS: usize = 4;
const POLL: Duration = Duration::from_secs(5);
/// Quanto do fim do arquivo ler; cresce até o teto se a última resposta não couber.
const TAIL_START: u64 = 128 * 1024;
const TAIL_MAX: u64 = 4 * 1024 * 1024;

const LIMIT_STD: u64 = 200_000;
const LIMIT_1M: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct SessionCtx {
    pub name: String,
    pub used: u64,
    pub limit: u64,
    pub active: bool,
}

impl SessionCtx {
    pub fn percent(&self) -> f32 {
        (self.used as f32 / self.limit as f32 * 100.0).clamp(0.0, 100.0)
    }
}

pub type Shared = Arc<Mutex<Vec<SessionCtx>>>;

#[derive(Clone)]
struct Parsed {
    name: Option<String>,
    used: u64,
    limit: u64,
}

fn projects_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("projects"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

/// Limite da janela: 1M se o modelo diz (`[1m]`) ou se o uso já passou de 200k.
fn limit_for(model: &str, used: u64) -> u64 {
    if model.to_ascii_lowercase().contains("1m") || used > LIMIT_STD {
        LIMIT_1M
    } else {
        LIMIT_STD
    }
}

/// Última resposta com `usage` dentro de um trecho de texto (linhas JSON).
fn parse_chunk(text: &str) -> Option<Parsed> {
    for line in text.lines().rev() {
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
            continue;
        }
        if v.get("isSidechain").and_then(|b| b.as_bool()) == Some(true) {
            continue; // subagentes têm contexto próprio
        }
        let msg = v.get("message")?;
        let model = msg.get("model").and_then(|m| m.as_str()).unwrap_or("");
        if model.starts_with('<') {
            continue; // mensagens sintéticas (sem uso real)
        }
        let u = msg.get("usage")?;
        let n = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
        let used = n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
        if used == 0 {
            continue;
        }
        let name = v
            .get("cwd")
            .and_then(|c| c.as_str())
            .and_then(|c| c.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(Parsed { name, used, limit: limit_for(model, used) });
    }
    None
}

fn read_tail(path: &Path, len: u64, window: u64) -> Option<String> {
    let start = len.saturating_sub(window);
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.take(len - start).read_to_end(&mut buf).ok()?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        // a primeira linha provavelmente está cortada
        text = text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default();
    }
    Some(text)
}

fn parse_file(path: &Path, len: u64) -> Option<Parsed> {
    let mut window = TAIL_START;
    loop {
        if let Some(p) = read_tail(path, len, window).and_then(|t| parse_chunk(&t)) {
            return Some(p);
        }
        if window >= len || window >= TAIL_MAX {
            return None;
        }
        window = (window * 4).min(TAIL_MAX);
    }
}

fn fallback_name(dir: &Path) -> String {
    let s = dir.file_name().and_then(|n| n.to_str()).unwrap_or("sessão");
    s.rsplit('-').next().filter(|x| !x.is_empty()).unwrap_or(s).to_string()
}

type Cache = HashMap<PathBuf, (SystemTime, u64, Option<Parsed>)>;

fn scan(cache: &mut Cache) -> Vec<SessionCtx> {
    let Some(root) = projects_dir() else { return Vec::new() };
    let now = SystemTime::now();
    let mut found: Vec<(SystemTime, SessionCtx)> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();

    for proj in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = proj.path();
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = f.path();
            if !path.extension().is_some_and(|e| e == "jsonl") {
                continue;
            }
            let Ok(meta) = f.metadata() else { continue };
            let Ok(mtime) = meta.modified() else { continue };
            let Ok(age) = now.duration_since(mtime) else { continue };
            if age > OPEN_WINDOW {
                continue;
            }
            let len = meta.len();
            let parsed = match cache.get(&path) {
                Some((m, l, p)) if *m == mtime && *l == len => p.clone(),
                _ => {
                    let p = parse_file(&path, len);
                    cache.insert(path.clone(), (mtime, len, p.clone()));
                    p
                }
            };
            seen.push(path);
            if let Some(p) = parsed {
                found.push((
                    mtime,
                    SessionCtx {
                        name: p.name.unwrap_or_else(|| fallback_name(&dir)),
                        used: p.used,
                        limit: p.limit,
                        active: age < ACTIVE_WINDOW,
                    },
                ));
            }
        }
    }
    cache.retain(|k, _| seen.contains(k));
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(MAX_SESSIONS).map(|(_, s)| s).collect()
}

pub fn spawn(ctx: eframe::egui::Context) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(Vec::new()));
    let out = shared.clone();
    std::thread::spawn(move || {
        let mut cache = Cache::new();
        loop {
            let list = scan(&mut cache);
            {
                let mut cur = out.lock().unwrap();
                if *cur != list {
                    *cur = list;
                    ctx.request_repaint();
                }
            }
            std::thread::sleep(POLL);
        }
    });
    shared
}

/// 72_300 → "72k", 1_250_000 → "1.2M"
pub fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1000 {
        format!("{}k", (n + 500) / 1000)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_last_main_chain_usage() {
        let text = concat!(
            r#"{"type":"assistant","isSidechain":false,"cwd":"C:\\a\\proj","message":{"model":"claude-opus-5-5","usage":{"input_tokens":2,"cache_read_input_tokens":1000,"cache_creation_input_tokens":500}}}"#, "\n",
            r#"{"type":"assistant","isSidechain":true,"cwd":"C:\\a\\proj","message":{"model":"x","usage":{"input_tokens":9,"cache_read_input_tokens":9000}}}"#, "\n",
            r#"{"type":"user","message":{}}"#, "\n",
        );
        let p = parse_chunk(text).unwrap();
        assert_eq!(p.used, 1502);
        assert_eq!(p.limit, LIMIT_STD);
        assert_eq!(p.name.as_deref(), Some("proj"));
    }

    #[test]
    fn limit_switches_to_1m() {
        assert_eq!(limit_for("claude-sonnet-4-5[1m]", 10), LIMIT_1M);
        assert_eq!(limit_for("claude-opus-5-5", 250_000), LIMIT_1M);
        assert_eq!(limit_for("claude-opus-5-5", 50_000), LIMIT_STD);
    }

    #[test]
    fn formats_tokens() {
        assert_eq!(fmt_tokens(72_300), "72k");
        assert_eq!(fmt_tokens(1_250_000), "1.2M");
        assert_eq!(fmt_tokens(900), "900");
    }
}
