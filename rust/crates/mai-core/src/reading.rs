//! Status de leitura de uma edição (RF-EST-01 do documento de requisitos).
//!
//! Código puro: sem banco, sem tela. Os outros crates convertem de e para este tipo.

use serde::{Deserialize, Serialize};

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

    /// Nome mostrado na interface.
    pub fn label(self) -> &'static str {
        match self {
            ReadingStatus::WantToRead => "Want to read",
            ReadingStatus::Reading => "Reading",
            ReadingStatus::Read => "Read",
            ReadingStatus::Paused => "Paused",
            ReadingStatus::Abandoned => "Abandoned",
        }
    }

    /// Leitura que ainda não terminou. Não há limite: podem existir várias ao mesmo tempo (RN-01).
    pub fn is_in_progress(self) -> bool {
        matches!(self, ReadingStatus::Reading | ReadingStatus::Paused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_status_round_trips_through_its_code() {
        for status in ReadingStatus::ALL {
            assert_eq!(ReadingStatus::parse(status.as_str()), Some(status));
        }
    }

    #[test]
    fn codes_and_labels_are_unique() {
        let codes: HashSet<_> = ReadingStatus::ALL.iter().map(|s| s.as_str()).collect();
        let labels: HashSet<_> = ReadingStatus::ALL.iter().map(|s| s.label()).collect();
        assert_eq!(codes.len(), 5);
        assert_eq!(labels.len(), 5);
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
}
