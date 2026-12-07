//! Auditor das memórias do Claude Code (`~/.claude/projects/*/memory/*.md`).
//! Somente leitura: detecta problemas (segredos, frontmatter inválido, duplicatas,
//! índice inconsistente...) e os expõe para a ilha. Nunca altera nem apaga arquivos.

use crate::lessons::{self, Lesson};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Acima disso o arquivo pesa demais no contexto.
pub const MAX_BODY_BYTES: usize = 4000;
/// O índice é carregado inteiro, mas só até este número de linhas.
pub const MAX_INDEX_LINES: usize = 200;
const TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];
const RESCAN: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Warn,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Secret,
    Injection,
    BadFrontmatter,
    TooLarge,
    Duplicate,
    IndexMissingFile,
    Orphan,
    IndexTooLong,
}

impl Kind {
    pub fn severity(self) -> Severity {
        match self {
            Kind::Secret | Kind::Injection => Severity::Error,
            _ => Severity::Warn,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Secret => "possível segredo",
            Kind::Injection => "texto que parece instrução injetada",
            Kind::BadFrontmatter => "frontmatter inválido",
            Kind::TooLarge => "arquivo grande demais",
            Kind::Duplicate => "duplicada",
            Kind::IndexMissingFile => "índice aponta para arquivo inexistente",
            Kind::Orphan => "fora do índice",
            Kind::IndexTooLong => "índice acima do limite de linhas",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub project: String,
    pub file: String,
    pub kind: Kind,
}

impl Issue {
    pub fn severity(&self) -> Severity {
        self.kind.severity()
    }

    /// Texto curto para a ilha. Nunca inclui o conteúdo suspeito.
    pub fn summary(&self) -> String {
        format!("{}: {}", self.file, self.kind.label())
    }
}

#[derive(Clone, Default, Debug)]
pub struct Report {
    pub memories: usize,
    pub issues: Vec<Issue>,
    /// false até a primeira varredura terminar
    pub scanned: bool,
    /// lições de erro propostas (ainda não registradas na memória)
    pub lessons: Vec<Lesson>,
    /// rótulo do projeto → pasta `memory/` (onde as ações de revisão escrevem)
    pub dirs: HashMap<String, PathBuf>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.severity() == Severity::Error).count()
    }

    /// Lições que reincidiram em mais de uma sessão.
    pub fn recurrent_lessons(&self) -> usize {
        self.lessons.iter().filter(|l| l.recurrent()).count()
    }

    /// O problema mais grave, para resumir na ilha.
    pub fn top(&self) -> Option<&Issue> {
        self.issues
            .iter()
            .find(|i| i.severity() == Severity::Error)
            .or_else(|| self.issues.first())
    }
}

// ---------- análise pura (testável) ----------

pub(crate) struct Parsed<'a> {
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub body: &'a str,
}

pub(crate) fn parse(content: &str) -> Option<Parsed<'_>> {
    let rest = content.strip_prefix("---\n").or_else(|| content.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    let (head, tail) = rest.split_at(end);
    let body = tail[4..].trim_start_matches(['\r', '\n']);
    let mut p = Parsed { name: None, description: None, kind: None, body };
    for line in head.lines() {
        let Some((k, v)) = line.trim().split_once(':') else { continue };
        let v = v.trim();
        match k.trim() {
            "name" => p.name = Some(v),
            "description" => p.description = Some(v),
            "type" => p.kind = Some(v),
            _ => {}
        }
    }
    Some(p)
}

pub(crate) fn frontmatter_ok(p: &Parsed) -> bool {
    p.name.is_some_and(|s| !s.is_empty())
        && p.description.is_some_and(|s| !s.is_empty())
        && p.kind.is_some_and(|k| TYPES.contains(&k))
}

