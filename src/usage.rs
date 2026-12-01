//! Busca o uso do plano (janela de 5h e semanal) no mesmo endpoint que o
//! comando `/usage` do Claude Code consulta.
//!
//! O token vem de, nesta ordem:
//!   1. variável de ambiente `CLAUDE_CODE_OAUTH_TOKEN`
//!   2. `%CLAUDE_CONFIG_DIR%\.credentials.json`
//!   3. `%USERPROFILE%\.claude\.credentials.json` (padrão no Windows)
//!
//! O arquivo é relido a cada consulta: quando o Claude Code renova o login,
//! o app pega o token novo sozinho. O token nunca é gravado em lugar nenhum.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

#[derive(Debug, Clone)]
pub struct Window {
    /// 0–100
    pub percent: f32,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct Usage {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub seven_day_opus: Option<Window>,
    pub seven_day_sonnet: Option<Window>,
}

#[derive(Deserialize)]
struct RawWindow {
    utilization: Option<f64>,
    resets_at: Option<String>,
}

#[derive(Deserialize)]
struct RawUsage {
    five_hour: Option<RawWindow>,
    seven_day: Option<RawWindow>,
    seven_day_opus: Option<RawWindow>,
    seven_day_sonnet: Option<RawWindow>,
}

impl From<RawWindow> for Window {
    fn from(r: RawWindow) -> Self {
        Window {
            percent: r.utilization.unwrap_or(0.0).clamp(0.0, 100.0) as f32,
            resets_at: r
                .resets_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc)),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OauthCreds {
    access_token: String,
    expires_at: Option<i64>, // ms desde epoch
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredsFile {
    claude_ai_oauth: Option<OauthCreds>,
}

pub fn credentials_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join(".credentials.json"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join(".credentials.json"))
}

fn read_token() -> Result<String, String> {
    if let Ok(t) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN") {
        if !t.trim().is_empty() {
            return Ok(t.trim().to_string());
        }
    }
    let path = credentials_path().ok_or("Pasta do usuário não encontrada")?;
    let text = std::fs::read_to_string(&path)
        .map_err(|_| "Sem login: rode `claude` e faça /login".to_string())?;
    let file: CredsFile =
        serde_json::from_str(&text).map_err(|_| "Credenciais ilegíveis".to_string())?;
    let creds = file
        .claude_ai_oauth
        .ok_or("Login não é de assinatura (Pro/Max)")?;
    if let Some(exp) = creds.expires_at {
        if exp < Utc::now().timestamp_millis() {
            return Err("Token expirou: abra o Claude Code para renovar".into());
        }
    }
    Ok(creds.access_token)
}

/// Falha de consulta: mensagem para exibir e, se o servidor mandou, quanto esperar.
pub struct Failure {
    pub msg: String,
    pub rate_limited: bool,
    pub retry_after: Option<Duration>,
}

impl Failure {
    fn new(msg: impl Into<String>) -> Self {
        Failure { msg: msg.into(), rate_limited: false, retry_after: None }
    }
}

fn cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CACHE_HOME"))?;
    Some(PathBuf::from(base).join("claude-island").join("usage-cache.json"))
}

fn parse(body: &str) -> Result<Usage, Failure> {
    let raw: RawUsage =
        serde_json::from_str(body).map_err(|_| Failure::new("Formato de resposta mudou"))?;
    Ok(Usage {
        five_hour: raw.five_hour.map(Into::into),
        seven_day: raw.seven_day.map(Into::into),
        seven_day_opus: raw.seven_day_opus.map(Into::into),
        seven_day_sonnet: raw.seven_day_sonnet.map(Into::into),
    })
}

/// Última resposta boa (guardada em disco), para mostrar algo logo ao abrir
/// mesmo que o servidor esteja limitando as consultas. Não contém o token.
pub fn cached() -> Option<Usage> {
    parse(&std::fs::read_to_string(cache_path()?).ok()?).ok()
}

pub fn fetch() -> Result<Usage, Failure> {
    let token = read_token().map_err(Failure::new)?;

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();

    let mut resp = agent
        .get(USAGE_URL)
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("Accept", "application/json")
        .header("User-Agent", "claude-island/0.1")
        .call()
        .map_err(|_| Failure::new("Sem conexão"))?;

    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => return Err(Failure::new("Token recusado: abra o Claude Code para renovar")),
        429 => {
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            return Err(Failure {
                msg: "Muitas consultas, tentando depois".into(),
                rate_limited: true,
                retry_after,
            });
        }
        c => return Err(Failure::new(format!("Erro HTTP {c}"))),
    }

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|_| Failure::new("Resposta inválida"))?;
    let usage = parse(&body)?;

    if let Some(p) = cache_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, &body);
    }
    Ok(usage)
}
