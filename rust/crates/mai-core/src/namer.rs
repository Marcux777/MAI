use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const SAFE_TEMPLATE: &str = "{author_last}/{title}.{ext}";
pub const MAX_SEGMENT_BYTES: usize = 255;

const ALLOWED_KEYS: &[&str] = &[
    "title",
    "author",
    "author_last",
    "year",
    "isbn13",
    "format",
    "ext",
    "series",
    "series_index",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TemplateError {
    #[error("template absoluto não é permitido")]
    AbsolutePathNotAllowed,
    #[error("segmento estrutural '.' ou '..' não é permitido no template")]
    RelativeTraversalNotAllowed,
    #[error("escapes '{{{{' ou '}}}}' não são permitidos no template")]
    EscapedBracesNotAllowed,
    #[error("chaves não pareadas no template")]
    UnmatchedBrace,
    #[error("chave de template inválida ou não suportada: '{0}'")]
    InvalidKey(String),
    #[error("template resultou em caminho vazio")]
    EmptyDestination,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Literal(String),
    Placeholder(String),
}

/// Sanitizes a path segment using NFKD -> ASCII, stripping `< > : \ | ? *`,
/// replacing `/` with `-`, collapsing `[\s_]+` into `_`, and trimming `.`/`_`.
pub fn slugify(value: &str) -> String {
    let ascii: String = value
        .nfkd()
        .filter(|ch| ch.is_ascii())
        .filter(|ch| !matches!(ch, '<' | '>' | ':' | '\\' | '|' | '?' | '*'))
        .map(|ch| if ch == '/' { '-' } else { ch })
        .collect();

    let trimmed = ascii.trim();
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut in_sep = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_whitespace() || ch == '_' {
            if !in_sep {
                collapsed.push('_');
                in_sep = true;
            }
        } else {
            collapsed.push(ch);
            in_sep = false;
        }
    }

    let cleaned = collapsed.trim_matches(|c| c == '.' || c == '_');
    if cleaned.is_empty() {
        "sem_nome".to_string()
    } else {
        cleaned.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_context(
    edition_title: Option<&str>,
    work_title: Option<&str>,
    file_path: &str,
    file_ext: Option<&str>,
    edition_format: Option<&str>,
    pub_year: Option<i32>,
    authors: &[String],
    identifiers: &[(String, String)],
) -> BTreeMap<String, String> {
    let file_p = Path::new(file_path);
    let stem = file_p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sem_nome");
    let title = edition_title
        .filter(|s| !s.is_empty())
        .or_else(|| work_title.filter(|s| !s.is_empty()))
        .unwrap_or(stem);

    let primary_author = authors
        .first()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Desconhecido");
    let author_last = primary_author
        .split_whitespace()
        .last()
        .unwrap_or("autor");

    let isbn13 = identifiers
        .iter()
        .find(|(scheme, _)| scheme.eq_ignore_ascii_case("ISBN13"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();

    let path_ext = file_p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let ext = file_ext
        .filter(|s| !s.is_empty())
        .unwrap_or(path_ext)
        .trim_start_matches('.')
        .to_lowercase();

    let format = edition_format
        .filter(|s| !s.is_empty())
        .or_else(|| file_ext.filter(|s| !s.is_empty()))
        .unwrap_or("")
        .to_uppercase();

    let mut ctx = BTreeMap::new();
    ctx.insert("title".to_string(), title.to_string());
    ctx.insert("author".to_string(), primary_author.to_string());
    ctx.insert("author_last".to_string(), author_last.to_string());
    ctx.insert(
        "year".to_string(),
        pub_year.map(|y| y.to_string()).unwrap_or_default(),
    );
    ctx.insert("isbn13".to_string(), isbn13);
    ctx.insert("format".to_string(), format);
    ctx.insert("ext".to_string(), ext);
    ctx.insert("series".to_string(), String::new());
    ctx.insert("series_index".to_string(), String::new());
    ctx
}

fn parse_template(template: &str) -> Result<Vec<Vec<Token>>, TemplateError> {
    let effective = if template.is_empty() {
        SAFE_TEMPLATE
    } else {
        template
    };

    if effective.starts_with('/') {
        return Err(TemplateError::AbsolutePathNotAllowed);
    }

    let mut segments = Vec::new();
    for raw_seg in effective.split('/') {
        if raw_seg == "." || raw_seg == ".." {
            return Err(TemplateError::RelativeTraversalNotAllowed);
        }
        let tokens = parse_segment(raw_seg)?;
        segments.push(tokens);
    }
    Ok(segments)
}

pub fn validate_template_syntax(template: &str) -> Result<(), TemplateError> {
    parse_template(template).map(|_| ())
}

fn parse_segment(seg: &str) -> Result<Vec<Token>, TemplateError> {
    let mut tokens = Vec::new();
    let mut lit = String::new();
    let mut chars = seg.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                if chars.peek() == Some(&'{') {
                    return Err(TemplateError::EscapedBracesNotAllowed);
                }
                if !lit.is_empty() {
                    tokens.push(Token::Literal(std::mem::take(&mut lit)));
                }
                let mut key = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '}' {
                        closed = true;
                        break;
                    }
                    if inner == '{' {
                        return Err(TemplateError::UnmatchedBrace);
                    }
                    key.push(inner);
                }
                if !closed {
                    return Err(TemplateError::UnmatchedBrace);
                }
                if key.is_empty()
                    || key.contains(':')
                    || key.contains('!')
                    || key.chars().all(|c| c.is_ascii_digit())
                    || !ALLOWED_KEYS.contains(&key.as_str())
                {
                    return Err(TemplateError::InvalidKey(key));
                }
                tokens.push(Token::Placeholder(key));
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    return Err(TemplateError::EscapedBracesNotAllowed);
                }
                return Err(TemplateError::UnmatchedBrace);
            }
            other => lit.push(other),
        }
    }

    if !lit.is_empty() {
        tokens.push(Token::Literal(lit));
    }
    Ok(tokens)
}