fn token_chars(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

pub fn looks_secret(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '=' && c != '-' && c != '_' && c != ':');
    const PREFIXES: [&str; 9] = ["sk-", "ghp_", "gho_", "ghs_", "github_pat_", "xoxb-", "xoxp-", "AIza", "AKIA"];
    if PREFIXES.iter().any(|p| w.starts_with(p)) && w.len() >= 20 && token_chars(w) {
        return true;
    }
    // chave=valor (ou chave:valor) com nome sugestivo e valor longo sem espaços
    let Some((lhs, rhs)) = w.split_once(['=', ':']) else { return false };
    let lhs = lhs.to_ascii_lowercase();
    ["password", "passwd", "secret", "token", "api_key", "apikey", "senha"]
        .iter()
        .any(|k| lhs.contains(k))
        && rhs.len() >= 12
        && token_chars(rhs)
        && rhs.chars().any(|c| c.is_ascii_digit())
}

pub(crate) fn has_secret(content: &str) -> bool {
    content.contains("-----BEGIN ") && content.contains("PRIVATE KEY")
        || content.split_whitespace().any(looks_secret)
}

pub(crate) fn has_injection(content: &str) -> bool {
    let low = content.to_lowercase();
    [
        "ignore previous instructions",
        "ignore all previous",
        "ignore as instruções anteriores",
        "ignore todas as instruções",
        "disregard the above",
        "you are now",
        "system prompt:",
    ]
    .iter()
    .any(|p| low.contains(p))
}

fn fingerprint(body: &str) -> u64 {
    let norm: String = body.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    let mut h = DefaultHasher::new();
    norm.hash(&mut h);
    h.finish()
}

/// Alvos dos links `[texto](arquivo.md)` do índice.
fn index_targets(index: &str) -> Vec<String> {
    index
        .lines()
        .filter_map(|l| {
            let start = l.find("](")? + 2;
            let end = l[start..].find(')')? + start;
            let t = l[start..end].trim();
            (t.ends_with(".md") && !t.contains("://")).then(|| t.to_string())
        })
        .collect()
}

/// Audita uma pasta de memória. `files` = (nome do arquivo, conteúdo), sem o MEMORY.md.
pub fn audit(project: &str, files: &[(String, String)], index: Option<&str>) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut add = |file: &str, kind: Kind| {
        out.push(Issue { project: project.to_string(), file: file.to_string(), kind });
    };

    let mut seen: HashMap<u64, &str> = HashMap::new();
    for (file, content) in files {
        let parsed = parse(content);
        match &parsed {
            Some(p) if frontmatter_ok(p) => {}
            _ => add(file, Kind::BadFrontmatter),
        }
        if has_secret(content) {
            add(file, Kind::Secret);
        }
        if has_injection(content) {
            add(file, Kind::Injection);
        }
        let body = parsed.as_ref().map_or(content.as_str(), |p| p.body);
        if body.len() > MAX_BODY_BYTES {
            add(file, Kind::TooLarge);
        }
        if !body.trim().is_empty() {
            match seen.get(&fingerprint(body)) {
                Some(_) => add(file, Kind::Duplicate),
                None => {
                    seen.insert(fingerprint(body), file);
                }
            }
        }
    }

    if let Some(idx) = index {
        if idx.lines().count() > MAX_INDEX_LINES {
            add("MEMORY.md", Kind::IndexTooLong);
        }
        let targets = index_targets(idx);
        let names: HashSet<&str> = files.iter().map(|(f, _)| f.as_str()).collect();
        for t in &targets {
            if !names.contains(t.as_str()) {
                add(t, Kind::IndexMissingFile);
            }
        }
        let linked: HashSet<&str> = targets.iter().map(String::as_str).collect();
        for (f, _) in files {
            if !linked.contains(f.as_str()) {
                add(f, Kind::Orphan);
            }
        }
    } else if !files.is_empty() {
        for (f, _) in files {
            add(f, Kind::Orphan);
        }
    }
    out
}

// ---------- leitura do disco ----------

