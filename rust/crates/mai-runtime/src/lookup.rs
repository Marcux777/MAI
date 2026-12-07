//! A ordem da busca da interface (SPEC-META M3, M11): primeiro só os identificadores; sem aceite,
//! só título e primeiro autor. Cada pedido leva o mínimo e vai só a quem precisa dele.

use mai_core::domain::{Candidate, LocalMetadata, ReconcileOutcome, ScoredCandidate};
use mai_core::ids::{arxiv_of, doi_of, isbn_of, normalize_arxiv, normalize_doi, ARXIV_PREFIX, DOI_PREFIX};
use mai_core::isbn::isbn13;
use mai_core::matching::{reconcile, score_candidate_with};
use mai_core::ports::{MetadataProvider, PortError};
use mai_core::text::clean_remote;

const MAX_TITLE_CHARS: usize = 500;
const MAX_AUTHORS: usize = 50;
const MAX_NAME_CHARS: usize = 200;
const MAX_PAYLOAD_BYTES: usize = 32 * 1024;
const MAX_URL_CHARS: usize = 2000;

/// Quem pode parar a busca: consultado antes de cada pedido e avisado do resultado.
pub trait SearchGate {
    fn allows(&self, provider: &str) -> bool;
    fn report(&self, provider: &str, failure: Option<&PortError>);
}

pub struct SearchQuery<'a> {
    pub local: &'a LocalMetadata,
    pub provisional_title: bool,
    /// `false` quando o título é só o nome do arquivo e a busca é automática (D8).
    pub send_title: bool,
    pub is_pdf: bool,
}

pub struct SearchFound {
    pub outcome: ReconcileOutcome,
    /// Houve consulta e todos os provedores que deviam ser consultados responderam.
    pub complete: bool,
}

struct Round<'a> {
    providers: &'a [&'a dyn MetadataProvider],
    gate: &'a dyn SearchGate,
    query: &'a SearchQuery<'a>,
    scored: Vec<ScoredCandidate>,
    asked: usize,
    missed: bool,
}

impl Round<'_> {
    /// Devolve `Some(vazio?)` quando o provedor respondeu.
    fn ask(&mut self, provider: &dyn MetadataProvider, local: &LocalMetadata) -> Option<bool> {
        let name = provider.name();
        if !self.gate.allows(name) {
            self.missed = true;
            return None;
        }
        self.asked += 1;
        match provider.search(local) {
            Ok(candidates) => {
                self.gate.report(name, None);
                let empty = candidates.is_empty();
                for mut candidate in candidates {
                    sanitize_candidate(&mut candidate);
                    let (score, title_sim, author_sim) =
                        score_candidate_with(self.query.local, &candidate, self.query.provisional_title);
                    self.scored.push(ScoredCandidate { stage: "search".to_string(), candidate, score, title_sim, author_sim });
                }
                Some(empty)
            }
            Err(error) => {
                self.gate.report(name, Some(&error));
                self.missed = true;
                None
            }
        }
    }

    fn by_identifier(&mut self) {
        let identifiers = &self.query.local.identifiers;
        let (isbn, doi, arxiv) = (isbn_of(identifiers), doi_of(identifiers), arxiv_of(identifiers));
        let only = LocalMetadata {
            title: None,
            authors: Vec::new(),
            identifiers: [
                isbn.clone(),
                doi.as_ref().map(|d| format!("{DOI_PREFIX}{d}")),
                arxiv.as_ref().map(|a| format!("{ARXIV_PREFIX}{a}")),
            ]
            .into_iter()
            .flatten()
            .collect(),
            language: None,
            year: None,
            pages: None,
        };
        if only.identifiers.is_empty() {
            return;
        }
        let mut doi_not_in_crossref = false;
        for &provider in self.providers {
            let wanted = match provider.name() {
                "crossref" => doi.is_some(),
                "datacite" => arxiv.is_some() || (doi.is_some() && doi_not_in_crossref),
                "openlibrary" | "google_books" | "bookbrainz" => isbn.is_some(),
                "openalex" => false,
                _ => true,
            };
            if !wanted {
                continue;
            }
            let answer = self.ask(provider, &only);
            if provider.name() == "crossref" {
                doi_not_in_crossref = answer == Some(true);
            }
            // Um identificador que já dá 1,0 encerra: nada mais sai da máquina.
            if self.scored.iter().any(|s| s.score >= 1.0) {
                return;
            }
        }
    }

    fn by_title(&mut self) {
        let local = self.query.local;
        let Some(title) = local.title.as_ref().filter(|t| self.query.send_title && !t.trim().is_empty()) else {
            return;
        };
        let without_identifiers = isbn_of(&local.identifiers).is_none()
            && doi_of(&local.identifiers).is_none()
            && arxiv_of(&local.identifiers).is_none();
        let only = LocalMetadata {
            title: Some(title.clone()),
            authors: local.authors.iter().take(1).cloned().collect(),
            identifiers: Vec::new(),
            language: None,
            year: None,
            pages: None,
        };
        for &provider in self.providers {
            let wanted = match provider.name() {
                "crossref" | "datacite" | "bookbrainz" => false,
                "openalex" => self.query.is_pdf && without_identifiers,
                _ => true,
            };
            if wanted {
                self.ask(provider, &only);
            }
        }
    }
}

