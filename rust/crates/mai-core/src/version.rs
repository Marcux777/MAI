//! Versão `X.Y.Z` da MAI, decisão da oferta de atualização e texto das novidades (SPEC-UPD R3b, R4).
//!
//! Puro: sem I/O, sem relógio e sem ambiente. Quem lê a rede e o disco fica fora do núcleo.

use std::fmt;

use unicode_general_category::{get_general_category, GeneralCategory};

/// Versão `X.Y.Z`, só dígitos ASCII, sem zeros à esquerda, sem sufixo (`-beta`, `+build`) e com cada número
/// até `u32::MAX`. A ordem é a numérica, componente a componente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// `None` para qualquer coisa fora da forma estrita.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let (major, minor, patch) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major: component(major)?, minor: component(minor)?, patch: component(patch)? })
    }

    /// Tag de release: `v` e depois uma versão estrita.
    pub fn parse_tag(tag: &str) -> Option<Self> {
        Self::parse(tag.strip_prefix('v')?)
    }
}

fn component(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    text.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Por que uma versão assinada e válida não vira oferta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferRefusal {
    /// A versão do manifesto não é a da tag: um manifesto antigo servido sob uma tag nova (A1).
    TagMismatch,
    /// Igual ou mais antiga que a em uso: sem *downgrade* pela interface.
    NotNewer,
    /// A pessoa pediu para pular exatamente esta versão.
    Skipped,
}

/// Decide a oferta: o manifesto tem de ser da tag e mais novo que a versão em uso, e não pulado.
pub fn decide_offer(
    current: Version,
    tag: Version,
    manifest: Version,
    skipped: Option<Version>,
) -> Result<(), OfferRefusal> {
    if manifest != tag {
        return Err(OfferRefusal::TagMismatch);
    }
    if manifest <= current {
        return Err(OfferRefusal::NotNewer);
    }
    if skipped == Some(manifest) {
        return Err(OfferRefusal::Skipped);
    }
    Ok(())
}

pub const NOTES_MAX_CHARS: usize = 600;
pub const NOTES_MAX_LINES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesError {
    TooLong,
    TooManyLines,
    /// Controle (Cc, salvo `\n`), formato (Cf, como os de direção de texto) ou separador U+2028/U+2029.
    ForbiddenChar(char),
}

/// Novidades que a tela mostra: texto puro, até 600 caracteres e 8 linhas, sem controle, sem caracteres de
/// formato (que reordenam ou escondem texto) e sem separadores de linha ou parágrafo do Unicode.
pub fn validate_notes(notes: &str) -> Result<(), NotesError> {
    if notes.chars().count() > NOTES_MAX_CHARS {
        return Err(NotesError::TooLong);
    }
    if notes.split('\n').count() > NOTES_MAX_LINES {
        return Err(NotesError::TooManyLines);
    }
    for c in notes.chars() {
        let forbidden = c != '\n'
            && matches!(
                get_general_category(c),
                GeneralCategory::Control
                    | GeneralCategory::Format
                    | GeneralCategory::LineSeparator
                    | GeneralCategory::ParagraphSeparator
            );
        if forbidden {
            return Err(NotesError::ForbiddenChar(c));
        }
    }
    Ok(())
}
