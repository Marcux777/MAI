//! Status de leitura de uma edição (RF-EST-01 do documento de requisitos).
//!
//! Código puro: sem banco, sem tela. Os outros crates convertem de e para este tipo.

use serde::{Deserialize, Serialize};

/// Idioma da interface: português (padrão atual do app) ou inglês.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLanguage {
    #[default]
    Pt,
    En,
}

impl UiLanguage {
    pub const ALL: [UiLanguage; 2] = [UiLanguage::Pt, UiLanguage::En];

    /// Código estável para configuração e JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            UiLanguage::Pt => "pt",
            UiLanguage::En => "en",
        }
    }

    /// Lê um código de idioma (`pt`, `pt-BR`, `en`, `en-US`). Qualquer outro devolve `None`.
    pub fn parse(code: &str) -> Option<UiLanguage> {
        match code {
            "pt" | "pt-BR" | "pt_BR" => Some(UiLanguage::Pt),
            "en" | "en-US" | "en_US" => Some(UiLanguage::En),
            _ => None,
        }
    }
}

/// Os cinco status de leitura. Um valor fora desta lista não compila.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingStatus {
    WantToRead,
    Reading,
    Read,
    Paused,
    Abandoned,
}

impl ReadingStatus {
    /// Todos os status, na ordem em que aparecem na interface.
    pub const ALL: [ReadingStatus; 5] = [
        ReadingStatus::WantToRead,
        ReadingStatus::Reading,
        ReadingStatus::Read,
        ReadingStatus::Paused,
        ReadingStatus::Abandoned,
    ];

    /// Código estável para guardar no banco e no JSON. Nunca mude um código já gravado.
    pub fn as_str(self) -> &'static str {
        match self {
            ReadingStatus::WantToRead => "want_to_read",
            ReadingStatus::Reading => "reading",
            ReadingStatus::Read => "read",
            ReadingStatus::Paused => "paused",
            ReadingStatus::Abandoned => "abandoned",
        }
    }

    /// Lê um código gravado por `as_str`. Qualquer outro texto devolve `None`.
    pub fn parse(code: &str) -> Option<ReadingStatus> {
        ReadingStatus::ALL
            .into_iter()
            .find(|status| status.as_str() == code)
    }

    /// Converte o `read_status` antigo do banco (`unread`/`read`) ou um código atual.
    /// Livro não lido vira "quero ler" (decisão da usuária, 30/11/2026).
    pub fn from_legacy(code: &str) -> Option<ReadingStatus> {
        match code {
            "unread" => Some(ReadingStatus::WantToRead),
            other => ReadingStatus::parse(other),
        }
    }

    /// Nome mostrado na interface no idioma escolhido (`Pt` ou `En`).
    pub fn label(self, lang: UiLanguage) -> &'static str {
        match lang {
            UiLanguage::Pt => match self {
                ReadingStatus::WantToRead => "Quero ler",
                ReadingStatus::Reading => "Lendo",
                ReadingStatus::Read => "Lido",
                ReadingStatus::Paused => "Pausado",
                ReadingStatus::Abandoned => "Abandonado",
            },
            UiLanguage::En => match self {
                ReadingStatus::WantToRead => "Want to read",
                ReadingStatus::Reading => "Reading",
                ReadingStatus::Read => "Read",
                ReadingStatus::Paused => "Paused",
                ReadingStatus::Abandoned => "Abandoned",
            },
        }
    }

    /// Leitura que ainda não terminou. Não há limite: podem existir várias ao mesmo tempo (RN-01).
    pub fn is_in_progress(self) -> bool {
        matches!(self, ReadingStatus::Reading | ReadingStatus::Paused)
    }
}

