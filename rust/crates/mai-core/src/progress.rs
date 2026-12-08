//! RF-PRG-01: progresso de uma leitura. Valores derivados usam piso (nunca 100% antes do fim).
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProgressError {
    #[error("choose page or percentage, not both")]
    BothFormats,
    #[error("page must be non-negative")]
    NegativePage,
    #[error("page exceeds the known total")]
    BeyondTotal,
    #[error("percentage must be between 0 and 100")]
    InvalidPercentage,
}

/// Totais ausentes ou não positivos são desconhecidos; não impedem registrar progresso.
pub fn validate_progress(
    page: Option<i32>,
    percentage: Option<i32>,
    total: Option<i32>,
) -> Result<(), ProgressError> {
    if page.is_some() && percentage.is_some() {
        return Err(ProgressError::BothFormats);
    }
    if let Some(page) = page {
        if page < 0 {
            return Err(ProgressError::NegativePage);
        }
        if total.filter(|t| *t > 0).is_some_and(|t| page > t) {
            return Err(ProgressError::BeyondTotal);
        }
    }
    if percentage.is_some_and(|p| !(0..=100).contains(&p)) {
        return Err(ProgressError::InvalidPercentage);
    }
    Ok(())
}

/// Piso da porcentagem; i64 intermediário evita overflow. Sem total válido, não há estimativa.
pub fn percentage_from_page(page: Option<i32>, total: Option<i32>) -> Option<i32> {
    validate_progress(page, None, total).ok()?;
    let (page, total) = (page?, total.filter(|t| *t > 0)?);
    Some((i64::from(page) * 100 / i64::from(total)) as i32)
}

/// Página aproximada, arredondada para baixo. Nunca persiste o valor derivado.
pub fn page_from_percentage(percentage: Option<i32>, total: Option<i32>) -> Option<i32> {
    validate_progress(None, percentage, total).ok()?;
    let (percentage, total) = (percentage?, total.filter(|t| *t > 0)?);
    Some((i64::from(percentage) * i64::from(total) / 100) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_zero_bounds_and_mutual_exclusion() {
        for total in [None, Some(0), Some(-1), Some(100)] {
            assert_eq!(validate_progress(None, None, total), Ok(()));
            assert_eq!(validate_progress(Some(0), None, total), Ok(()));
            for p in [0, 100] {
                assert_eq!(validate_progress(None, Some(p), total), Ok(()));
            }
        }
        assert_eq!(
            validate_progress(Some(-1), None, None),
            Err(ProgressError::NegativePage)
        );
        assert_eq!(
            validate_progress(Some(101), None, Some(100)),
            Err(ProgressError::BeyondTotal)
        );
        assert_eq!(validate_progress(Some(100), None, Some(100)), Ok(()));
        assert_eq!(validate_progress(Some(i32::MAX), None, None), Ok(()));
        for p in [-1, 101, i32::MAX] {
            assert_eq!(
                validate_progress(None, Some(p), None),
                Err(ProgressError::InvalidPercentage)
            );
        }
        assert_eq!(
            validate_progress(Some(0), Some(0), None),
            Err(ProgressError::BothFormats)
        );
    }

    #[test]
    fn derived_values_use_floor_and_do_not_overflow() {
        assert_eq!(percentage_from_page(Some(2), Some(3)), Some(66));
        assert_eq!(
            percentage_from_page(Some(i32::MAX - 1), Some(i32::MAX)),
            Some(99)
        );
        assert_eq!(
            percentage_from_page(Some(i32::MAX), Some(i32::MAX)),
            Some(100)
        );
        assert_eq!(
            page_from_percentage(Some(100), Some(i32::MAX)),
            Some(i32::MAX)
        );
        assert_eq!(page_from_percentage(Some(50), Some(3)), Some(1));
        for total in [None, Some(0), Some(-1)] {
            assert_eq!(percentage_from_page(Some(0), total), None);
            assert_eq!(page_from_percentage(Some(50), total), None);
        }
        assert_eq!(percentage_from_page(None, Some(100)), None);
        assert_eq!(page_from_percentage(None, Some(100)), None);
        assert_eq!(percentage_from_page(Some(101), Some(100)), None);
        assert_eq!(page_from_percentage(Some(101), Some(100)), None);
    }
}
