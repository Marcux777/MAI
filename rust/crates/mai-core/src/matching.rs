use std::collections::BTreeSet;

use crate::domain::{Candidate, LocalMetadata, ReconcileOutcome, ScoredCandidate};
use crate::ids::{arxiv_of, doi_of, isbn_of, normalize_arxiv, normalize_doi};
use crate::text::normalize;

pub const ACCEPT_THRESHOLD: f64 = 0.85;
pub const REVIEW_MIN_SCORE: f64 = 0.65;
/// Folga mínima do primeiro resultado sobre o concorrente para gravar sozinho.
const ACCEPT_MARGIN: f64 = 0.05;
/// Título e autor a partir disso: o resultado é a mesma obra do livro.
const SAME_WORK_SIM: f64 = 0.95;
const UNBASE_SCALE: f64 = 0.95;

/// Computes Longest Common Subsequence length over `char` slices in O(N*M) time, O(min(N,M)) space.
fn lcs_len(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let mut prev = vec![0usize; short.len() + 1];
    let mut curr = vec![0usize; short.len() + 1];
    for &lc in long {
        for (j, &sc) in short.iter().enumerate() {
            curr[j + 1] = if lc == sc {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[short.len()]
}

fn ratio_chars(a: &[char], b: &[char]) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let lcs = lcs_len(a, b);
    (2 * lcs) as f64 / total as f64
}

/// RapidFuzz `fuzz.ratio(s1, s2) / 100.0` without implicit preprocessing.
pub fn ratio(s1: &str, s2: &str) -> f64 {
    let a: Vec<char> = s1.chars().collect();
    let b: Vec<char> = s2.chars().collect();
    ratio_chars(&a, &b)
}

/// RapidFuzz `fuzz.partial_ratio(s1, s2) / 100.0` without implicit preprocessing.
/// Checks all windows of length `shorter.len()` in `longer`, plus shorter prefix/suffix edge windows
/// up to `shorter.len()` (matching RapidFuzz's `partial_ratio_impl`).
pub fn partial_ratio(s1: &str, s2: &str) -> f64 {
    let a: Vec<char> = s1.chars().collect();
    let b: Vec<char> = s2.chars().collect();
    partial_ratio_chars(&a, &b)
}

fn partial_ratio_directional(shorter: &[char], longer: &[char]) -> f64 {
    let n = shorter.len();
    let m = longer.len();
    let mut best = 0.0_f64;

    // Sliding windows of full length n
    for start in 0..=(m - n) {
        let score = ratio_chars(shorter, &longer[start..start + n]);
        if score > best {
            best = score;
            if best >= 1.0 {
                return 1.0;
            }
        }
    }

    // Prefix and suffix edge windows of longer (length 1..n)
    for len in 1..n {
        let score = ratio_chars(shorter, &longer[..len]);
        if score > best {
            best = score;
        }
        let suffix_score = ratio_chars(shorter, &longer[m - len..]);
        if suffix_score > best {
            best = suffix_score;
        }
    }

    best
}

fn partial_ratio_chars(a: &[char], b: &[char]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a.len() == b.len() {
        return partial_ratio_directional(a, b).max(partial_ratio_directional(b, a));
    }
    let (shorter, longer) = if a.len() < b.len() { (a, b) } else { (b, a) };
    partial_ratio_directional(shorter, longer)
}

fn sorted_tokens(s: &str) -> Vec<String> {
    let mut tokens: Vec<String> = s.split_whitespace().map(|t| t.to_string()).collect();
    tokens.sort();
    tokens
}

/// RapidFuzz `fuzz.token_sort_ratio(s1, s2) / 100.0` without implicit preprocessing.
pub fn token_sort_ratio(s1: &str, s2: &str) -> f64 {
    if s1.is_empty() && s2.is_empty() {
        return 1.0;
    }
    let t1 = sorted_tokens(s1).join(" ");
    let t2 = sorted_tokens(s2).join(" ");
    if t1.is_empty() && t2.is_empty() {
        return 1.0;
    }
    ratio(&t1, &t2)
}

fn partial_token_sort_ratio(s1: &str, s2: &str) -> f64 {
    if s1.is_empty() && s2.is_empty() {
        return 1.0;
    }
    let t1 = sorted_tokens(s1).join(" ");
    let t2 = sorted_tokens(s2).join(" ");
    partial_ratio(&t1, &t2)
}

fn token_set_parts(s1: &str, s2: &str) -> (String, String, String) {
    let set1: BTreeSet<&str> = s1.split_whitespace().collect();
    let set2: BTreeSet<&str> = s2.split_whitespace().collect();
    let inter: Vec<&str> = set1.intersection(&set2).copied().collect();
    let diff1: Vec<&str> = set1.difference(&set2).copied().collect();
    let diff2: Vec<&str> = set2.difference(&set1).copied().collect();

    let sect = inter.join(" ");
    let mut s1_combined = sect.clone();
    if !diff1.is_empty() {
        if !s1_combined.is_empty() {
            s1_combined.push(' ');
        }
        s1_combined.push_str(&diff1.join(" "));
    }
    let mut s2_combined = sect.clone();
    if !diff2.is_empty() {
        if !s2_combined.is_empty() {
            s2_combined.push(' ');
        }
        s2_combined.push_str(&diff2.join(" "));
    }
    (sect, s1_combined, s2_combined)
}

fn token_set_ratio(s1: &str, s2: &str) -> f64 {
    let (sect, c1, c2) = token_set_parts(s1, s2);
    if sect.is_empty() && c1.is_empty() && c2.is_empty() {
        return 1.0;
    }
    let mut best = ratio(&c1, &c2);
    if !sect.is_empty() {
        best = best.max(ratio(&sect, &c1)).max(ratio(&sect, &c2));
    }
    best
}

fn partial_token_set_ratio(s1: &str, s2: &str) -> f64 {
    let set1: BTreeSet<&str> = s1.split_whitespace().collect();
    let set2: BTreeSet<&str> = s2.split_whitespace().collect();
    if !set1.is_disjoint(&set2) {
        return 1.0;
    }
    let (sect, c1, c2) = token_set_parts(s1, s2);
    if sect.is_empty() && c1.is_empty() && c2.is_empty() {
        return 1.0;
    }
    partial_ratio(&c1, &c2)
}

/// Faithful port of `rapidfuzz.fuzz.WRatio(s1, s2) / 100.0` without implicit preprocessing.
pub fn wratio(s1: &str, s2: &str) -> f64 {
    if s1.is_empty() || s2.is_empty() {
        return 0.0;
    }
    let len1 = s1.chars().count();
    let len2 = s2.chars().count();
    let len_ratio = (len1.max(len2) as f64) / (len1.min(len2) as f64);

    let mut best = ratio(s1, s2);
    if len_ratio < 1.5 {
        let tsor = token_sort_ratio(s1, s2) * UNBASE_SCALE;
        let tser = token_set_ratio(s1, s2) * UNBASE_SCALE;
        best = best.max(tsor).max(tser);
        return best;
    }

    let partial_scale = if len_ratio > 8.0 { 0.6 } else { 0.9 };
    let pr = partial_ratio(s1, s2) * partial_scale;
    let ptsor = partial_token_sort_ratio(s1, s2) * UNBASE_SCALE * partial_scale;
    let ptser = partial_token_set_ratio(s1, s2) * UNBASE_SCALE * partial_scale;
    best.max(pr).max(ptsor).max(ptser)
}

/// Título que o app põe quando não há nenhum, e o autor equivalente.
pub const UNTITLED: &str = "Sem titulo";
pub const UNKNOWN_AUTHOR: &str = "Desconhecido";
const SAME_WORK_TITLE_SIM: f64 = 0.6;

/// Título provisório (M7): vazio, "Sem titulo" ou o próprio nome do arquivo sem a extensão
/// (com ou sem o prefixo de 32 hexadecimais, e com `_`/`-` valendo espaço).
pub fn is_provisional_title(title: &str, file_stem: Option<&str>) -> bool {
    let plain = |text: &str| normalize(&text.replace(['_', '-', '.'], " "));
    let title_plain = plain(title);
    if title_plain.is_empty() || title.trim() == UNTITLED {
        return true;
    }
    file_stem.is_some_and(|stem| {
        let bare = stem
            .split_once('_')
            .filter(|(head, _)| head.len() == 32 && head.bytes().all(|b| b.is_ascii_hexdigit()))
            .map_or(stem, |(_, rest)| rest);
        title_plain == plain(stem) || title_plain == plain(bare)
    })
}

pub fn score_candidate(local: &LocalMetadata, candidate: &Candidate) -> (f64, f64, f64) {
    let provisional = local.title.as_deref().is_none_or(|title| is_provisional_title(title, None));
    score_candidate_with(local, candidate, provisional)
}

/// Como `score_candidate`, para quem sabe o nome do arquivo e pode dizer se o título é provisório.
pub fn score_candidate_with(
    local: &LocalMetadata,
    candidate: &Candidate,
    provisional_title: bool,
) -> (f64, f64, f64) {
    let local_isbn = isbn_of(&local.identifiers);
    let remote_isbn = candidate.ids.get("ISBN13");
    if let (Some(l_isbn), Some(r_isbn)) = (local_isbn.as_deref(), remote_isbn.map(|s| s.as_str())) {
        if l_isbn == r_isbn {
            return (1.0, 1.0, 1.0);
        }
    }

    let mut title_sim = 0.0;
    let mut author_sim = 0.0;

    if let (Some(lt), Some(ct)) = (
        local.title.as_deref().filter(|s| !s.is_empty()),
        candidate.title.as_deref().filter(|s| !s.is_empty()),
    ) {
        title_sim = wratio(&normalize(lt), &normalize(ct));
    }

    // M6: DOI ou arXiv iguais só valem 1,0 se o título não contradiz; um DOI tirado do texto
    // pode ser o de uma referência.
    let same_doi = doi_of(&local.identifiers)
        .is_some_and(|doi| candidate.ids.get("DOI").and_then(|v| normalize_doi(v)) == Some(doi));
    let same_arxiv = arxiv_of(&local.identifiers)
        .is_some_and(|id| candidate.ids.get("ARXIV").and_then(|v| normalize_arxiv(v)) == Some(id));
    if (same_doi || same_arxiv) && (provisional_title || title_sim >= SAME_WORK_TITLE_SIM) {
        return (1.0, 1.0, 1.0);
    }

    // Score (2026-12-07): título 45%, autor 45% e ano 10%, só sobre o que os dois lados têm; resultado sem autor
    // conta como autor diferente. Sem autor local, só o título, até 0,70 (no máximo revisão). Editora e idioma
    // não pontuam. Autor (2026-12-08): no score, o maior entre a lista inteira e a cobertura dos autores locais
    // (`author_coverage`); co-autores que o arquivo não traz não pesam contra o artigo. O `author_sim` devolvido
    // continua sendo a lista inteira: é ele que decide a gravação automática (`same_work`), e a cobertura sozinha
    // gravaria a obra errada quando duas obras de mesmo título trazem o autor local, ou um nome comum.
    let score = if local.authors.is_empty() {
        0.70 * title_sim
    } else {
        let mut author_score = 0.0;
        if !candidate.authors.is_empty() {
            author_sim = token_sort_ratio(&local.authors.join(" "), &candidate.authors.join(" "));
            author_score = author_sim.max(author_coverage(&local.authors, &candidate.authors));
        }
        let year = match (local.year, candidate.year) {
            (Some(ly), Some(cy)) => Some(if (ly - cy).abs() <= 1 { 1.0 } else { 0.0 }),
            _ => None,
        };
        let weight = 0.90 + year.map_or(0.0, |_| 0.10);
        (0.45 * title_sim + 0.45 * author_score + year.map_or(0.0, |y| 0.10 * y)) / weight
    };

    (score, title_sim, author_sim)
}

/// Quanto dos autores locais o resultado traz: para cada autor local, a melhor semelhança com um autor do
/// resultado, e a média disso. Um PDF costuma trazer só o primeiro autor; um artigo com vinte não pode valer
/// menos que um registro avulso com um só. Só nesse sentido: autores a mais no resultado não contam. Sem
/// `normalize`, como a lista inteira (paridade com o corpus dourado, `rust-backend-migration.md`).
fn author_coverage(local: &[String], candidate: &[String]) -> f64 {
    let remote: Vec<&str> = candidate.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).collect();
    let mine: Vec<&str> = local.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).collect();
    if mine.is_empty() || remote.is_empty() {
        return 0.0;
    }
    let best = |author: &&str| remote.iter().map(|r| token_sort_ratio(author, r)).fold(0.0, f64::max);
    mine.iter().map(best).sum::<f64>() / mine.len() as f64
}