/// Uma leitura de uma edição (RF-EST-03 e RF-EST-04 do documento de requisitos).
///
/// Código puro: as datas e a página são dados que o chamador passa, nunca lidos do
/// relógio aqui. A data é texto ISO-8601 (`AAAA-MM-DD`) para ordenar como o resto do
/// domínio (ver `BookRow::added_at`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    /// Edição a que esta leitura pertence.
    pub edition_id: i64,
    /// Ordem da leitura na mesma edição: 1 = primeira leitura, 2+ = releituras (RN-04).
    /// Uma edição nunca tem duas leituras com o mesmo número.
    pub number: i32,
    pub status: ReadingStatus,
    /// Data de início (`AAAA-MM-DD`) ou `None` se ainda não começou.
    pub started_on: Option<String>,
    /// Data de término (`AAAA-MM-DD`) ou `None` enquanto não terminou.
    pub finished_on: Option<String>,
    /// Página onde parou (1-based), útil para `paused`/`abandoned`, ou `None`.
    pub stopped_at_page: Option<i32>,
    /// Página atual, independente da página de pausa/abandono.
    #[serde(default)]
    pub current_page: Option<i32>,
    /// Progresso em porcentagem
    #[serde(default)]
    pub progress_percentage: Option<i32>,
}

impl Reading {
    /// Leitura ainda em andamento (`reading` ou `paused`, RN-01).
    pub fn is_in_progress(&self) -> bool {
        self.status.is_in_progress()
    }
}

/// Status do livro a partir das leituras de uma edição: é o status da leitura mais
/// recente (RN-02). "Mais recente" = a de maior `number`, porque cada nova leitura
/// (ou releitura) recebe um número maior que todas as anteriores. Sem leituras,
/// devolve `None` (o chamador trata como "quero ler").
pub fn book_status(readings: &[Reading]) -> Option<ReadingStatus> {
    most_recent(readings).map(|r| r.status)
}

/// A leitura mais recente de uma edição (maior `number`). Em empate de número,
/// devolve a última do slice. `None` se não há leituras.
pub fn most_recent(readings: &[Reading]) -> Option<&Reading> {
    readings
        .iter()
        .reduce(|best, r| if r.number >= best.number { r } else { best })
}

/// Número a usar numa nova leitura/releitura da edição (RN-04): um a mais que o
/// maior número já existente, ou 1 se for a primeira leitura. `None` se o maior número
/// já for `i32::MAX` (só acontece com um banco editado por fora).
pub fn next_reread_number(readings: &[Reading]) -> Option<i32> {
    match readings.iter().map(|r| r.number).max() {
        None => Some(1),
        Some(n) => n.checked_add(1),
    }
}

