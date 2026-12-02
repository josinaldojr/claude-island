//! Histórico de uso (gráfico) e projeção de quando o limite acaba.
//! Guardado em `history.csv` na pasta de configuração (t,p5,p7), 7 dias no máximo.

use std::io::Write;
use std::path::PathBuf;

const KEEP_SECS: i64 = 7 * 24 * 3600;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub t: i64,
    /// -1 = sem dado
    pub p5: f32,
    pub p7: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Five,
    Week,
}

#[derive(Default)]
pub struct History {
    pub samples: Vec<Sample>,
}

fn path() -> Option<PathBuf> {
    crate::config::dir().map(|d| d.join("history.csv"))
}

impl History {
    pub fn load(now: i64) -> History {
        let mut samples = Vec::new();
        if let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                let mut it = line.split(',');
                let (Some(t), Some(a), Some(b)) = (it.next(), it.next(), it.next()) else { continue };
                let (Ok(t), Ok(p5), Ok(p7)) = (t.parse::<i64>(), a.parse::<f32>(), b.parse::<f32>()) else {
                    continue;
                };
                if now - t <= KEEP_SECS {
                    samples.push(Sample { t, p5, p7 });
                }
            }
        }
        let h = History { samples };
        h.rewrite();
        h
    }

    fn rewrite(&self) {
        let Some(p) = path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut out = String::new();
        for s in &self.samples {
            out.push_str(&format!("{},{:.1},{:.1}\n", s.t, s.p5, s.p7));
        }
        let _ = std::fs::write(p, out);
    }

    pub fn push(&mut self, s: Sample) {
        self.samples.push(s);
        // descarta o que passou de 7 dias (e então reescreve o arquivo)
        let before = self.samples.len();
        self.samples.retain(|x| s.t - x.t <= KEEP_SECS);
        if self.samples.len() != before {
            self.rewrite();
            return;
        }
        if let Some(p) = path() {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{},{:.1},{:.1}", s.t, s.p5, s.p7);
            }
        }
    }

    /// Pontos (t, %) da janela escolhida, a partir de `since`, no máximo `max` pontos.
    pub fn series(&self, which: Which, since: i64, max: usize) -> Vec<(i64, f32)> {
        let v: Vec<(i64, f32)> = self
            .samples
            .iter()
            .filter(|s| s.t >= since)
            .map(|s| (s.t, if which == Which::Five { s.p5 } else { s.p7 }))
            .filter(|(_, p)| *p >= 0.0)
            .collect();
        if v.len() <= max || max < 2 {
            return v;
        }
        let step = v.len() as f32 / max as f32;
        let mut out: Vec<(i64, f32)> = (0..max).map(|i| v[(i as f32 * step) as usize]).collect();
        out.push(*v.last().unwrap());
        out
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Projection {
    /// ainda sem amostras suficientes
    Unknown,
    /// consumo parado ou lento: dura até a janela reiniciar
    Holds,
    /// no ritmo atual, chega a 100% neste instante (unix)
    Hits(i64),
}

/// Projeta quando a janela chega a 100% mantendo o ritmo dos últimos `lookback` segundos.
pub fn project(series: &[(i64, f32)], now: i64, resets_at: Option<i64>, lookback: i64) -> Projection {
    let recent: Vec<&(i64, f32)> = series.iter().filter(|(t, _)| now - *t <= lookback).collect();
    // depois de um reinício do limite o percentual cai: só vale o trecho após a última queda
    let mut start = 0;
    for i in 1..recent.len() {
        if recent[i].1 < recent[i - 1].1 - 2.0 {
            start = i;
        }
    }
    let s = &recent[start..];
    if s.len() < 2 {
        return Projection::Unknown;
    }
    let (t0, v0) = *s[0];
    let (t1, v1) = *s[s.len() - 1];
    let dt = (t1 - t0) as f32;
    if dt < 600.0 {
        return Projection::Unknown;
    }
    if v1 >= 100.0 {
        return Projection::Hits(now);
    }
    let rate = (v1 - v0) / dt; // % por segundo
    if rate < 0.1 / 3600.0 {
        return Projection::Holds;
    }
    let eta = t1 + ((100.0 - v1) / rate) as i64;
    match resets_at {
        Some(r) if eta >= r => Projection::Holds,
        _ if eta - now > KEEP_SECS => Projection::Holds,
        _ => Projection::Hits(eta.max(now)),
    }
}
