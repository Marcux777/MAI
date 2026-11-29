//! Nomes de arquivo recebidos de fora (envio pela API e importação pela interface).

/// Tamanho máximo do nome saneado (só ASCII: bytes e caracteres coincidem).
const MAX_NAME: usize = 180;

/// Nome seguro para a pasta de importação: só ASCII alfanumérico, `.`, `_` e `-`, sem `.`/`_` nas
/// pontas, até 180 caracteres. A extensão curta e alfanumérica é preservada, também quando o resto
/// do nome não tem nenhum caractere aproveitável (`книга.pdf` vira `upload.pdf`) ou é cortado.
pub fn upload_file_name(raw: &str) -> String {
    let replaced: String = raw
        .trim()
        .chars()
        .filter(|c| *c != '\0')
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let edge = |c: char| c == '.' || c == '_';
    let extension = replaced.rsplit_once('.').filter(|(_, ext)| {
        (1..=10).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let Some((stem, ext)) = extension else {
        let trimmed = replaced.trim_matches(edge);
        if trimmed.is_empty() {
            return "upload.bin".to_string();
        }
        return trimmed.chars().take(MAX_NAME).collect();
    };
    let stem = if stem.trim_matches(edge).is_empty() {
        "upload"
    } else {
        stem.trim_start_matches(edge)
    };
    let kept: String = stem.chars().take(MAX_NAME - ext.len() - 1).collect();
    format!("{kept}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::upload_file_name;

    #[test]
    fn names_that_were_already_right_do_not_change() {
        for (raw, expected) in [
            ("Meu Livro (1).pdf", "Meu_Livro__1_.pdf"),
            ("  duna.epub  ", "duna.epub"),
            ("_.rascunho_.mobi", "rascunho_.mobi"),
            ("a..pdf", "a..pdf"),
            ("Ficção – 2.pdf", "Fic__o___2.pdf"),
            ("livro.tar.gz", "livro.tar.gz"),
            ("sem-extensao", "sem-extensao"),
            ("ponto.", "ponto"),
            ("x.книга", "x"),
            ("a\0b.pdf", "ab.pdf"),
            ("", "upload.bin"),
            ("...", "upload.bin"),
            ("книга", "upload.bin"),
        ] {
            assert_eq!(upload_file_name(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn the_extension_survives_an_unusable_or_long_name() {
        for (raw, expected) in [
            ("книга.pdf", "upload.pdf"),
            ("книга.PDF", "upload.PDF"),
            ("本.epub", "upload.epub"),
            (".pdf", "upload.pdf"),
            ("___.mobi", "upload.mobi"),
        ] {
            assert_eq!(upload_file_name(raw), expected, "{raw:?}");
        }
        let long = upload_file_name(&format!("{}.epub", "a".repeat(300)));
        assert_eq!(long.len(), 180);
        assert_eq!(long, format!("{}.epub", "a".repeat(175)));
        // sem extensão curta, o corte continua simples
        assert_eq!(upload_file_name(&"b".repeat(300)), "b".repeat(180));
        let odd = upload_file_name(&format!("x.{}", "c".repeat(300)));
        assert_eq!(odd.len(), 180);
    }
}