/// Quantas leituras da edição estão em andamento (RN-01: pode ser mais de uma).
pub fn in_progress_count(readings: &[Reading]) -> usize {
    readings.iter().filter(|r| r.is_in_progress()).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn legacy_json_defaults_progress_and_rejects_fractional_values() {
        let old = r#"{"edition_id":1,"number":1,"status":"reading","started_on":null,"finished_on":null,"stopped_at_page":null}"#;
        let r: Reading = serde_json::from_str(old).unwrap();
        assert_eq!((r.current_page, r.progress_percentage), (None, None));
        for field in ["current_page", "progress_percentage"] {
            for bad in ["1.5", "2147483648"] {
                let mut json: serde_json::Value = serde_json::from_str(old).unwrap();
                json[field] = serde_json::from_str(bad).unwrap();
                assert!(serde_json::from_value::<Reading>(json).is_err());
            }
        }
    }

    #[test]
    fn every_status_round_trips_through_its_code() {
        for status in ReadingStatus::ALL {
            assert_eq!(ReadingStatus::parse(status.as_str()), Some(status));
        }
    }

    #[test]
    fn codes_and_labels_are_unique_in_both_languages() {
        let codes: HashSet<_> = ReadingStatus::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(codes.len(), 5);
        for lang in UiLanguage::ALL {
            let labels: HashSet<_> = ReadingStatus::ALL.iter().map(|s| s.label(lang)).collect();
            assert_eq!(labels.len(), 5);
        }
        assert_eq!(ReadingStatus::WantToRead.label(UiLanguage::Pt), "Quero ler");
        assert_eq!(
            ReadingStatus::WantToRead.label(UiLanguage::En),
            "Want to read"
        );
    }

    #[test]
    fn ui_language_round_trips_and_defaults_to_pt() {
        assert_eq!(UiLanguage::default(), UiLanguage::Pt);
        for lang in UiLanguage::ALL {
            assert_eq!(UiLanguage::parse(lang.as_str()), Some(lang));
        }
        assert_eq!(UiLanguage::parse("pt-BR"), Some(UiLanguage::Pt));
        assert_eq!(UiLanguage::parse("en-US"), Some(UiLanguage::En));
        assert_eq!(UiLanguage::parse("es"), None);
    }

    #[test]
    fn unknown_codes_are_rejected() {
        for code in ["", "unread", "Read", "READING", "lendo", " read", "read "] {
            assert_eq!(ReadingStatus::parse(code), None, "{code:?}");
        }
    }

    #[test]
    fn legacy_codes_map_to_the_new_statuses() {
        assert_eq!(
            ReadingStatus::from_legacy("unread"),
            Some(ReadingStatus::WantToRead)
        );
        assert_eq!(
            ReadingStatus::from_legacy("read"),
            Some(ReadingStatus::Read)
        );
        assert_eq!(
            ReadingStatus::from_legacy("paused"),
            Some(ReadingStatus::Paused)
        );
        assert_eq!(ReadingStatus::from_legacy("lido"), None);
    }

    #[test]
    fn json_uses_the_same_codes_as_the_database() {
        for status in ReadingStatus::ALL {
            let json = serde_json::to_string(&status).unwrap();
            assert_eq!(json, format!("\"{}\"", status.as_str()));
            let back: ReadingStatus = serde_json::from_str(&json).unwrap();
            assert_eq!(back, status);
        }
    }

    #[test]
    fn only_reading_and_paused_are_in_progress() {
        let in_progress: Vec<_> = ReadingStatus::ALL
            .into_iter()
            .filter(|s| s.is_in_progress())
            .collect();
        assert_eq!(in_progress, [ReadingStatus::Reading, ReadingStatus::Paused]);
    }

    fn reading(number: i32, status: ReadingStatus) -> Reading {
        Reading {
            edition_id: 1,
            number,
            status,
            started_on: None,
            finished_on: None,
            stopped_at_page: None,
            current_page: None,
            progress_percentage: None,
        }
    }

    #[test]
    fn no_readings_means_no_status() {
        assert_eq!(book_status(&[]), None);
        assert_eq!(most_recent(&[]), None);
    }

    #[test]
    fn book_status_follows_the_most_recent_reading() {
        // Releitura (número 2) em andamento manda sobre a primeira, já lida (RN-02).
        let readings = [
            reading(1, ReadingStatus::Read),
            reading(2, ReadingStatus::Reading),
        ];
        assert_eq!(book_status(&readings), Some(ReadingStatus::Reading));
        assert_eq!(most_recent(&readings).unwrap().number, 2);
    }

    #[test]
    fn most_recent_ignores_slice_order() {
        // A ordem no slice não importa: vale o maior número.
        let readings = [
            reading(3, ReadingStatus::Abandoned),
            reading(1, ReadingStatus::Read),
            reading(2, ReadingStatus::Paused),
        ];
        assert_eq!(book_status(&readings), Some(ReadingStatus::Abandoned));
    }

    #[test]
    fn rereads_get_the_next_number() {
        assert_eq!(next_reread_number(&[]), Some(1));
        let readings = [
            reading(1, ReadingStatus::Read),
            reading(2, ReadingStatus::Read),
        ];
        assert_eq!(next_reread_number(&readings), Some(3));
    }

    #[test]
    fn reread_number_does_not_overflow() {
        let readings = [reading(i32::MAX, ReadingStatus::Read)];
        assert_eq!(next_reread_number(&readings), None);
    }

    #[test]
    fn several_readings_can_be_in_progress_at_once() {
        // RN-01: sem limite de leituras em andamento (reading + paused contam).
        let readings = [
            reading(1, ReadingStatus::Reading),
            reading(2, ReadingStatus::Paused),
            reading(3, ReadingStatus::Read),
        ];
        assert_eq!(in_progress_count(&readings), 2);
    }

    #[test]
    fn reading_round_trips_through_json() {
        let r = Reading {
            edition_id: 42,
            number: 2,
            status: ReadingStatus::Paused,
            started_on: Some("2026-11-30".to_string()),
            finished_on: None,
            stopped_at_page: Some(118),
            current_page: None,
            progress_percentage: None,
        };
        let json = serde_json::to_string(&r).unwrap();
        let back: Reading = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
    }
}
