//! Lições de erro: lê os transcripts (`projects/<proj>/*.jsonl`), extrai sinais de que algo
//! deu errado (ferramenta falhou, ação recusada, correção do usuário), agrupa os parecidos
//! e propõe lições com contador de ocorrências. Somente leitura: as propostas vão para um
//! arquivo próprio do Island; nada é gravado na memória do Claude sem aprovação.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Transcripts mais velhos que isso são ignorados.
const WINDOW_SECS: i64 = 30 * 24 * 3600;
const KEY_MAX: usize = 90;
const EXCERPT_MAX: usize = 140;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SignalKind {
    /// ferramenta devolveu erro
    ToolError,
    /// o usuário recusou ou interrompeu uma ação
    Rejection,
    /// o usuário corrigiu o Claude ("não...", "errado", "de novo")
    Correction,
}

impl SignalKind {
    pub fn label(self) -> &'static str {
        match self {
            SignalKind::ToolError => "erro de ferramenta",
            SignalKind::Rejection => "ação recusada",
            SignalKind::Correction => "correção do usuário",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Signal {
    pub kind: SignalKind,
    pub key: String,
    pub excerpt: String,
    pub session: String,
    pub ts: i64,
}

#[derive(Clone, Debug)]
pub struct Lesson {
    pub project: String,
    /// identificador estável (derivado da chave); vai para a memória aprovada como `lesson_id`
    pub id: String,
    pub kind: SignalKind,
    pub excerpt: String,
    pub count: usize,
    pub sessions: usize,
    pub last_seen: i64,
}

impl Lesson {
    /// Reincidiu em mais de uma sessão: o sinal mais forte de que vale registrar.
    pub fn recurrent(&self) -> bool {
        self.sessions >= 2
    }
}

// ---------- normalização ----------

/// FNV-1a: estável entre versões do Rust (DefaultHasher não garante isso).
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

pub fn lesson_id(key: &str) -> String {
    format!("{:08x}", fnv(key) as u32)
}

/// Minúsculas, números → `#`, caminhos → `<path>`, espaços colapsados, tamanho limitado.
fn normalize(s: &str) -> String {
    let mut out = String::new();
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if word.contains('/') || word.contains('\\') {
            out.push_str("<path>");
            continue;
        }
        let mut prev_digit = false;
        for c in word.chars().flat_map(|c| c.to_lowercase()) {
            if c.is_ascii_digit() {
                if !prev_digit {
                    out.push('#');
                }
                prev_digit = true;
            } else {
                out.push(c);
                prev_digit = false;
            }
        }
    }
    out.chars().take(KEY_MAX).collect()
}

/// Trecho para exibição: sem segredos, sem o caminho da home, em uma linha.
fn excerpt(s: &str, home: &str) -> String {
    let words: Vec<String> = s
        .split_whitespace()
        .map(|w| {
            if crate::memory::looks_secret(w) {
                "[segredo]".to_string()
            } else if !home.is_empty() && w.contains(home) {
                w.replace(home, "~")
            } else {
                w.to_string()
            }
        })
        .collect();
    words.join(" ").chars().take(EXCERPT_MAX).collect()
}

fn content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

const CORRECTION_CUES: [&str; 9] = ["errado", "de novo", "já falei", "já te disse", "isso não", "no,", "wrong", "that's not", "stop"];

/// "não"/"nao" sozinho no início ("Não, ...", "Não. ...", "não era isso"), não "nao" dentro de outra palavra.
fn starts_with_negation(head: &str) -> bool {
    ["não", "nao"].iter().any(|n| head.strip_prefix(n).is_some_and(|rest| !rest.chars().next().is_some_and(char::is_alphabetic)))
}

fn is_correction(text: &str) -> bool {
    let t = text.trim_start().to_lowercase();
    // a primeira frase é que decide: "não" no meio de um pedido comum não é correção
    let head: String = t.chars().take(40).collect();
    starts_with_negation(&head) || CORRECTION_CUES.iter().any(|c| head.starts_with(c))
}

fn is_rejection(text: &str) -> bool {
    text.contains("doesn't want to proceed") || text.contains("tool use was rejected") || text.contains("[Request interrupted")
}

/// Assinatura de um erro de ferramenta; `None` quando é ruído (ex.: `grep` sem resultado).
fn error_key(tool: &str, text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;
    let detail = if first.starts_with("Exit code") {
        match lines.next() {
            Some(l) => format!("{first} {l}"),
            None if first == "Exit code 1" => return None, // sem mensagem: tipicamente "nada encontrado"
            None => first.to_string(),
        }
    } else {
        first.to_string()
    };
    Some(format!("{tool}: {}", normalize(&detail)))
}

// ---------- extração ----------

/// Extrai os sinais de um transcript. `session` = nome do arquivo; `home` limpa caminhos pessoais.
pub fn extract(jsonl: &str, session: &str, home: &str, since: i64) -> Vec<Signal> {
    let mut tools: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for line in jsonl.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let ts = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map_or(0, |d| d.timestamp());
        let Some(msg) = v.get("message") else { continue };
        let content = msg.get("content");
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                for b in content.and_then(Value::as_array).into_iter().flatten() {
                    if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                        if let (Some(id), Some(name)) = (b.get("id").and_then(Value::as_str), b.get("name").and_then(Value::as_str)) {
                            tools.insert(id.to_string(), name.to_string());
                        }
                    }
                }
            }
            Some("user") if ts >= since => match content {
                Some(Value::String(text)) => {
                    if !text.starts_with('<') && is_correction(text) {
                        out.push(Signal {
                            kind: SignalKind::Correction,
                            key: format!("correção: {}", normalize(text.trim().chars().take(60).collect::<String>().as_str())),
                            excerpt: excerpt(text, home),
                            session: session.to_string(),
                            ts,
                        });
                    }
                }
                Some(Value::Array(blocks)) => {
                    for b in blocks {
                        if b.get("type").and_then(Value::as_str) != Some("tool_result") || b.get("is_error").and_then(Value::as_bool) != Some(true) {
                            continue;
                        }
                        let tool = b.get("tool_use_id").and_then(Value::as_str).and_then(|id| tools.get(id)).map_or("?", String::as_str);
                        let text = content_text(b.get("content").unwrap_or(&Value::Null));
                        if is_rejection(&text) {
                            out.push(Signal {
                                kind: SignalKind::Rejection,
                                key: format!("recusa: {tool}"),
                                excerpt: format!("ação recusada em {tool}"),
                                session: session.to_string(),
                                ts,
                            });
                        } else if let Some(key) = error_key(tool, &text) {
                            out.push(Signal { kind: SignalKind::ToolError, key, excerpt: excerpt(&format!("{tool}: {}", text.lines().find(|l| !l.starts_with("Exit code") && !l.trim().is_empty()).unwrap_or(&text)), home), session: session.to_string(), ts });
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    out
}

// ---------- agrupamento ----------

/// Agrupa sinais em lições. Vira candidata quem reincidiu (2+ vezes) ou é correção do usuário.
/// Lições já registradas (`lesson_id` presente em alguma memória) ficam de fora.
pub fn cluster(project: &str, signals: &[Signal], memory_text: &str) -> Vec<Lesson> {
    struct Acc {
        kind: SignalKind,
        excerpt: String,
        count: usize,
        sessions: HashSet<String>,
        last: i64,
    }
    let mut groups: HashMap<&str, Acc> = HashMap::new();
    for s in signals {
        let g = groups.entry(&s.key).or_insert_with(|| Acc {
            kind: s.kind,
            excerpt: s.excerpt.clone(),
            count: 0,
            sessions: HashSet::new(),
            last: 0,
        });
        g.count += 1;
        g.sessions.insert(s.session.clone());
        g.last = g.last.max(s.ts);
    }
    let mut out: Vec<Lesson> = groups
        .into_iter()
        .filter(|(_, g)| g.count >= 2 || g.kind == SignalKind::Correction)
        .map(|(key, g)| Lesson {
            project: project.to_string(),
            id: lesson_id(key),
            kind: g.kind,
            excerpt: g.excerpt,
            count: g.count,
            sessions: g.sessions.len(),
            last_seen: g.last,
        })
        .filter(|l| !memory_text.contains(&format!("lesson_id: {}", l.id)))
        .collect();
    out.sort_by(|a, b| {
        (b.sessions, b.count, b.last_seen, &b.id).cmp(&(a.sessions, a.count, a.last_seen, &a.id))
    });
    out
}

/// Uma memória `feedback` completa para a lição. `how_to_apply` é o que o usuário escreveu.
pub fn render_memory(l: &Lesson, how_to_apply: &str) -> String {
    let when = DateTime::<Utc>::from_timestamp(l.last_seen, 0).map_or("?".to_string(), |d| d.format("%Y-%m-%d").to_string());
    format!(
        "---\nname: licao-{id}\ndescription: {desc}\nmetadata:\n  type: feedback\n  lesson_id: {id}\n  ocorrencias: {n}\n  sessoes: {ss}\n  ultima_vez: {when}\n---\n\n\
         {kind} no projeto {proj}: `{ex}`\n\n**Why:** aconteceu {n}x em {ss} sessão(ões); a última em {when}.\n\n\
         **How to apply:** {how}\n",
        id = l.id,
        desc = l.excerpt.replace('\n', " "),
        n = l.count,
        ss = l.sessions,
        kind = l.kind.label(),
        proj = l.project,
        ex = l.excerpt.replace('`', "'"),
        how = how_to_apply,
    )
}

/// Proposta em markdown, no formato de memória do Claude (para revisão; nada é aplicado).
pub fn render_proposals(lessons: &[Lesson]) -> String {
    let mut s = String::from(
        "# Lições propostas pelo Claude Island\n\nRevise cada uma pela tela \"Revisar memória\" do Island, ou preencha o campo \
         \"How to apply\" aqui e mova para a pasta de memória como `feedback_*.md`, mantendo `lesson_id`.\n\n",
    );
    for l in lessons {
        s.push_str(&render_memory(l, "<preencher: o que fazer diferente>"));
        s.push_str("\n");
    }
    s
}

// ---------- cache por arquivo ----------

/// Evita reler transcripts que não mudaram desde a última varredura.
#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, (u64, SystemTime, Vec<Signal>)>,
}

impl Cache {
    pub fn signals(&mut self, project_dir: &Path, home: &str, now: i64) -> Vec<Signal> {
        let since = now - WINDOW_SECS;
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(project_dir) else { return out };
        let mut alive = HashSet::new();
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "jsonl") {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let (len, mtime) = (meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
            let too_old = mtime.duration_since(SystemTime::UNIX_EPOCH).is_ok_and(|d| (d.as_secs() as i64) < since);
            if too_old {
                continue;
            }
            alive.insert(path.clone());
            let fresh = self.files.get(&path).is_some_and(|(l, m, _)| *l == len && *m == mtime);
            if !fresh {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let session = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let sig = extract(&text, &session, home, since);
                self.files.insert(path.clone(), (len, mtime, sig));
            }
            out.extend(self.files[&path].2.iter().cloned());
        }
        self.files.retain(|p, _| !p.starts_with(project_dir) || alive.contains(p));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_use(id: &str, name: &str) -> String {
        format!(r#"{{"type":"assistant","timestamp":"2026-12-06T10:00:00Z","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{{}}}}]}}}}"#)
    }
    fn tool_err(id: &str, text: &str) -> String {
        let t = serde_json::to_string(text).unwrap();
        format!(r#"{{"type":"user","timestamp":"2026-12-06T10:00:05Z","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","is_error":true,"content":{t}}}]}}}}"#)
    }
    fn user(text: &str) -> String {
        let t = serde_json::to_string(text).unwrap();
        format!(r#"{{"type":"user","timestamp":"2026-12-06T10:01:00Z","message":{{"content":{t}}}}}"#)
    }
    fn run(lines: &[String]) -> Vec<Signal> {
        extract(&lines.join("\n"), "s1", "/Users/x", 0)
    }

    #[test]
    fn erro_de_ferramenta_vira_sinal_com_o_nome_da_ferramenta() {
        let s = run(&[tool_use("a", "Bash"), tool_err("a", "Exit code 127\n(eval):1: command not found: cargo")]);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, SignalKind::ToolError);
        assert_eq!(s[0].key, "Bash: exit code # (eval):#: command not found: cargo");
    }

    #[test]
    fn exit_code_1_sem_mensagem_e_ruido() {
        assert!(run(&[tool_use("a", "Bash"), tool_err("a", "Exit code 1")]).is_empty());
    }

    #[test]
    fn recusa_do_usuario_e_sinal_proprio() {
        let s = run(&[tool_use("a", "Edit"), tool_err("a", "The user doesn't want to proceed with this tool use.")]);
        assert_eq!(s[0].kind, SignalKind::Rejection);
        assert_eq!(s[0].key, "recusa: Edit");
    }

    #[test]
    fn correcao_so_conta_no_inicio_da_mensagem() {
        assert_eq!(run(&[user("Não, não era isso. Use o outro módulo")]).len(), 1);
        assert!(run(&[user("Quero uma forma de nao cometer os mesmos erros")]).is_empty());
        assert!(run(&[user("<system-reminder>não faça isso</system-reminder>")]).is_empty());
    }

    #[test]
    fn excerpt_remove_segredo_e_home() {
        let e = excerpt("falhou em /Users/x/proj com sk-ant-api03-abcdefghijklmnopqrstuv", "/Users/x");
        assert!(!e.contains("sk-ant"));
        assert!(e.contains("[segredo]"));
        assert!(!e.contains("/Users/x"));
    }

    fn sig(key: &str, session: &str, ts: i64) -> Signal {
        Signal { kind: SignalKind::ToolError, key: key.into(), excerpt: key.into(), session: session.into(), ts }
    }

    #[test]
    fn erro_unico_nao_vira_licao_mas_reincidencia_sim() {
        let one = cluster("p", &[sig("a", "s1", 1)], "");
        assert!(one.is_empty());
        let l = cluster("p", &[sig("a", "s1", 1), sig("a", "s2", 5)], "");
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].count, l[0].sessions, l[0].last_seen), (2, 2, 5));
        assert!(l[0].recurrent());
    }

    #[test]
    fn correcao_unica_ja_e_candidata() {
        let c = Signal { kind: SignalKind::Correction, ..sig("c", "s1", 1) };
        assert_eq!(cluster("p", &[c], "").len(), 1);
    }

    #[test]
    fn licao_ja_registrada_some() {
        let sigs = [sig("a", "s1", 1), sig("a", "s2", 2)];
        let id = lesson_id("a");
        assert!(cluster("p", &sigs, &format!("lesson_id: {id}")).is_empty());
    }

    #[test]
    fn ordena_por_reincidencia() {
        let sigs = [sig("x", "s1", 9), sig("x", "s1", 9), sig("y", "s1", 1), sig("y", "s2", 2)];
        let l = cluster("p", &sigs, "");
        assert_eq!(l[0].id, lesson_id("y")); // 2 sessões vence 2 ocorrências numa sessão só
    }

    #[test]
    fn id_e_estavel() {
        assert_eq!(lesson_id("abc"), lesson_id("abc"));
        assert_ne!(lesson_id("abc"), lesson_id("abd"));
        assert_eq!(lesson_id("").len(), 8);
    }

    #[test]
    fn proposta_tem_formato_de_memoria_e_lesson_id() {
        let l = cluster("p", &[sig("a", "s1", 86400), sig("a", "s2", 86400)], "");
        let md = render_proposals(&l);
        assert!(md.contains("type: feedback"));
        assert!(md.contains(&format!("lesson_id: {}", l[0].id)));
        assert!(md.contains("ocorrencias: 2"));
        assert!(md.contains("**How to apply:**"));
    }
}