pub fn search_catalogs(
    providers: &[&dyn MetadataProvider],
    query: &SearchQuery<'_>,
    gate: &dyn SearchGate,
) -> SearchFound {
    let mut round = Round { providers, gate, query, scored: Vec::new(), asked: 0, missed: false };
    round.by_identifier();
    if reconcile(round.scored.clone()).chosen.is_none() {
        round.by_title();
    }
    let complete = round.asked > 0 && !round.missed;
    let mut outcome = reconcile(round.scored);
    // O OpenAlex só é consultado pelo título e chama livros de "article": o resultado dele vai para a
    // revisão e nunca é gravado sozinho.
    if outcome.chosen.as_ref().is_some_and(|c| c.source == "openalex") {
        outcome.chosen = None;
        outcome.needs_review = true;
    }
    SearchFound { complete, outcome }
}

fn cleaned(value: Option<String>, max_chars: usize) -> Option<String> {
    value.map(|v| clean_remote(&v, max_chars, false)).filter(|v| !v.is_empty())
}

fn cleaned_list(values: &[String], max_items: usize) -> Vec<String> {
    values
        .iter()
        .map(|v| clean_remote(v, MAX_NAME_CHARS, false))
        .filter(|v| !v.is_empty())
        .take(max_items)
        .collect()
}

/// Um identificador da resposta só é gravado se passar pela mesma validação dos do arquivo.
fn checked_id(scheme: &str, value: &str) -> Option<String> {
    match scheme {
        "ISBN13" | "ISBN10" => isbn13(value).map(|_| value.to_string()),
        "DOI" => normalize_doi(value),
        "ARXIV" => normalize_arxiv(value),
        _ => cleaned(Some(value.to_string()), MAX_NAME_CHARS),
    }
}

/// Cortes e limpeza do que vem dos provedores (M4).
fn sanitize_candidate(candidate: &mut Candidate) {
    candidate.title = cleaned(candidate.title.take(), MAX_TITLE_CHARS);
    candidate.publisher = cleaned(candidate.publisher.take(), MAX_TITLE_CHARS);
    candidate.language = cleaned(candidate.language.take(), MAX_NAME_CHARS);
    candidate.series = cleaned(candidate.series.take(), MAX_TITLE_CHARS);
    candidate.cover_url = candidate
        .cover_url
        .take()
        .filter(|url| url.len() <= MAX_URL_CHARS && !url.chars().any(char::is_control));
    candidate.authors = cleaned_list(&candidate.authors, MAX_AUTHORS);
    candidate.categories = cleaned_list(&candidate.categories, MAX_AUTHORS);
    candidate.ids = std::mem::take(&mut candidate.ids)
        .into_iter()
        .filter_map(|(scheme, value)| checked_id(&scheme, &value).map(|value| (scheme, value)))
        .collect();
    if candidate.payload_json.as_ref().is_some_and(|p| p.len() > MAX_PAYLOAD_BYTES) {
        candidate.payload_json = Some("{}".to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_text_and_identifiers_from_a_provider_are_cut_or_dropped() {
        let mut candidate = Candidate {
            source: "x".into(),
            title: Some(format!("A\u{202e}B\u{0}\n{}", "c".repeat(600))),
            authors: vec!["n".repeat(300); 60],
            year: None,
            publisher: Some("\u{1b}[31m".into()),
            language: None,
            ids: [("DOI", "10.1/../x"), ("ISBN13", "123"), ("ARXIV", "2101.00001"), ("OLID", "OL1M")]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            cover_url: None,
            pages: None,
            author_ids: Default::default(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: Some("x".repeat(40_000)),
        };
        sanitize_candidate(&mut candidate);
        let title = candidate.title.unwrap();
        assert!(title.starts_with("AB c") && title.chars().count() == MAX_TITLE_CHARS, "{title}");
        assert_eq!((candidate.authors.len(), candidate.authors[0].len()), (MAX_AUTHORS, MAX_NAME_CHARS));
        assert_eq!(candidate.publisher.as_deref(), Some("[31m"));
        assert_eq!(candidate.ids.keys().collect::<Vec<_>>(), ["ARXIV", "OLID"]);
        assert_eq!(candidate.payload_json.as_deref(), Some("{}"));
    }
}