fn truncate_segment(seg: String, max_bytes: usize, preserve_ext: Option<&str>) -> String {
    if seg.len() <= max_bytes {
        return seg;
    }

    if let Some(ext) = preserve_ext.filter(|e| !e.is_empty()) {
        let suffix = format!(".{ext}");
        if seg.ends_with(&suffix) && suffix.len() < max_bytes {
            let prefix_limit = max_bytes - suffix.len();
            let prefix = &seg[..seg.len() - suffix.len()];
            let mut end = prefix_limit.min(prefix.len());
            while end > 0 && !prefix.is_char_boundary(end) {
                end -= 1;
            }
            let truncated_prefix = prefix[..end].trim_end_matches(['.', '_']);
            let base = if truncated_prefix.is_empty() {
                "sem_nome"
            } else {
                truncated_prefix
            };
            let mut out = format!("{base}{suffix}");
            if out.len() <= max_bytes {
                return out;
            }
            out.truncate(max_bytes);
            return out;
        }
    }

    let mut end = max_bytes.min(seg.len());
    while end > 0 && !seg.is_char_boundary(end) {
        end -= 1;
    }
    let trimmed = seg[..end].trim_end_matches(['.', '_']);
    if trimmed.is_empty() {
        "sem_nome".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn render_destination(
    template: &str,
    context: &BTreeMap<String, String>,
) -> Result<PathBuf, TemplateError> {
    let parsed_segments = parse_template(template)?;
    let ext = context.get("ext").map(|s| s.as_str()).filter(|s| !s.is_empty());

    let mut rendered_parts: Vec<String> = Vec::new();
    for seg_tokens in parsed_segments {
        let mut raw = String::new();
        for token in seg_tokens {
            match token {
                Token::Literal(s) => raw.push_str(&s),
                Token::Placeholder(k) => {
                    if let Some(v) = context.get(&k) {
                        if !v.is_empty() {
                            raw.push_str(&slugify(v));
                        }
                    }
                }
            }
        }
        if raw.is_empty() {
            continue;
        }
        rendered_parts.push(slugify(&raw));
    }

    if rendered_parts.is_empty() {
        return Err(TemplateError::EmptyDestination);
    }

    let last_idx = rendered_parts.len() - 1;
    let mut path = PathBuf::new();
    for (idx, part) in rendered_parts.into_iter().enumerate() {
        let bounded = if idx == last_idx {
            truncate_segment(part, MAX_SEGMENT_BYTES, ext)
        } else {
            truncate_segment(part, MAX_SEGMENT_BYTES, None)
        };
        path.push(bounded);
    }

    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{render_destination, slugify, TemplateError, MAX_SEGMENT_BYTES};

    fn ctx(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn slugify_matches_python_vectors() {
        assert_eq!(slugify("José Saramago"), "Jose_Saramago");
        assert_eq!(slugify("C++ / C#"), "C++_-_C#");
        assert_eq!(slugify(".."), "sem_nome");
        assert_eq!(slugify("Dune: Messiah"), "Dune_Messiah");
        assert_eq!(slugify("   "), "sem_nome");
    }

    #[test]
    fn render_destination_handles_valid_and_metadata_dotdot() {
        let c1 = ctx(&[("author_last", "Herbert"), ("title", ".."), ("ext", "epub")]);
        assert_eq!(
            render_destination("{author_last}/{title}.{ext}", &c1).unwrap(),
            PathBuf::from("Herbert/sem_nome.epub")
        );

        let c2 = ctx(&[
            ("author_last", "Herbert"),
            ("title", "Dune: Messiah"),
            ("ext", "epub"),
        ]);
        assert_eq!(
            render_destination("{author_last}/{title}.{ext}", &c2).unwrap(),
            PathBuf::from("Herbert/Dune_Messiah.epub")
        );

        assert_eq!(
            render_destination("", &c2).unwrap(),
            PathBuf::from("Herbert/Dune_Messiah.epub")
        );
    }

    #[test]
    fn render_destination_rejects_invalid_templates() {
        let c = ctx(&[("title", "Dune"), ("ext", "epub")]);
        assert_eq!(
            render_destination("../{title}", &c),
            Err(TemplateError::RelativeTraversalNotAllowed)
        );
        assert_eq!(
            render_destination("./{title}", &c),
            Err(TemplateError::RelativeTraversalNotAllowed)
        );
        assert_eq!(
            render_destination("/{title}", &c),
            Err(TemplateError::AbsolutePathNotAllowed)
        );
        assert!(matches!(
            render_destination("{unknown}", &c),
            Err(TemplateError::InvalidKey(_))
        ));
        assert!(matches!(
            render_destination("{0}", &c),
            Err(TemplateError::InvalidKey(_))
        ));
        assert!(matches!(
            render_destination("{title:.10}", &c),
            Err(TemplateError::InvalidKey(_))
        ));
        assert!(matches!(
            render_destination("{title!r}", &c),
            Err(TemplateError::InvalidKey(_))
        ));
        assert_eq!(
            render_destination("{{ok}}", &c),
            Err(TemplateError::EscapedBracesNotAllowed)
        );
        assert_eq!(
            render_destination("{title", &c),
            Err(TemplateError::UnmatchedBrace)
        );
        assert_eq!(
            render_destination("title}", &c),
            Err(TemplateError::UnmatchedBrace)
        );
    }

    #[test]
    fn render_destination_truncates_segment_preserving_extension() {
        let long_title = "a".repeat(300);
        let c = ctx(&[
            ("author_last", "Author"),
            ("title", &long_title),
            ("ext", "epub"),
        ]);
        let rendered = render_destination("{author_last}/{title}.{ext}", &c).unwrap();
        let file_name = rendered.file_name().unwrap().to_str().unwrap();
        assert!(file_name.len() <= MAX_SEGMENT_BYTES);
        assert!(file_name.ends_with(".epub"));
    }
}
