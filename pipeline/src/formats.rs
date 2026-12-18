//! Reglamentos de Pokémon Champions (`pipeline/formats.json`) y a cuál pertenece cada torneo.
//!
//! El código de formato de Limitless no basta: cuando sale un reglamento nuevo, Limitless tarda
//! en tener su código y los organizadores siguen usando el anterior ("Reg M-D" publicado como
//! M-C) o el genérico CUSTOM. Así que un torneo es del reglamento que dice su nombre y, si no lo
//! dice, del que estaba vigente en su fecha.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Deserialize;

use crate::limitless::Tournament;

/// Código de Limitless de los torneos con reglas propias, que solo se usan si el nombre dice el
/// reglamento.
pub const CUSTOM: &str = "CUSTOM";

#[derive(Debug, Clone, Deserialize)]
pub struct Format {
    pub id: String,
    /// Inicio oficial; `None` en el primero (desde siempre).
    pub start: Option<DateTime<Utc>>,
    /// Código de formato en Limitless; `None` mientras Limitless no lo tenga.
    pub limitless: Option<String>,
}

/// Lista de Limitless de la que salen torneos de un formato, desde una fecha (o entera).
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub code: String,
    pub since: Option<DateTime<Utc>>,
}

pub struct Formats {
    /// Del más antiguo al más nuevo.
    list: Vec<Format>,
}

#[derive(Deserialize)]
struct File {
    formats: Vec<Format>,
}

/// "Reg M-D", "M-D", "M/D", "Regulation MD", "Reg. M D"...
static REGULATION_IN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bM\s?[-/]\s?([A-Z])\b|\breg(?:ulation)?\.?\s*M\s?([A-Z])\b").unwrap()
});

