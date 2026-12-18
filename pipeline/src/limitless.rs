//! Cliente de la API pública de Limitless y caché en disco de sus respuestas.
//!
//! La API permite 50 peticiones cada 5 minutos, así que todo lo descargado se guarda
//! y solo se piden los torneos nuevos.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use regex::Regex;
use reqwest::blocking::Client as HttpClient;
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::formats::{CUSTOM, Formats, Source};

const BASE_URL: &str = "https://play.limitlesstcg.com/api";
const PAGE_SIZE: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tournament {
    pub id: String,
    pub name: String,
    pub date: String,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub players: u32,
}

impl Tournament {
    pub fn date(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.date)
            .ok()
            .map(|d| d.with_timezone(&Utc))
    }
}

#[derive(Debug, Deserialize)]
pub struct Standing {
    /// Usuario de Limitless (identificador estable).
    pub player: String,
    /// Nombre visible, que el jugador puede cambiar.
    #[serde(default)]
    pub name: Option<String>,
    /// En VGC es una lista de Pokémon; se deja como `Value` porque otros juegos usan otra forma.
    #[serde(default)]
    pub decklist: Option<serde_json::Value>,
    #[serde(default)]
    pub record: Option<Record>,
    /// Puesto final (sin él si abandonó o el torneo no lo publica).
    #[serde(default)]
    pub placing: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub wins: u32,
    #[serde(default)]
    pub losses: u32,
    #[serde(default)]
    pub ties: u32,
}

#[derive(Debug, Deserialize)]
pub struct DeckMon {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub item: Option<String>,
    #[serde(default)]
    pub ability: Option<String>,
    #[serde(default)]
    pub attacks: Option<Vec<String>>,
    #[serde(default)]
    pub nature: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Pairing {
    /// Usuario ganador, `0` en empate, `-1` en byes / sin resultado.
    #[serde(default)]
    pub winner: serde_json::Value,
    #[serde(default)]
    pub player1: Option<String>,
    #[serde(default)]
    pub player2: Option<String>,
}

// ---------------------------------------------------------------------------
// Filtro de torneos
// ---------------------------------------------------------------------------

/// Variantes que comparten código de formato en Limitless pero no son el VGC estándar.
static EXCLUDED_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(mono\s?-?types?|uu|nu|ru|lc|little\s?cup|draft|randoms?|anything\s?goes)\b")
        .unwrap()
});
/// Devuelve por qué un torneo no debe usarse para el formato `format`, o `None` si es válido.
pub fn exclusion_reason(
    t: &Tournament,
    format: &str,
    formats: &Formats,
    min_players: u32,
) -> Option<String> {
    if t.players < min_players {
        return Some(format!("menos de {min_players} jugadores"));
    }
    if let Some(m) = EXCLUDED_NAME.find(&t.name) {
        return Some(format!("variante en el nombre ({})", m.as_str()));
    }
    // Código de Limitless, reglamento en el nombre y fecha (ver `formats.rs`).
    formats.mismatch(t, format)
}

// ---------------------------------------------------------------------------
// Caché en disco
// ---------------------------------------------------------------------------

pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.join("limitless"),
        }
    }

    /// Lista de torneos de un código de formato de Limitless (M-C, CUSTOM...).
    fn list_path(&self, code: &str) -> PathBuf {
        self.root.join(format!("tournaments-{code}.json"))
    }

    fn tournament_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    /// `pairings.json` se escribe en último lugar, así que su presencia marca el torneo como completo.
    pub fn is_complete(&self, id: &str) -> bool {
        self.tournament_dir(id).join("pairings.json").exists()
    }

    /// Torneos candidatos a un formato: los de sus listas de Limitless, sin repetir.
    pub fn load_candidates(&self, formats: &Formats, format: &str) -> Result<Vec<Tournament>> {
        let mut seen = HashSet::new();
        let mut list = Vec::new();
        for source in formats.sources(format) {
            let path = self.list_path(&source.code);
            // CUSTOM es un añadido: sin su lista se sigue con el resto.
            if source.code == CUSTOM && !path.exists() {
                crate::warn(&format!("{format}: falta la lista de torneos CUSTOM"));
                continue;
            }
            let batch: Vec<Tournament> = read_json(&path)?;
            list.extend(batch.into_iter().filter(|t| seen.insert(t.id.clone())));
        }
        Ok(list)
    }

    pub fn load_standings(&self, id: &str) -> Result<Vec<Standing>> {
        read_json(&self.tournament_dir(id).join("standings.json"))
    }

    pub fn load_pairings(&self, id: &str) -> Result<Vec<Pairing>> {
        read_json(&self.tournament_dir(id).join("pairings.json"))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("leyendo {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parseando {}", path.display()))
}

