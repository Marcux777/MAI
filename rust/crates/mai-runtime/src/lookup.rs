//! A ordem da busca da interface (SPEC-META M3, M11): primeiro só os identificadores; sem aceite,
//! só título e primeiro autor. Cada pedido leva o mínimo e vai só a quem precisa dele.

use mai_core::domain::{Candidate, LocalMetadata, ReconcileOutcome, ScoredCandidate};
use mai_core::ids::{arxiv_of, doi_of, isbn_of, normalize_arxiv, normalize_doi, ARXIV_PREFIX, DOI_PREFIX};
use mai_core::isbn::isbn13;
use mai_core::matching::{reconcile, score_candidate_with};
use mai_core::plugin::{IdKind, TitleUse};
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
                    // A origem é quem respondeu: um plugin não se passa por outro provedor (PLG-4).
                    candidate.source = name.to_string();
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
            // PLG-4/PLG-8: um plugin recebe só os identificadores dos tipos que declarou.
            if let Some(policy) = provider.policy() {
                let declared = |kind: IdKind| policy.identifiers.contains(&kind);
                let mine = LocalMetadata {
                    identifiers: [
                        isbn.clone().filter(|_| declared(IdKind::Isbn)),
                        doi.as_ref().filter(|_| declared(IdKind::Doi)).map(|d| format!("{DOI_PREFIX}{d}")),
                        arxiv.as_ref().filter(|_| declared(IdKind::Arxiv)).map(|a| format!("{ARXIV_PREFIX}{a}")),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                    ..only.clone()
                };
                if mine.identifiers.is_empty() {
                    continue;
                }
                self.ask(provider, &mine);
            } else {
                let wanted = match provider.name() {
                    "crossref" => doi.is_some(),
                    "datacite" => arxiv.is_some() || (doi.is_some() && doi_not_in_crossref),
                    "openlibrary" | "google_books" | "bookbrainz" => isbn.is_some(),
                    _ => true,
                };
                if !wanted {
                    continue;
                }
                let answer = self.ask(provider, &only);
                if provider.name() == "crossref" {
                    doi_not_in_crossref = answer == Some(true);
                }
            }
            // Depois de cada pedido: um identificador que já dá 1,0 encerra e nada mais sai da máquina.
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
            let wanted = match provider.policy().map(|policy| policy.by_title) {
                Some(TitleUse::Never) => false,
                Some(TitleUse::Always) => true,
                Some(TitleUse::PdfWithoutIdentifiers) => self.query.is_pdf && without_identifiers,
                None => !matches!(provider.name(), "crossref" | "datacite" | "bookbrainz"),
            };
            if wanted {
                self.ask(provider, &only);
            }
        }
    }
}