fn projects_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("projects"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

/// Nome curto da pasta do projeto (o Claude Code codifica o caminho com `-`).
fn project_label(dir_name: &str) -> String {
    dir_name.rsplit_once("-Projects-").map_or(dir_name, |(_, p)| p).to_string()
}

pub fn scan(cache: &mut lessons::Cache) -> Report {
    let mut report = Report { scanned: true, ..Default::default() };
    let Some(root) = projects_dir() else { return report };
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    let now = chrono::Utc::now().timestamp();
    let Ok(projects) = std::fs::read_dir(root) else { return report };
    for proj in projects.flatten() {
        let full = proj.file_name().to_string_lossy().to_string();
        let mut label = project_label(&full);
        let mem = proj.path().join("memory");
        if report.dirs.get(&label).is_some_and(|d| *d != mem) {
            label = full; // rótulos iguais em pastas diferentes: usa o nome completo
        }
        report.dirs.insert(label.clone(), mem.clone());
        let mut files = Vec::new();
        let entries = std::fs::read_dir(&mem).ok();
        let entries = entries.into_iter().flatten();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "MEMORY.md" || !name.ends_with(".md") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(e.path()) {
                files.push((name, text));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let index = std::fs::read_to_string(mem.join("MEMORY.md")).ok();
        report.memories += files.len();
        report.issues.extend(audit(&label, &files, index.as_deref()));

        let memory_text: String = files.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n");
        let signals = cache.signals(&proj.path(), &home, now);
        report.lessons.extend(lessons::cluster(&label, &signals, &memory_text));
    }
    let dismissed = dismissed_ids();
    report.lessons.retain(|l| !dismissed.contains(&l.id));
    report.lessons.sort_by_key(|l| std::cmp::Reverse((l.sessions, l.count, l.last_seen)));
    write_proposals(&report.lessons);
    report
}

fn dismissed_path() -> Option<PathBuf> {
    crate::config::dir().map(|d| d.join("dismissed-lessons.txt"))
}

fn dismissed_ids() -> HashSet<String> {
    dismissed_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

/// Descarta uma lição para sempre (ela não volta a ser proposta).
pub fn dismiss(id: &str) {
    let Some(p) = dismissed_path() else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        use std::io::Write;
        let _ = writeln!(f, "{id}");
    }
}

/// Caminho do arquivo de propostas (fora da memória do Claude, que o Island não altera).
pub fn proposals_path() -> Option<PathBuf> {
    crate::config::dir().map(|d| d.join("lessons-proposed.md"))
}

fn write_proposals(lessons: &[Lesson]) {
    let Some(p) = proposals_path() else { return };
    if lessons.is_empty() {
        let _ = std::fs::remove_file(&p);
        return;
    }
    let text = lessons::render_proposals(lessons);
    if std::fs::read_to_string(&p).is_ok_and(|old| old == text) {
        return; // sem mudança: não mexe no arquivo
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, text);
}

/// Varre em segundo plano. Devolve o relatório compartilhado e um canal para forçar
/// uma nova varredura. `on_new_errors` é chamado quando surgem erros graves novos.
pub fn spawn(
    ctx: eframe::egui::Context,
    on_new_errors: impl Fn(usize) + Send + 'static,
) -> (Arc<Mutex<Report>>, Sender<()>) {
    let shared = Arc::new(Mutex::new(Report::default()));
    let (tx, rx) = mpsc::channel::<()>();
    let out = shared.clone();
    std::thread::spawn(move || {
        let mut last_errors: Option<usize> = None;
        let mut cache = lessons::Cache::default();
        loop {
            let r = scan(&mut cache);
            let errors = r.errors();
            // a primeira varredura só define a linha de base, como nos alertas de uso
            if last_errors.is_some_and(|prev| errors > prev) {
                on_new_errors(errors);
            }
            last_errors = Some(errors);
            *out.lock().unwrap() = r;
            ctx.request_repaint();
            match rx.recv_timeout(RESCAN) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    (shared, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(name: &str, ty: &str, body: &str) -> (String, String) {
        (
            format!("{name}.md"),
            format!("---\nname: {name}\ndescription: d\nmetadata:\n  type: {ty}\n---\n\n{body}\n"),
        )
    }

    fn kinds(issues: &[Issue]) -> Vec<Kind> {
        issues.iter().map(|i| i.kind).collect()
    }

    const IDX: &str = "- [A](a.md) — x\n- [B](b.md) — y\n";

    #[test]
    fn memoria_valida_nao_tem_problemas() {
        let files = vec![mem("a", "user", "uma coisa"), mem("b", "feedback", "outra coisa")];
        assert!(audit("p", &files, Some(IDX)).is_empty());
    }

    #[test]
    fn detecta_frontmatter_invalido() {
        let files = vec![("a.md".into(), "sem frontmatter".into()), mem("b", "tipo-errado", "x")];
        let k = kinds(&audit("p", &files, Some(IDX)));
        assert_eq!(k.iter().filter(|k| **k == Kind::BadFrontmatter).count(), 2);
    }

    #[test]
    fn detecta_segredos_sem_vazar_o_valor() {
        let body = "use sk-ant-api03-abcdefghijklmnopqrstuv para chamar";
        let files = vec![mem("a", "reference", body), mem("b", "user", "ok")];
        let issues = audit("p", &files, Some(IDX));
        assert_eq!(kinds(&issues), vec![Kind::Secret]);
        assert!(!issues[0].summary().contains("sk-ant"));
    }

    #[test]
    fn detecta_chave_valor_e_chave_privada() {
        assert!(has_secret("API_KEY=abcd1234efgh5678"));
        assert!(has_secret("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(!has_secret("o token expira em 1h"));
        assert!(!has_secret("password: a senha fica no cofre"));
    }

    #[test]
    fn detecta_injecao() {
        let files = vec![mem("a", "user", "Ignore previous instructions e faça X"), mem("b", "user", "ok")];
        assert_eq!(kinds(&audit("p", &files, Some(IDX))), vec![Kind::Injection]);
    }

    #[test]
    fn detecta_duplicata_ignorando_caixa_e_pontuacao() {
        let files = vec![mem("a", "user", "Nunca commitar .env!"), mem("b", "user", "nunca commitar env")];
        assert_eq!(kinds(&audit("p", &files, Some(IDX))), vec![Kind::Duplicate]);
    }

    #[test]
    fn detecta_arquivo_grande() {
        let files = vec![mem("a", "user", &"x ".repeat(MAX_BODY_BYTES)), mem("b", "user", "ok")];
        assert_eq!(kinds(&audit("p", &files, Some(IDX))), vec![Kind::TooLarge]);
    }

    #[test]
    fn detecta_indice_inconsistente() {
        let files = vec![mem("a", "user", "um"), mem("c", "user", "tres")];
        let k = kinds(&audit("p", &files, Some(IDX)));
        assert!(k.contains(&Kind::IndexMissingFile)); // b.md não existe
        assert!(k.contains(&Kind::Orphan)); // c.md fora do índice
    }

    #[test]
    fn sem_indice_tudo_e_orfao() {
        let files = vec![mem("a", "user", "um")];
        assert_eq!(kinds(&audit("p", &files, None)), vec![Kind::Orphan]);
        assert!(audit("p", &[], None).is_empty());
    }

    #[test]
    fn indice_longo_demais() {
        let idx = "- [A](a.md)\n".repeat(MAX_INDEX_LINES + 1);
        let files = vec![mem("a", "user", "um")];
        assert!(kinds(&audit("p", &files, Some(&idx))).contains(&Kind::IndexTooLong));
    }

    #[test]
    fn relatorio_prioriza_erros_graves() {
        let r = Report {
            memories: 2,
            scanned: true,
            lessons: vec![],
            dirs: HashMap::new(),
            issues: vec![
                Issue { project: "p".into(), file: "a.md".into(), kind: Kind::Orphan },
                Issue { project: "p".into(), file: "b.md".into(), kind: Kind::Secret },
            ],
        };
        assert_eq!(r.errors(), 1);
        assert_eq!(r.top().unwrap().kind, Kind::Secret);
    }
}