pub fn reconcile(mut scored: Vec<ScoredCandidate>) -> ReconcileOutcome {
    if scored.is_empty() {
        return ReconcileOutcome {
            chosen: None,
            top_score: 0.0,
            ranked: Vec::new(),
            needs_review: false,
        };
    }

    // Normalize non-finite scores and -0.0 before stable descending sort.
    for item in &mut scored {
        if !item.score.is_finite() || item.score == 0.0 {
            item.score = 0.0;
        }
    }
    // `slice::sort_by` is guaranteed stable in Rust, preserving original order on ties.
    scored.sort_by(|a, b| b.score.total_cmp(&a.score));

    let top_score = scored[0].score;
    // Grava sozinho só com nota alta, título e autor batendo, e folga sobre o concorrente mais próximo. Outra edição
    // da mesma obra (título e autor também iguais aos do livro) não é concorrente.
    let same_work = |c: &ScoredCandidate| c.title_sim >= SAME_WORK_SIM && c.author_sim >= SAME_WORK_SIM;
    let rival = scored[1..].iter().find(|c| !(same_work(&scored[0]) && same_work(c)));
    let clear = rival.is_none_or(|c| top_score - c.score >= ACCEPT_MARGIN - 1e-9);

    if top_score >= ACCEPT_THRESHOLD && same_work(&scored[0]) && clear {
        let chosen = Some(scored[0].candidate.clone());
        return ReconcileOutcome {
            chosen,
            top_score,
            ranked: scored,
            needs_review: false,
        };
    }

    let needs_review = top_score >= REVIEW_MIN_SCORE;
    ReconcileOutcome {
        chosen: None,
        top_score,
        ranked: scored,
        needs_review,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use serde::Deserialize;

    use crate::domain::{Candidate, LocalMetadata, ScoredCandidate};

    use super::{partial_ratio, ratio, reconcile, score_candidate, token_sort_ratio, wratio};

    #[derive(Deserialize)]
    struct GoldenFile {
        fuzz_cases: Vec<FuzzCase>,
        candidate_cases: Vec<CandidateCase>,
    }

    #[derive(Deserialize)]
    struct FuzzCase {
        a: String,
        b: String,
        norm_a: String,
        norm_b: String,
        ratio: f64,
        partial_ratio: f64,
        token_sort_ratio: f64,
        wratio: f64,
        norm_wratio: f64,
    }

    #[derive(Deserialize)]
    struct CandidateCase {
        name: String,
        local: LocalMetadataInput,
        candidate: CandidateInput,
        expected: ExpectedScore,
    }

    #[derive(Deserialize)]
    struct LocalMetadataInput {
        title: Option<String>,
        authors: Vec<String>,
        identifiers: Vec<String>,
        year: Option<i32>,
        language: Option<String>,
    }

    #[derive(Deserialize)]
    struct CandidateInput {
        source: String,
        title: Option<String>,
        authors: Vec<String>,
        ids: BTreeMap<String, String>,
        year: Option<i32>,
        language: Option<String>,
        publisher: Option<String>,
    }

    #[derive(Deserialize)]
    struct ExpectedScore {
        score: f64,
        title_sim: f64,
        author_sim: f64,
    }

    #[test]
    fn golden_corpus_matches_rapidfuzz_within_1e_4() {
        let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/fixtures/scoring_golden.json");
        let content = std::fs::read_to_string(&fixture_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", fixture_path.display()));
        let golden: GoldenFile = serde_json::from_str(&content).unwrap();
        assert!(golden.fuzz_cases.len() >= 100);

        for case in &golden.fuzz_cases {
            let r = ratio(&case.a, &case.b);
            assert!(
                (r - case.ratio).abs() <= 1e-4,
                "ratio mismatch for ({:?}, {:?}): rust={r} py={}",
                case.a,
                case.b,
                case.ratio
            );

            let pr = partial_ratio(&case.a, &case.b);
            assert!(
                (pr - case.partial_ratio).abs() <= 1e-4,
                "partial_ratio mismatch for ({:?}, {:?}): rust={pr} py={}",
                case.a,
                case.b,
                case.partial_ratio
            );

            let tsr = token_sort_ratio(&case.a, &case.b);
            assert!(
                (tsr - case.token_sort_ratio).abs() <= 1e-4,
                "token_sort_ratio mismatch for ({:?}, {:?}): rust={tsr} py={}",
                case.a,
                case.b,
                case.token_sort_ratio
            );

            let wr = wratio(&case.a, &case.b);
            assert!(
                (wr - case.wratio).abs() <= 1e-4,
                "wratio mismatch for ({:?}, {:?}): rust={wr} py={}",
                case.a,
                case.b,
                case.wratio
            );

            let nwr = wratio(&case.norm_a, &case.norm_b);
            assert!(
                (nwr - case.norm_wratio).abs() <= 1e-4,
                "norm_wratio mismatch for ({:?}, {:?}): rust={nwr} py={}",
                case.norm_a,
                case.norm_b,
                case.norm_wratio
            );
        }

        for case in &golden.candidate_cases {
            let local = LocalMetadata {
                title: case.local.title.clone(),
                authors: case.local.authors.clone(),
                identifiers: case.local.identifiers.clone(),
                language: case.local.language.clone(),
                year: case.local.year,
                pages: None,
            };
            let cand = Candidate {
                source: case.candidate.source.clone(),
                title: case.candidate.title.clone(),
                authors: case.candidate.authors.clone(),
                year: case.candidate.year,
                publisher: case.candidate.publisher.clone(),
                language: case.candidate.language.clone(),
                ids: case.candidate.ids.clone(),
                cover_url: None,
                pages: None,
                author_ids: BTreeMap::new(),
                categories: Vec::new(),
                series: None,
                series_position: None,
                payload_json: None,
            };
            let (s, ts, asim) = score_candidate(&local, &cand);
            assert!(
                (s - case.expected.score).abs() <= 1e-4
                    && (ts - case.expected.title_sim).abs() <= 1e-4
                    && (asim - case.expected.author_sim).abs() <= 1e-4,
                "candidate case '{}' mismatch: rust=({s}, {ts}, {asim}) py=({}, {}, {})",
                case.name,
                case.expected.score,
                case.expected.title_sim,
                case.expected.author_sim
            );
        }
    }

    #[test]
    fn reconcile_auto_accept_margin_and_review_interval() {
        let local = LocalMetadata {
            title: Some("Compilers: Principles, Techniques, and Tools".to_string()),
            authors: vec![
                "Alfred V. Aho".to_string(),
                "Monica S. Lam".to_string(),
                "Ravi Sethi".to_string(),
                "Jeffrey D. Ullman".to_string(),
            ],
            identifiers: vec![],
            language: None,
            year: None,
            pages: None,
        };
        let top = Candidate {
            source: "dummy".to_string(),
            title: Some("Compilers: Principles, Techniques, and Tools".to_string()),
            authors: vec![
                "Jeffrey D. Ullman".to_string(),
                "Alfred V. Aho".to_string(),
                "Monica S. Lam".to_string(),
                "Ravi Sethi".to_string(),
            ],
            year: None,
            publisher: Some("Pearson".to_string()),
            language: None,
            ids: BTreeMap::new(),
            cover_url: None,
            pages: None,
            author_ids: BTreeMap::new(),
            categories: vec![],
            series: None,
            series_position: None,
            payload_json: None,
        };
        let weaker = Candidate {
            authors: vec!["Alfred V. Aho".to_string()],
            ..top.clone()
        };

        let (s1, ts1, as1) = score_candidate(&local, &top);
        let (s2, ts2, as2) = score_candidate(&local, &weaker);
        let outcome = reconcile(vec![
            ScoredCandidate {
                stage: "search".to_string(),
                candidate: top.clone(),
                score: s1,
                title_sim: ts1,
                author_sim: as1,
            },
            ScoredCandidate {
                stage: "search".to_string(),
                candidate: weaker,
                score: s2,
                title_sim: ts2,
                author_sim: as2,
            },
        ]);
        assert_eq!(outcome.chosen, Some(top.clone()));
        // Título e autor iguais valem 1,0 mesmo sem ano: o que falta não pesa contra.
        assert_eq!(outcome.top_score, 1.0);
        assert!(!outcome.needs_review);
        // Sem autor no livro: só o título, até 0,70 (revisão, nunca grava sozinho).
        let no_author = LocalMetadata { authors: vec![], ..local.clone() };
        assert_eq!(score_candidate(&no_author, &top).0, 0.70);

        // Verify [0.65, 0.85) review queue boundary
        let dummy = Candidate {
            source: "s".to_string(),
            title: Some("X".to_string()),
            authors: vec![],
            year: None,
            publisher: None,
            language: None,
            ids: BTreeMap::new(),
            cover_url: None,
            pages: None,
            author_ids: BTreeMap::new(),
            categories: vec![],
            series: None,
            series_position: None,
            payload_json: None,
        };
        let r_845 = reconcile(vec![ScoredCandidate {
            stage: "s".to_string(),
            candidate: dummy.clone(),
            score: 0.845,
            title_sim: 0.8,
            author_sim: 0.8,
        }]);
        assert!(r_845.chosen.is_none());
        assert!(r_845.needs_review);

        let dummy_for_margin = dummy.clone();
        let r_649 = reconcile(vec![ScoredCandidate {
            stage: "s".to_string(),
            candidate: dummy,
            score: 0.649,
            title_sim: 0.6,
            author_sim: 0.6,
        }]);
        assert!(r_649.chosen.is_none());
        assert!(!r_649.needs_review);

        let scored = |score: f64, title_sim: f64, author_sim: f64| ScoredCandidate {
            stage: "s".to_string(),
            candidate: dummy_for_margin.clone(),
            score,
            title_sim,
            author_sim,
        };
        // Duas edições da mesma obra empatadas não se atrapalham; outra obra a menos de 0,05 manda para a revisão.
        assert!(reconcile(vec![scored(1.0, 1.0, 1.0), scored(1.0, 1.0, 1.0)]).chosen.is_some());
        assert!(reconcile(vec![scored(1.0, 1.0, 1.0), scored(0.95, 0.9, 1.0)]).chosen.is_some());
        let close = reconcile(vec![scored(1.0, 1.0, 1.0), scored(0.96, 0.92, 1.0)]);
        assert!(close.chosen.is_none() && close.needs_review);
        // Título que bate só em parte ("Dune Messiah" × "Dune"), mesmo com nota acima de 0,85: revisão.
        let partial = reconcile(vec![scored(0.855, 0.9, 1.0)]);
        assert!(partial.chosen.is_none() && partial.needs_review);
    }

    #[test]
    fn reconcile_preserves_order_on_tie_and_sanitizes_nan() {
        let mk = |source: &str, score: f64| ScoredCandidate {
            stage: "search".to_string(),
            candidate: Candidate {
                source: source.to_string(),
                title: Some(format!("Title {source}")),
                authors: vec![],
                year: None,
                publisher: None,
                language: None,
                ids: BTreeMap::new(),
                cover_url: None,
                pages: None,
                author_ids: BTreeMap::new(),
                categories: vec![],
                series: None,
                series_position: None,
                payload_json: None,
            },
            score,
            title_sim: 0.80,
            author_sim: 0.80,
        };

        let out = reconcile(vec![mk("first", 0.75), mk("second", 0.75), mk("nan", f64::NAN)]);
        assert_eq!(out.ranked[0].candidate.source, "first");
        assert_eq!(out.ranked[1].candidate.source, "second");
        assert_eq!(out.ranked[2].candidate.source, "nan");
        assert_eq!(out.ranked[2].score, 0.0);
        assert!(out.needs_review);
    }

    #[test]
    fn t2_an_equal_doi_scores_one_only_when_the_title_does_not_contradict_it() {
        let candidate = Candidate {
            source: "crossref".into(),
            title: Some("Attention Is All You Need".into()),
            authors: vec!["Ashish Vaswani".into()],
            year: None,
            publisher: None,
            language: None,
            ids: BTreeMap::from([("DOI".to_string(), "10.1000/attention".to_string())]),
            cover_url: None,
            pages: None,
            author_ids: BTreeMap::new(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: None,
        };
        let local = |title: &str| LocalMetadata {
            title: Some(title.into()),
            authors: Vec::new(),
            identifiers: vec!["doi:10.1000/attention".into()],
            language: None,
            year: None,
            pages: None,
        };

        assert_eq!(score_candidate(&local("Attention is all you need"), &candidate).0, 1.0);

        let other = local("Manual de culinária mineira");
        let (score, title_sim, author_sim) = score_candidate(&other, &candidate);
        assert!(score < 0.65, "{score}");
        let outcome = reconcile(vec![ScoredCandidate { stage: "search".into(), candidate: candidate.clone(), score, title_sim, author_sim }]);
        assert!(outcome.chosen.is_none() && !outcome.needs_review);

        assert!(super::is_provisional_title("1706 03762v5", Some("1706.03762v5")));
        assert_eq!(super::score_candidate_with(&local("1706 03762v5"), &candidate, true).0, 1.0);
        assert!(!super::is_provisional_title("Attention Is All You Need", Some("1706.03762v5")));
    }

    /// QA (2026-12-08): um PDF traz só o primeiro autor; o artigo certo no OpenAlex tem vinte. A lista inteira
    /// dava 0,54 (fora até da revisão) e um registro avulso com um só autor passava à frente.
    #[test]
    fn a_paper_with_many_authors_is_not_penalised_for_the_coauthors_the_file_lacks() {
        let paper = |title: &str, authors: &[&str], year: Option<i32>| Candidate {
            source: "openalex".into(),
            title: Some(title.into()),
            authors: authors.iter().map(|a| a.to_string()).collect(),
            year,
            publisher: None,
            language: None,
            ids: BTreeMap::new(),
            cover_url: None,
            pages: None,
            author_ids: BTreeMap::new(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: None,
        };
        let title = "Mastering the game of Go with deep neural networks and tree search";
        let local = LocalMetadata {
            title: Some(title.into()),
            authors: vec!["David Silver".into()],
            identifiers: Vec::new(),
            language: None,
            year: None,
            pages: None,
        };
        let twenty = [
            "David Silver", "Aja Huang", "Chris J. Maddison", "Arthur Guez", "Laurent Sifre",
            "George van den Driessche", "Julian Schrittwieser", "Ioannis Antonoglou", "Veda Panneershelvam",
            "Marc Lanctot", "Sander Dieleman", "Dominik Grewe", "John Nham", "Nal Kalchbrenner", "Ilya Sutskever",
            "Timothy Lillicrap", "Madeleine Leach", "Koray Kavukcuoglu", "Thore Graepel", "Demis Hassabis",
        ];
        let real = paper(title, &twenty, Some(2016));
        let (score, title_sim, author_sim) = score_candidate(&local, &real);
        assert!(score >= 0.95, "{score}");
        // A cobertura só ordena: a gravação automática segue pela lista inteira, e o artigo vai para a revisão.
        assert!(author_sim < 0.95, "{author_sim}");
        let outcome = reconcile(vec![ScoredCandidate {
            stage: "search".into(),
            candidate: real.clone(),
            score,
            title_sim,
            author_sim,
        }]);
        assert!(outcome.chosen.is_none() && outcome.needs_review);

        // Duas obras de mesmo título com o autor local: nenhuma grava sozinha.
        let book = |authors: &[&str]| Candidate { source: "openlibrary".into(), ..paper("Introduction to Algorithms", authors, None) };
        let clrs_local = LocalMetadata { title: Some("Introduction to Algorithms".into()), authors: vec!["Thomas H. Cormen".into()], ..local.clone() };
        let scored: Vec<ScoredCandidate> = [
            book(&["Victor J. Rayward-Smith", "Thomas H. Cormen", "Charles E. Leiserson"]),
            book(&["Thomas H. Cormen", "Charles E. Leiserson", "Ronald L. Rivest", "Clifford Stein"]),
        ]
        .into_iter()
        .map(|candidate| {
            let (score, title_sim, author_sim) = score_candidate(&clrs_local, &candidate);
            ScoredCandidate { stage: "search".into(), candidate, score, title_sim, author_sim }
        })
        .collect();
        assert!(reconcile(scored).chosen.is_none());

        // O registro avulso com outro título não passa à frente do artigo.
        let stray = paper("Faculty Opinions recommendation of Mastering the game of Go", &["David Silver"], None);
        assert!(score_candidate(&local, &stray).0 < score);

        // Mesmo título, outro autor: a cobertura não levanta acima da lista inteira, e não grava sozinho.
        let other = paper(title, &["Jane Doe", "Richard Roe"], Some(2016));
        let (other_score, title_sim, other_author) = score_candidate(&local, &other);
        assert!(other_author <= token_sort_ratio("David Silver", "Jane Doe Richard Roe") + 1e-9, "{other_author}");
        let outcome =
            reconcile(vec![ScoredCandidate { stage: "search".into(), candidate: other, score: other_score, title_sim, author_sim: other_author }]);
        assert!(outcome.chosen.is_none());
    }
}
