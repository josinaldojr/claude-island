//! Busca o uso do plano (janela de 5h e semanal) no mesmo endpoint que o
//! comando `/usage` do Claude Code consulta.
//!
//! O token vem de, nesta ordem:
//!   1. variável de ambiente `CLAUDE_CODE_OAUTH_TOKEN`
//!   2. `$CLAUDE_CONFIG_DIR/.credentials.json` ou `~/.claude/.credentials.json`
//!   3. macOS Keychain (`Claude Code-credentials`, usado por padrão pelo Claude Code no macOS)
//!
//! As credenciais são relidas automaticamente quando o token expira ou é recusado,
//! então quando o Claude Code renova o login o app pega o token novo sozinho.
//! O token nunca é gravado em disco pelo app.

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

#[derive(Clone, Deserialize)]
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

fn parse_creds(text: &str) -> Result<OauthCreds, String> {
    let file: CredsFile =
        serde_json::from_str(text).map_err(|_| "Credenciais ilegíveis".to_string())?;
    let creds = file
        .claude_ai_oauth
        .ok_or("Login não é de assinatura (Pro/Max)")?;
    if let Some(exp) = creds.expires_at {
        if exp < Utc::now().timestamp_millis() {
            return Err("Token expirou: abra o Claude Code para renovar".into());
        }
    }
    Ok(creds)
}

#[cfg(target_os = "macos")]
mod keychain {
    use super::{OauthCreds, parse_creds};
    use chrono::Utc;
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};

    // Mantém o token em memória para evitar reconsultar o Keychain a cada 60s
    // (impede prompts repetidos caso o usuário clique em "Permitir" em vez de "Sempre Permitir").
    static CACHE: OnceLock<Mutex<Option<OauthCreds>>> = OnceLock::new();

    fn cache() -> &'static Mutex<Option<OauthCreds>> {
        CACHE.get_or_init(|| Mutex::new(None))
    }

    pub fn invalidate() {
        if let Ok(mut guard) = cache().lock() {
            *guard = None;
        }
    }

    pub fn read(force_refresh: bool) -> Result<(String, bool), String> {
        const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
        if !force_refresh {
            if let Ok(guard) = cache().lock() {
                if let Some(creds) = guard.as_ref() {
                    let fresh = creds
                        .expires_at
                        .is_none_or(|exp| exp > Utc::now().timestamp_millis() + REFRESH_MARGIN_MS);
                    if fresh {
                        return Ok((creds.access_token.clone(), true));
                    }
                }
            }
        }

        let mut services = Vec::new();
        if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                services.push(format!("Claude Code-credentials-{}", sha256_hex8(trimmed.as_bytes())));
            }
        }
        services.push("Claude Code-credentials".to_string());

        let mut raw: Option<String> = None;
        for service in &services {
            let out = Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", service, "-w"])
                .output();
            if let Ok(o) = out {
                if o.status.success() {
                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if !s.is_empty() {
                        raw = Some(s);
                        break;
                    }
                }
            }
        }

        let secret = raw.ok_or_else(|| "Sem login: rode `claude` e faça /login".to_string())?;
        let json = decode_secret(&secret);
        let creds = parse_creds(&json)?;
        let token = creds.access_token.clone();
        if let Ok(mut guard) = cache().lock() {
            *guard = Some(creds);
        }
        Ok((token, false))
    }

    /// `security find-generic-password -w` devolve texto puro ou hex quando há bytes especiais/quebras.
    fn decode_secret(s: &str) -> String {
        let trimmed = s.trim();
        if trimmed.starts_with('{') || trimmed.len() % 2 != 0 {
            return trimmed.to_string();
        }
        let mut bytes = Vec::with_capacity(trimmed.len() / 2);
        let raw = trimmed.as_bytes();
        for pair in raw.chunks_exact(2) {
            let (Some(hi), Some(lo)) = (hex_val(pair[0]), hex_val(pair[1])) else {
                return trimmed.to_string();
            };
            bytes.push((hi << 4) | lo);
        }
        String::from_utf8(bytes).unwrap_or_else(|_| trimmed.to_string())
    }

    fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }

    /// Primeiros 8 caracteres hexadecimais do SHA-256 (padrão do Claude Code para `CLAUDE_CONFIG_DIR`).
    fn sha256_hex8(data: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64).wrapping_mul(8);
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[4 * i],
                    chunk[4 * i + 1],
                    chunk[4 * i + 2],
                    chunk[4 * i + 3],
                ]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
            h[5] = h[5].wrapping_add(f);
            h[6] = h[6].wrapping_add(g);
            h[7] = h[7].wrapping_add(hh);
        }
        format!("{:08x}", h[0])
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sha256_matches_standard() {
            assert_eq!(sha256_hex8(b"abc"), "ba7816bf");
            assert_eq!(sha256_hex8(b""), "e3b0c442");
        }

        #[test]
        fn decode_secret_handles_plain_and_hex() {
            assert_eq!(decode_secret(r#"{"a":1}"#), r#"{"a":1}"#);
            assert_eq!(decode_secret("7b2261223a317d"), r#"{"a":1}"#);
        }
    }
}

fn read_token(force_refresh: bool) -> Result<(String, bool), String> {
    if let Ok(t) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN") {
        if !t.trim().is_empty() {
            return Ok((t.trim().to_string(), false));
        }
    }
    if let Some(path) = credentials_path() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            return parse_creds(&text).map(|c| (c.access_token, false));
        }
    }
    #[cfg(target_os = "macos")]
    {
        keychain::read(force_refresh)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = force_refresh;
        if credentials_path().is_none() {
            return Err("Pasta do usuário não encontrada".into());
        }
        Err("Sem login: rode `claude` e faça /login".into())
    }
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
    if let Some(d) = crate::config::dir() {
        return Some(d.join("usage-cache.json"));
    }
    let base = std::env::var_os("XDG_CACHE_HOME")?;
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
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();

    let call = |token: &str| {
        agent
            .get(USAGE_URL)
            .header("Authorization", &format!("Bearer {token}"))
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("Accept", "application/json")
            .header("User-Agent", "claude-island/0.1")
            .call()
            .map_err(|_| Failure::new("Sem conexão"))
    };

    let (token, from_cache) = read_token(false).map_err(Failure::new)?;
    let mut resp = call(&token)?;

    // Se o token veio do cache do Keychain e foi recusado, relê do Keychain uma vez.
    if matches!(resp.status().as_u16(), 401 | 403) && from_cache {
        #[cfg(target_os = "macos")]
        keychain::invalidate();
        let (fresh_token, _) = read_token(true).map_err(Failure::new)?;
        resp = call(&fresh_token)?;
    }

    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => {
            #[cfg(target_os = "macos")]
            keychain::invalidate();
            return Err(Failure::new("Token recusado: abra o Claude Code para renovar"));
        }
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