/// Escribe en un temporal y renombra, para no dejar ficheros a medias si se interrumpe.
pub fn write_atomic(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, contents)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Cliente HTTP con control del rate limit
// ---------------------------------------------------------------------------

struct Client {
    http: HttpClient,
}

impl Client {
    fn new() -> Result<Self> {
        let http = HttpClient::builder()
            .user_agent("kRustle-pipeline (+https://github.com/David-Nahuel/kRustle)")
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self { http })
    }

    fn get(&self, path: &str) -> Result<String> {
        let url = format!("{BASE_URL}{path}");
        for _ in 0..5 {
            let resp = self
                .http
                .get(&url)
                .send()
                .with_context(|| format!("GET {url}"))?;
            let (remaining, reset) = parse_rate_limit(resp.headers());
            if resp.status().as_u16() == 429 {
                wait_for_reset(reset.unwrap_or(60));
                continue;
            }
            let body = resp
                .error_for_status()
                .with_context(|| format!("GET {url}"))?
                .text()?;
            if remaining == Some(0) {
                wait_for_reset(reset.unwrap_or(60));
            }
            return Ok(body);
        }
        bail!("GET {url}: demasiados reintentos por rate limit")
    }
}

/// Cabecera con la forma `RateLimit: "50-in-5min"; r=46; t=253` (restantes, segundos hasta el reset).
fn parse_rate_limit(headers: &HeaderMap) -> (Option<u64>, Option<u64>) {
    let Some(value) = headers.get("ratelimit").and_then(|v| v.to_str().ok()) else {
        return (None, None);
    };
    let mut remaining = None;
    let mut reset = None;
    for part in value.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("r=") {
            remaining = v.parse().ok();
        } else if let Some(v) = part.strip_prefix("t=") {
            reset = v.parse().ok();
        }
    }
    (remaining, reset)
}

fn wait_for_reset(seconds: u64) {
    eprintln!("  · rate limit agotado, esperando {}s", seconds + 1);
    sleep(Duration::from_secs(seconds + 1));
}

// ---------------------------------------------------------------------------
// Comando fetch
// ---------------------------------------------------------------------------

pub struct FetchOptions {
    pub min_players: u32,
    /// Días que deben pasar desde el inicio del torneo para darlo por terminado.
    pub settle_days: i64,
    pub max_tournaments: Option<usize>,
}

/// Fallos seguidos a partir de los cuales se da la API por caída y se deja para la próxima ejecución.
const MAX_CONSECUTIVE_FAILURES: usize = 3;

