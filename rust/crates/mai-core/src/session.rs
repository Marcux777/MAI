//! Sessões manuais de leitura (RF-PRG-02). Nenhum relógio ou banco no domínio.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingSession {
    pub id: i64,
    pub edition_id: i64,
    pub reading_number: i32,
    /// Data local escolhida pela pessoa, em `AAAA-MM-DD`.
    pub date: String,
    /// Páginas em base zero; a página final atualiza o progresso da leitura.
    pub start_page: i32,
    pub end_page: i32,
    pub duration_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionError {
    #[error("invalid session date")]
    InvalidDate,
    #[error("session pages must be non-negative and ordered")]
    InvalidPages,
    #[error("session end page exceeds the known total")]
    BeyondTotal,
    #[error("session duration must be positive")]
    InvalidDuration,
}

pub fn validate_session(
    start_page: i32,
    end_page: i32,
    duration_seconds: i64,
    total: Option<i32>,
) -> Result<(), SessionError> {
    if start_page < 0 || end_page < start_page {
        return Err(SessionError::InvalidPages);
    }
    if total.filter(|n| *n > 0).is_some_and(|n| end_page > n) {
        return Err(SessionError::BeyondTotal);
    }
    if duration_seconds <= 0 {
        return Err(SessionError::InvalidDuration);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_order_total_and_duration_without_requiring_a_known_total() {
        assert_eq!(validate_session(0, 0, 60, None), Ok(()));
        assert_eq!(validate_session(10, 20, 1, Some(20)), Ok(()));
        assert_eq!(
            validate_session(-1, 10, 60, None),
            Err(SessionError::InvalidPages)
        );
        assert_eq!(
            validate_session(11, 10, 60, None),
            Err(SessionError::InvalidPages)
        );
        assert_eq!(
            validate_session(0, 21, 60, Some(20)),
            Err(SessionError::BeyondTotal)
        );
        assert_eq!(
            validate_session(0, 1, 0, None),
            Err(SessionError::InvalidDuration)
        );
    }
}