impl Formats {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("leyendo {}", path.display()))?;
        let file: File =
            serde_json::from_str(&text).with_context(|| format!("parseando {}", path.display()))?;
        Self::new(file.formats)
    }

    pub fn new(list: Vec<Format>) -> Result<Self> {
        if list.is_empty() {
            bail!("formats.json no tiene ningún formato");
        }
        for (i, f) in list.iter().enumerate() {
            if i > 0 && f.start.is_none() {
                bail!(
                    "{}: solo el primer formato puede no tener fecha de inicio",
                    f.id
                );
            }
            if i > 0 && f.start <= list[i - 1].start {
                bail!("{}: los formatos van del más antiguo al más nuevo", f.id);
            }
            if list[..i].iter().any(|g| g.id == f.id) {
                bail!("{}: formato repetido", f.id);
            }
        }
        if list[0].limitless.is_none() {
            bail!(
                "{}: el primer formato necesita su código de Limitless",
                list[0].id
            );
        }
        Ok(Self { list })
    }

    /// Del más antiguo al más nuevo.
    pub fn all(&self) -> &[Format] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Result<&Format> {
        match self.list.iter().find(|f| f.id == id) {
            Some(f) => Ok(f),
            None => bail!(
                "formato {id} desconocido (los de pipeline/formats.json: {})",
                self.list
                    .iter()
                    .map(|f| f.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// Listas de Limitless que hay que mirar para los torneos del formato.
    pub fn sources(&self, id: &str) -> Vec<Source> {
        let Some(i) = self.list.iter().position(|f| f.id == id) else {
            return Vec::new();
        };
        let f = &self.list[i];
        if let Some(code) = &f.limitless {
            return vec![Source {
                code: code.clone(),
                since: None,
            }];
        }
        // Sin código propio: el del reglamento anterior y CUSTOM, desde que empieza.
        let mut sources = Vec::new();
        if let Some(code) = self.list[..i]
            .iter()
            .rev()
            .find_map(|g| g.limitless.clone())
        {
            sources.push(Source {
                code,
                since: f.start,
            });
        }
        sources.push(Source {
            code: CUSTOM.into(),
            since: f.start,
        });
        sources
    }

    /// Reglamento vigente en una fecha.
    pub fn at(&self, date: DateTime<Utc>) -> &Format {
        self.list
            .iter()
            .rev()
            .find(|f| f.start.is_none_or(|s| s <= date))
            .unwrap_or(&self.list[0])
    }

    /// Por qué el torneo no es del formato `id`, o `None` si lo es. No mira el número de
    /// jugadores ni las variantes (ver `limitless::exclusion_reason`).
    pub fn mismatch(&self, t: &Tournament, id: &str) -> Option<String> {
        let code = t.format.as_deref().unwrap_or_default();
        if !self.sources(id).iter().any(|s| s.code == code) {
            return Some(format!("formato {:?}", t.format));
        }
        match regulation_in_name(&t.name) {
            Named::Several => return Some("el nombre menciona varias regulaciones".into()),
            Named::One(named) if named != id => {
                return Some(format!("el nombre indica otra regulación ({named})"));
            }
            Named::One(_) => return None,
            Named::None => {}
        }
        if code == CUSTOM {
            return Some("CUSTOM sin la regulación en el nombre".into());
        }
        match t.date() {
            Some(date) if self.at(date).id != id => {
                Some(format!("por la fecha es de {}", self.at(date).id))
            }
            _ => None,
        }
    }
}

enum Named {
    None,
    One(String),
    Several,
}

fn regulation_in_name(name: &str) -> Named {
    let mut found: Option<char> = None;
    for cap in REGULATION_IN_NAME.captures_iter(name) {
        let letter = cap
            .get(1)
            .or_else(|| cap.get(2))
            .and_then(|m| m.as_str().chars().next())
            .map(|c| c.to_ascii_uppercase());
        match (found, letter) {
            (_, None) => {}
            (None, Some(l)) => found = Some(l),
            (Some(f), Some(l)) if f != l => return Named::Several,
            _ => {}
        }
    }
    found.map_or(Named::None, |l| Named::One(format!("M-{l}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn formats() -> Formats {
        let date = |s: &str| Some(s.parse::<DateTime<Utc>>().unwrap());
        Formats::new(vec![
            Format {
                id: "M-B".into(),
                start: None,
                limitless: Some("M-B".into()),
            },
            Format {
                id: "M-C".into(),
                start: date("2026-09-09T02:00:00Z"),
                limitless: Some("M-C".into()),
            },
            Format {
                id: "M-D".into(),
                start: date("2026-12-02T02:00:00Z"),
                limitless: None,
            },
        ])
        .unwrap()
    }

    fn tournament(name: &str, code: &str, date: &str) -> Tournament {
        Tournament {
            id: "x".into(),
            name: name.into(),
            date: format!("{date}T18:00:00.000Z"),
            format: Some(code.into()),
            players: 32,
        }
    }

    #[test]
    fn new_regulation_without_limitless_code_takes_old_code_and_custom() {
        let f = formats();
        let since = f.get("M-D").unwrap().start;
        assert_eq!(
            f.sources("M-D"),
            vec![
                Source {
                    code: "M-C".into(),
                    since
                },
                Source {
                    code: CUSTOM.into(),
                    since
                },
            ]
        );
        assert_eq!(
            f.sources("M-C"),
            vec![Source {
                code: "M-C".into(),
                since: None
            }]
        );
    }

    #[test]
    fn assigns_tournaments_by_name_then_by_date() {
        let f = formats();
        let is = |t: &Tournament, id: &str| f.mismatch(t, id).is_none();

        // Etiquetado M-C, pero ya en M-D: por la fecha.
        let late = tournament("Off Meta Fight Club #15", "M-C", "2026-12-17");
        assert!(is(&late, "M-D") && !is(&late, "M-C"));
        // Por el nombre, en sus distintas formas.
        for name in [
            "Alpensee Tour (Reg M-D) #88",
            "VGC Trainer School; champions M/D #2",
            "Circuito VGC #10 REG MD",
        ] {
            let t = tournament(name, "M-C", "2026-12-16");
            assert!(is(&t, "M-D") && !is(&t, "M-C"), "{name}");
        }
        // Un torneo de M-C rezagado sigue siendo de M-C.
        let old = tournament("Last Reg M-C Cup", "M-C", "2026-12-03");
        assert!(is(&old, "M-C") && !is(&old, "M-D"));
        // Antes del cambio, M-C.
        let before = tournament("Weekly", "M-C", "2026-11-20");
        assert!(is(&before, "M-C") && !is(&before, "M-D"));
        // CUSTOM solo si el nombre lo dice.
        assert!(is(
            &tournament("Weekly - Reg M-D", CUSTOM, "2026-12-17"),
            "M-D"
        ));
        assert!(!is(
            &tournament("Underdog Cup - Banlist", CUSTOM, "2026-12-17"),
            "M-D"
        ));
        // Un código de otro reglamento no cuenta para M-C.
        assert!(!is(&tournament("Weekly", "M-B", "2026-10-01"), "M-C"));
        // Varias regulaciones en el nombre: no se sabe.
        assert!(!is(
            &tournament("From M-C to M-D", "M-C", "2026-12-03"),
            "M-D"
        ));
        // "M-C" dentro de otra palabra no es una regulación.
        assert!(is(
            &tournament("Gym-M-Cup weekly", "M-C", "2026-10-01"),
            "M-C"
        ));
    }

    #[test]
    fn rejects_unordered_config() {
        let mut list = formats().list;
        list.swap(1, 2);
        assert!(Formats::new(list).is_err());
    }
}