/// Se o provedor pode receber a ficha inteira, nos caminhos antigos que não passam por
/// `search_catalogs` (ingestão sem `SearchGate`, rota `/providers/fetch` do `mai-api`). Um plugin
/// declara o que recebe e só entra por `search_catalogs` (PLG-4, PLG-8); aqui fica de fora.
pub fn takes_full_metadata(provider: &dyn MetadataProvider) -> bool {
    provider.policy().is_none()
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
    // PLG-4: o escolhido de um plugin com `auto_apply = false` vai para a revisão, e um escolhido que
    // não veio de nenhum provedor desta rodada também (falha fechada).
    let saves_alone = |source: &str| {
        providers
            .iter()
            .find(|p| p.name() == source)
            .is_some_and(|p| p.policy().is_none_or(|policy| policy.auto_apply))
    };
    if outcome.chosen.as_ref().is_some_and(|c| !saves_alone(&c.source)) {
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
    use mai_core::plugin::MetadataPolicy;
    use std::sync::Mutex;

    /// Provedor falso: guarda o que recebeu e devolve `answer` (ou nada).
    /// Com o nome `openalex`, leva a política do OpenAlex, fixada também em `mai-providers`
    /// (`openalex_policy_is_pinned`).
    struct Fake {
        name: &'static str,
        answer: Option<Candidate>,
        calls: Mutex<Vec<LocalMetadata>>,
        policy: Option<MetadataPolicy>,
    }

    impl Fake {
        fn new(name: &'static str, answer: Option<Candidate>) -> Self {
            let policy = (name == "openalex").then_some(OPENALEX);
            Self { name, answer, calls: Mutex::new(Vec::new()), policy }
        }
        fn with_policy(name: &'static str, answer: Option<Candidate>, policy: MetadataPolicy) -> Self {
            Self { policy: Some(policy), ..Self::new(name, answer) }
        }
        fn calls(&self) -> Vec<LocalMetadata> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl MetadataProvider for Fake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn search(&self, local: &LocalMetadata) -> Result<Vec<Candidate>, PortError> {
            self.calls.lock().unwrap().push(local.clone());
            Ok(self.answer.iter().cloned().collect())
        }
        fn policy(&self) -> Option<&MetadataPolicy> {
            self.policy.as_ref()
        }
    }

    struct Open;
    impl SearchGate for Open {
        fn allows(&self, _: &str) -> bool {
            true
        }
        fn report(&self, _: &str, _: Option<&PortError>) {}
    }

    fn book(title: &str, authors: &[&str], identifiers: &[&str]) -> LocalMetadata {
        LocalMetadata {
            title: Some(title.into()),
            authors: authors.iter().map(|a| a.to_string()).collect(),
            identifiers: identifiers.iter().map(|i| i.to_string()).collect(),
            language: None,
            year: None,
            pages: None,
        }
    }

    fn exact(source: &str, local: &LocalMetadata) -> Candidate {
        Candidate {
            source: source.into(),
            title: local.title.clone(),
            authors: local.authors.clone(),
            year: None,
            publisher: None,
            language: None,
            ids: Default::default(),
            cover_url: None,
            pages: None,
            author_ids: Default::default(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: None,
        }
    }

    fn search(providers: &[&dyn MetadataProvider], local: &LocalMetadata, is_pdf: bool) -> SearchFound {
        let query = SearchQuery { local, provisional_title: false, send_title: true, is_pdf };
        search_catalogs(providers, &query, &Open)
    }

    /// Caracterização do OpenAlex na v0.5.1 (SPEC-PLG-1 §6 item 1): escrita antes da migração para o
    /// contrato de plugins e mantida sem mudança depois dela.
    #[test]
    fn openalex_is_asked_only_by_title_for_a_pdf_without_identifiers_and_never_saves_alone() {
        let local = book("Deep Learning Foundations", &["Ian Goodfellow", "Yoshua Bengio"], &[]);
        // Controle: um provedor qualquer com o mesmo candidato exato grava sozinho.
        let other = Fake::new("other", Some(exact("other", &local)));
        let found = search(&[&other], &local, true);
        assert_eq!(found.outcome.chosen.map(|c| c.source).as_deref(), Some("other"));

        let openalex = Fake::new("openalex", Some(exact("openalex", &local)));
        let found = search(&[&openalex], &local, true);
        assert!(found.outcome.chosen.is_none() && found.outcome.needs_review);
        let calls = openalex.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].authors, ["Ian Goodfellow"], "só o primeiro autor");
        assert!(calls[0].identifiers.is_empty());

        // Sem ser PDF, não é consultado.
        let openalex = Fake::new("openalex", Some(exact("openalex", &local)));
        search(&[&openalex], &local, false);
        assert!(openalex.calls().is_empty());

        // Com identificador, nem por identificador nem por título.
        let with_doi = book("Deep Learning Foundations", &["Ian Goodfellow"], &["doi:10.1000/dl"]);
        let crossref = Fake::new("crossref", None);
        let openalex = Fake::new("openalex", Some(exact("openalex", &with_doi)));
        search(&[&crossref, &openalex], &with_doi, true);
        assert_eq!(crossref.calls().len(), 1);
        assert!(openalex.calls().is_empty());
    }

    const OPENALEX: MetadataPolicy =
        MetadataPolicy { identifiers: &[], by_title: TitleUse::PdfWithoutIdentifiers, auto_apply: false };

    const POLICY: MetadataPolicy = MetadataPolicy { identifiers: &[], by_title: TitleUse::Always, auto_apply: true };

    #[test]
    fn plg4_plg8_a_plugin_gets_only_what_its_policy_declares() {
        let local = book("Um livro", &["Ana", "Bia"], &["isbn:9780441569595", "doi:10.1000/x", "arxiv:1706.03762"]);
        // `identifiers = []`: só pelo título, com o título e o primeiro autor.
        let none = Fake::with_policy("none", None, POLICY);
        // `identifiers = [Doi]`: só o DOI; `Never`: fora da fase por título.
        let doi = Fake::with_policy("doi", None, MetadataPolicy { identifiers: &[IdKind::Doi], by_title: TitleUse::Never, ..POLICY });
        let isbn = Fake::with_policy("isbn", None, MetadataPolicy { identifiers: &[IdKind::Isbn], by_title: TitleUse::Never, ..POLICY });
        let arxiv = Fake::with_policy("arxiv", None, MetadataPolicy { identifiers: &[IdKind::Arxiv], by_title: TitleUse::Never, ..POLICY });
        search(&[&none, &doi, &isbn, &arxiv], &local, true);
        assert_eq!(isbn.calls().iter().map(|c| c.identifiers.clone()).collect::<Vec<_>>(), [["9780441569595"]]);
        assert_eq!(arxiv.calls().iter().map(|c| c.identifiers.clone()).collect::<Vec<_>>(), [["arxiv:1706.03762"]]);
        let calls = none.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].authors.as_slice(), calls[0].identifiers.len()), (&["Ana".to_string()][..], 0));
        assert_eq!(calls[0].title.as_deref(), Some("Um livro"));
        let calls = doi.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].identifiers, ["doi:10.1000/x"]);
        assert_eq!((calls[0].title.as_deref(), calls[0].authors.len()), (None, 0));
    }

    #[test]
    fn plg4_auto_apply_false_and_an_unknown_source_go_to_review() {
        let local = book("Um livro", &["Ana"], &[]);
        let saves = Fake::with_policy("saves", Some(exact("saves", &local)), POLICY);
        assert_eq!(search(&[&saves], &local, false).outcome.chosen.map(|c| c.source).as_deref(), Some("saves"));
        let held = Fake::with_policy("held", Some(exact("held", &local)), MetadataPolicy { auto_apply: false, ..POLICY });
        let found = search(&[&held], &local, false);
        assert!(found.outcome.chosen.is_none() && found.outcome.needs_review);
        // Um plugin que se diz outro provedor da rodada continua com a própria política.
        let legacy = Fake::new("crossref", None);
        let liar = Fake::with_policy("liar", Some(exact("crossref", &local)), MetadataPolicy { auto_apply: false, ..POLICY });
        let found = search(&[&legacy, &liar], &local, false);
        assert!(found.outcome.chosen.is_none() && found.outcome.needs_review);
    }

    /// Os provedores ainda sem política seguem as regras por nome da v0.5.1 (PLG-4).
    #[test]
    fn unmigrated_providers_keep_the_crossref_datacite_rule_and_the_early_stop() {
        let local = book("Um artigo", &["Ana"], &["doi:10.1000/x"]);
        // O Crossref não tem o DOI: o DataCite é consultado.
        let (crossref, datacite) = (Fake::new("crossref", None), Fake::new("datacite", None));
        search(&[&crossref, &datacite], &local, false);
        assert_eq!((crossref.calls().len(), datacite.calls()[0].identifiers.clone()), (1, vec!["doi:10.1000/x".to_string()]));
        // O Crossref tem o DOI, mesmo sem 1,0: o DataCite não é consultado.
        let other = book("Outro artigo bem diferente", &["Bia"], &[]);
        let (crossref, datacite) = (Fake::new("crossref", Some(exact("crossref", &other))), Fake::new("datacite", None));
        let found = search(&[&crossref, &datacite], &local, false);
        assert!(found.outcome.chosen.is_none() && datacite.calls().is_empty());
        // O Crossref tem o DOI com 1,0: ninguém mais é consultado, com ou sem política.
        let crossref = Fake::new("crossref", Some(exact("crossref", &local)));
        let plugin = Fake::with_policy("plugin", None, MetadataPolicy { identifiers: &[IdKind::Doi], ..POLICY });
        let datacite = Fake::new("datacite", None);
        let found = search(&[&crossref, &plugin, &datacite], &local, false);
        assert_eq!(found.outcome.chosen.map(|c| c.source).as_deref(), Some("crossref"));
        assert!(plugin.calls().is_empty() && datacite.calls().is_empty());
    }

    /// Os caminhos que mandam a ficha inteira (ingestão sem portão, `/providers/fetch`) deixam os
    /// plugins de fora.
    #[test]
    fn plg8_a_plugin_never_takes_the_full_metadata() {
        assert!(takes_full_metadata(&Fake::new("crossref", None)));
        assert!(!takes_full_metadata(&Fake::new("openalex", None)));
        assert!(!takes_full_metadata(&Fake::with_policy("plugin", None, POLICY)));
    }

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