/// Descarga los torneos nuevos de los formatos `ids`, los más recientes primero. Si Limitless
/// falla pero ya hay datos en caché no es un error: se avisa y se sigue con lo descargado, para que
/// una caída de la API no impida desplegar.
pub fn fetch(
    cache_root: &Path,
    formats: &Formats,
    ids: &[&str],
    opts: &FetchOptions,
) -> Result<()> {
    let client = Client::new()?;
    let cache = Cache::new(cache_root);

    // Cada lista de Limitless se pide una vez, desde lo más antiguo que necesite algún formato.
    let mut sources: Vec<Source> = Vec::new();
    for id in ids {
        for source in formats.sources(id) {
            match sources.iter_mut().find(|s| s.code == source.code) {
                Some(s) => s.since = s.since.min(source.since),
                None => sources.push(source),
            }
        }
    }
    for source in &sources {
        let path = cache.list_path(&source.code);
        match fetch_list(&client, source) {
            Ok(list) => {
                let list = merge_lists(list, read_json(&path).unwrap_or_default());
                write_atomic(&path, serde_json::to_string(&list)?)?;
            }
            Err(e) if path.exists() || source.code == CUSTOM => crate::warn(&format!(
                "Limitless no responde ({e:#}): se usan los torneos {} ya descargados",
                source.code
            )),
            Err(e) => return Err(e),
        }
    }

    let now = Utc::now();
    let settled = |t: &Tournament| {
        t.date()
            .is_some_and(|d| (now - d).num_days() >= opts.settle_days)
    };
    let mut seen = HashSet::new();
    let mut pending: Vec<(&str, Tournament)> = Vec::new();
    for id in ids {
        let list = match cache.load_candidates(formats, id) {
            Ok(list) => list,
            Err(_) => continue,
        };
        for t in list {
            if exclusion_reason(&t, id, formats, opts.min_players).is_none()
                && settled(&t)
                && !cache.is_complete(&t.id)
                && seen.insert(t.id.clone())
            {
                pending.push((id, t));
            }
        }
    }
    // Lo más reciente primero: el formato vigente no espera a que se complete uno antiguo.
    pending.sort_by(|a, b| b.1.date.cmp(&a.1.date));
    pending.truncate(opts.max_tournaments.unwrap_or(usize::MAX));

    println!(
        "{} por descargar ({})",
        pending.len(),
        ids.iter()
            .map(|id| format!("{id}: {}", pending.iter().filter(|(f, _)| f == id).count()))
            .collect::<Vec<_>>()
            .join(", ")
    );

    // Un torneo que falla no debe bloquear a los demás: se salta y se reintenta en la próxima
    // ejecución (no queda marcado como completo).
    let mut consecutive_failures = 0;
    for (i, (format, t)) in pending.iter().enumerate() {
        println!(
            "[{}/{}] {format}: {} ({} jugadores)",
            i + 1,
            pending.len(),
            t.name,
            t.players
        );
        match fetch_tournament(&client, &cache, &t.id) {
            Ok(()) => consecutive_failures = 0,
            Err(e) => {
                crate::warn(&format!(
                    "no se pudo descargar {} [{}]: {e:#}",
                    t.name, t.id
                ));
                consecutive_failures += 1;
                if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                    crate::warn(&format!(
                        "Limitless falla de forma continuada: quedan {} torneos para la próxima ejecución",
                        pending.len() - i - 1
                    ));
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Lo recién pedido manda, pero no se pierde lo que ya estaba: con `since` solo se piden las
/// páginas recientes, y un formato puede necesitar la lista entera.
fn merge_lists(fresh: Vec<Tournament>, cached: Vec<Tournament>) -> Vec<Tournament> {
    let ids: HashSet<String> = fresh.iter().map(|t| t.id.clone()).collect();
    let mut list = fresh;
    list.extend(cached.into_iter().filter(|t| !ids.contains(&t.id)));
    list.sort_by(|a, b| b.date.cmp(&a.date));
    list
}

/// La lista de Limitless viene de la más reciente a la más antigua: con `since` se deja de pedir
/// páginas al pasar esa fecha (CUSTOM tiene años de torneos que no hacen falta).
fn fetch_list(client: &Client, source: &Source) -> Result<Vec<Tournament>> {
    let code = &source.code;
    let mut list = Vec::new();
    for page in 1.. {
        let text = client.get(&format!(
            "/tournaments?game=VGC&format={code}&limit={PAGE_SIZE}&page={page}"
        ))?;
        let batch: Vec<Tournament> = serde_json::from_str(&text)?;
        let done = batch.len() < PAGE_SIZE
            || source.since.is_some_and(|since| {
                batch
                    .last()
                    .and_then(Tournament::date)
                    .is_some_and(|d| d < since)
            });
        list.extend(batch);
        if done {
            break;
        }
    }
    Ok(list)
}

fn fetch_tournament(client: &Client, cache: &Cache, id: &str) -> Result<()> {
    let dir = cache.tournament_dir(id);
    let standings = client.get(&format!("/tournaments/{id}/standings"))?;
    write_atomic(&dir.join("standings.json"), &standings)?;

    // Sin listas de equipos los emparejamientos no sirven: nos ahorramos la petición.
    let parsed: Vec<Standing> = serde_json::from_str(&standings)?;
    let pairings = if parsed.iter().any(|s| s.decklist.is_some()) {
        client.get(&format!("/tournaments/{id}/pairings"))?
    } else {
        "[]".to_string()
    };
    write_atomic(&dir.join("pairings.json"), &pairings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tournament(name: &str, format: &str, players: u32) -> Tournament {
        Tournament {
            id: "x".into(),
            name: name.into(),
            date: "2026-10-01T00:00:00.000Z".into(),
            format: Some(format.into()),
            players,
        }
    }

    #[test]
    fn excludes_variants_and_mislabeled_tournaments() {
        let formats =
            Formats::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("formats.json")).unwrap();
        let reason = |t: &Tournament| exclusion_reason(t, "M-C", &formats, 8);
        let ok = |name: &str| reason(&tournament(name, "M-C", 32)).is_none();
        assert!(ok("Pokepal Smackdown #163 (Champions) (Reg M-C)"));
        assert!(ok("Stallcelth's Kick-off Tournament"));
        assert!(!ok("Copa Oak Stadium #12 - MonoType - R$ 50"));
        assert!(!ok("VGC UU Regulation M-C Kickoff"));
        assert!(!ok("Late Reg M-B Cup"));
        assert!(reason(&tournament("Weekly", "M-B", 32)).is_some());
        assert!(reason(&tournament("Weekly", "M-C", 4)).is_some());
    }

    #[test]
    fn parses_rate_limit_header() {
        let mut h = HeaderMap::new();
        h.insert("ratelimit", r#""50-in-5min"; r=46; t=253"#.parse().unwrap());
        assert_eq!(parse_rate_limit(&h), (Some(46), Some(253)));
        assert_eq!(parse_rate_limit(&HeaderMap::new()), (None, None));
    }
}
