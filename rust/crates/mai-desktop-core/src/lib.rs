//! Estado e regras de tela do desktop, sem GTK e sem banco.

use std::collections::{BTreeMap, BTreeSet};

pub mod cover;
pub mod enrich;
pub mod organize;
pub mod review;
pub mod selection;
pub mod timer;
pub mod update;

pub use mai_app::{Book, Collection, ItemKinds, ReadingProgress, ReadingStatuses, Snapshot};
pub use mai_core::csl::Kind;
pub use selection::Selection;
use mai_core::reading::{ReadingStatus, UiLanguage};

/// Telas da barra superior, na ordem do protótipo. A ficha de um livro é aberta a partir delas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Library,
    Discover,
    Challenges,
    Statistics,
    Data,
    Book(i64),
}

impl Screen {
    pub const TABS: [Screen; 6] = [
        Screen::Home,
        Screen::Library,
        Screen::Discover,
        Screen::Challenges,
        Screen::Statistics,
        Screen::Data,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Screen::Home => "Início",
            Screen::Library => "Biblioteca",
            Screen::Discover => "Descobrir",
            Screen::Challenges => "Desafios",
            Screen::Statistics => "Estatísticas",
            Screen::Data => "Configurações",
            Screen::Book(_) => "Ficha do livro",
        }
    }

    /// Aba destacada: a ficha pertence à Biblioteca.
    pub fn tab(self) -> Screen {
        match self {
            Screen::Book(_) => Screen::Library,
            other => other,
        }
    }
}

/// Respostas de trabalhos em segundo plano só valem para o pedido mais novo.
#[derive(Debug, Default)]
pub struct Generation(u64);

impl Generation {
    // não é um iterador: devolve a senha do novo pedido
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }

    pub fn is_current(&self, ticket: u64) -> bool {
        self.0 == ticket
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    ToRead,
    Read,
    ReadingStatus(ReadingStatus),
    Collection(i64),
    StartedIn(String),
    FinishedIn(String),
    MinimumHalfStars(u8),
    Unrated,
    Tag(String),
    /// LA-2: só os itens de um grupo (livros, artigos, outros).
    Kind(Kind),
}

pub fn find(snapshot: &Snapshot, id: i64) -> Option<&Book> {
    snapshot.books.iter().find(|b| b.id == id)
}

/// Livros do filtro, na ordem do retrato; `found` restringe ao resultado de uma busca.
pub fn filtered<'a>(
    snapshot: &'a Snapshot,
    filter: &Filter,
    found: Option<&BTreeSet<i64>>,
) -> Vec<&'a Book> {
    filtered_with_statuses(snapshot, filter, found, &ReadingStatuses::new())
}

/// Idioma da interface pelo locale do sistema (`LC_ALL`, depois `LC_MESSAGES`, depois `LANG`,
/// como no POSIX). Só `en…` dá inglês; vazio, `C`, `POSIX` ou outro idioma dão português.
pub fn language_from_locale(lookup: impl Fn(&str) -> Option<String>) -> UiLanguage {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(&lookup)
        .find(|value| !value.is_empty())
        .and_then(|value| {
            let code = value.split(['_', '-', '.', '@']).next().unwrap_or_default().to_string();
            UiLanguage::parse(&code)
        })
        .unwrap_or_default()
}

pub fn current_status(book: &Book, statuses: &ReadingStatuses) -> ReadingStatus {
    statuses.get(&book.id).copied().unwrap_or(if book.read {
        ReadingStatus::Read
    } else {
        ReadingStatus::WantToRead
    })
}

pub fn filtered_with_statuses<'a>(
    snapshot: &'a Snapshot,
    filter: &Filter,
    found: Option<&BTreeSet<i64>>,
    statuses: &ReadingStatuses,
) -> Vec<&'a Book> {
    filtered_with(snapshot, filter, found, statuses, &ItemKinds::new())
}

/// O grupo de um item; sem entrada em `kinds`, é livro, o padrão da coluna (LA-2).
pub fn kind_of(book: &Book, kinds: &ItemKinds) -> Kind {
    kinds.get(&book.id).copied().unwrap_or(Kind::Book)
}

/// Os grupos presentes com a contagem, na ordem de `Kind::ALL`; vazio quando há um grupo só (LA-2).
pub fn kind_counts(snapshot: &Snapshot, kinds: &ItemKinds) -> Vec<(Kind, usize)> {
    let counts: Vec<(Kind, usize)> = Kind::ALL
        .into_iter()
        .map(|kind| (kind, snapshot.books.iter().filter(|b| kind_of(b, kinds) == kind).count()))
        .filter(|(_, count)| *count > 0)
        .collect();
    if counts.len() > 1 { counts } else { Vec::new() }
}

pub fn filtered_with<'a>(
    snapshot: &'a Snapshot,
    filter: &Filter,
    found: Option<&BTreeSet<i64>>,
    statuses: &ReadingStatuses,
    kinds: &ItemKinds,
) -> Vec<&'a Book> {
    filtered_library(snapshot, filter, found, statuses, kinds, &Default::default())
}

pub fn filtered_library<'a>(
    snapshot: &'a Snapshot,
    filter: &Filter,
    found: Option<&BTreeSet<i64>>,
    statuses: &ReadingStatuses,
    kinds: &ItemKinds,
    dates: &mai_app::EditionDates,
) -> Vec<&'a Book> {
    let members: Option<BTreeSet<i64>> = match filter {
        Filter::Collection(id) => Some(
            snapshot
                .collections
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.books.iter().copied().collect())
                .unwrap_or_default(),
        ),
        _ => None,
    };
    snapshot
        .books
        .iter()
        .filter(|b| found.is_none_or(|ids| ids.contains(&b.id)))
        .filter(|b| match filter {
            Filter::All => true,
            Filter::StartedIn(year) => dates.get(&b.id).and_then(|d| d.start.as_deref())
                .and_then(|date| date.get(..4)) == Some(year.as_str()),
            Filter::FinishedIn(year) => dates.get(&b.id).and_then(|d| d.finish.as_deref())
                .and_then(|date| date.get(..4)) == Some(year.as_str()),
            Filter::MinimumHalfStars(n) => b.rating.is_some_and(|r| r >= f64::from(*n) / 2.0),
            Filter::Unrated => b.rating.is_none(),
            Filter::ToRead => !b.read,
            Filter::Read => b.read,
            Filter::ReadingStatus(status) => current_status(b, statuses) == *status,
            Filter::Collection(_) => members.as_ref().is_some_and(|m| m.contains(&b.id)),
            Filter::Tag(tag) => b.tags.iter().any(|t| t == tag),
            Filter::Kind(kind) => kind_of(b, kinds) == *kind,
        })
        .collect()
}

/// Etiquetas com a contagem, das mais usadas para as menos.
pub fn tags(snapshot: &Snapshot) -> Vec<(String, usize)> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for book in &snapshot.books {
        for tag in &book.tags {
            *count.entry(tag).or_default() += 1;
        }
    }
    let mut out: Vec<(String, usize)> = count.into_iter().map(|(t, n)| (t.to_string(), n)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

pub fn languages(snapshot: &Snapshot) -> Vec<String> {
    let all: BTreeSet<&str> = snapshot
        .books
        .iter()
        .filter_map(|b| b.language.as_deref())
        .filter(|l| !l.is_empty())
        .collect();
    all.into_iter().map(str::to_string).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shelf {
    pub title: String,
    pub subtitle: String,
    pub books: Vec<i64>,
}

/// Máximo de livros numa prateleira; a estante completa mostra todos.
pub const SHELF_LIMIT: usize = 24;

fn shelf(title: &str, subtitle: String, books: Vec<&Book>) -> Option<Shelf> {
    (!books.is_empty()).then(|| Shelf {
        title: title.to_string(),
        subtitle,
        books: books.iter().take(SHELF_LIMIT).map(|b| b.id).collect(),
    })
}

pub fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn status_shelves(snapshot: &Snapshot) -> Vec<Shelf> {
    let to_read = filtered(snapshot, &Filter::ToRead, None);
    let read = filtered(snapshot, &Filter::Read, None);
    let mut out = Vec::new();
    out.extend(shelf(
        "Para ler",
        plural(to_read.len(), "livro não lido", "livros não lidos"),
        to_read,
    ));
    out.extend(shelf("Lidos", plural(read.len(), "livro", "livros"), read));
    out
}

fn collection_shelves(snapshot: &Snapshot) -> Vec<Shelf> {
    snapshot
        .collections
        .iter()
        .filter_map(|c| {
            let books = filtered(snapshot, &Filter::Collection(c.id), None);
            shelf(&c.name, format!("Estante · {}", shelf_count(books.len())), books)
        })
        .collect()
}

fn shelf_count(total: usize) -> String {
    if total > SHELF_LIMIT {
        format!("{SHELF_LIMIT} de {total} itens · veja todos usando o filtro da Biblioteca")
    } else {
        plural(total, "item", "itens")
    }
}

/// Início: adicionados recentemente, para ler, lidos e coleções.
pub fn home_shelves(snapshot: &Snapshot) -> Vec<Shelf> {
    home_shelves_from(snapshot, library_shelves(snapshot))
}

pub fn home_shelves_with_statuses(
    snapshot: &Snapshot,
    statuses: &ReadingStatuses,
    lang: UiLanguage,
) -> Vec<Shelf> {
    // O primeiro item já aparece em destaque. Cada uma das outras capas aparece no máximo uma vez.
    let (reading, others): (Vec<_>, Vec<_>) = snapshot.books.iter().skip(1)
        .partition(|book| current_status(book, statuses) == ReadingStatus::Reading);
    let mut out = Vec::new();
    out.extend(shelf(ReadingStatus::Reading.label(lang), shelf_count(reading.len()), reading));
    out.extend(shelf("Outros itens recentes", shelf_count(others.len()), others));
    out
}

fn home_shelves_from(snapshot: &Snapshot, shelves: Vec<Shelf>) -> Vec<Shelf> {
    let mut out = Vec::new();
    out.extend(shelf(
        "Adicionados recentemente",
        "do mais novo para o mais antigo".into(),
        snapshot.books.iter().collect(),
    ));
    out.extend(shelves);
    out
}

/// Biblioteca em prateleiras: com filtro ou busca, uma só prateleira com o resultado.
pub fn library_shelves(snapshot: &Snapshot) -> Vec<Shelf> {
    let mut out = status_shelves(snapshot);
    out.extend(collection_shelves(snapshot));
    out
}

pub fn library_shelves_with_statuses(
    snapshot: &Snapshot,
    statuses: &ReadingStatuses,
    lang: UiLanguage,
) -> Vec<Shelf> {
    let mut out: Vec<_> = ReadingStatus::ALL.iter().filter_map(|&status| {
        let books = filtered_with_statuses(snapshot, &Filter::ReadingStatus(status), None, statuses);
        shelf(status.label(lang), shelf_count(books.len()), books)
    }).collect();
    out.extend(collection_shelves(snapshot));
    out
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Size {
    #[default]
    Any,
    Short,
    Medium,
    Long,
}

impl Size {
    pub const ALL: [Size; 4] = [Size::Any, Size::Short, Size::Medium, Size::Long];

    pub fn label(self) -> &'static str {
        match self {
            Size::Any => "Qualquer",
            Size::Short => "Até 200 p.",
            Size::Medium => "201 a 400 p.",
            Size::Long => "Mais de 400 p.",
        }
    }

    /// Sem contagem de páginas, o livro só entra em "Qualquer".
    pub fn accepts(self, pages: Option<i32>) -> bool {
        match (self, pages.filter(|p| *p > 0)) {
            (Size::Any, _) => true,
            (_, None) => false,
            (Size::Short, Some(p)) => p <= 200,
            (Size::Medium, Some(p)) => p > 200 && p <= 400,
            (Size::Long, Some(p)) => p > 400,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discover {
    pub size: Size,
    pub tag: Option<String>,
    pub language: Option<String>,
}

/// Sugestões do Descobrir: só não lidos do acervo.
pub fn discover<'a>(snapshot: &'a Snapshot, want: &Discover) -> Vec<&'a Book> {
    snapshot
        .books
        .iter()
        .filter(|b| !b.read && want.size.accepts(b.pages))
        .filter(|b| want.tag.as_ref().is_none_or(|t| b.tags.contains(t)))
        .filter(|b| want.language.is_none() || b.language == want.language)
        .collect()
}

/// Sorteio com semente explícita (testável).
pub fn pick(ids: &[i64], seed: u64) -> Option<i64> {
    if ids.is_empty() {
        return None;
    }
    let mixed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17);
    ids.get((mixed % ids.len() as u64) as usize).copied()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Statistics {
    pub books: usize,
    pub read: usize,
    pub files: i64,
    /// Soma das páginas dos livros lidos que informam a contagem.
    pub pages_read: i64,
    pub average_rating: Option<f64>,
    pub tags: Vec<(String, usize)>,
    pub authors: Vec<(String, i64)>,
}

pub fn statistics(snapshot: &Snapshot) -> Statistics {
    let ratings: Vec<f64> = snapshot.books.iter().filter_map(|b| b.rating).collect();
    let mut top_tags = tags(snapshot);
    top_tags.truncate(6);
    Statistics {
        books: snapshot.books.len(),
        read: snapshot.books.iter().filter(|b| b.read).count(),
        files: snapshot.stats.file_count,
        pages_read: snapshot
            .books
            .iter()
            .filter(|b| b.read)
            .filter_map(|b| b.pages)
            .filter(|p| *p > 0)
            .map(i64::from)
            .sum(),
        average_rating: (!ratings.is_empty()).then(|| ratings.iter().sum::<f64>() / ratings.len() as f64),
        tags: top_tags,
        authors: snapshot
            .stats
            .top_authors
            .iter()
            .take(6)
            .map(|a| (a.label.clone(), a.count))
            .collect(),
    }
}

/// Clique na estrela `star` (1–5): marca inteira; de novo, meia; mais uma vez, retira a nota.
pub fn next_rating(current: Option<f64>, star: u8) -> Option<f64> {
    let full = f64::from(star);
    match current {
        Some(value) if value == full => Some(full - 0.5),
        Some(value) if value == full - 0.5 => None,
        _ => Some(full),
    }
}

/// `4.5` → "4,5"; inteiro sem casa decimal.
pub fn decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or_else(|| text.replace('.', ","))
}

/// `9840` → "9.840".
pub fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    if value < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn file_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    match bytes {
        b if b < KB => format!("{b} B"),
        b if b < KB * KB => format!("{} KB", b / KB),
        b if b < KB * KB * KB => format!("{} MB", decimal(b as f64 / (KB * KB) as f64)),
        b => format!("{} GB", decimal(b as f64 / (KB * KB * KB) as f64)),
    }
}

/// Texto sob a capa numa prateleira.
pub fn caption(book: &Book) -> String {
    caption_with_fallback(book, if book.read { "lido" } else { "para ler" })
}

pub fn caption_with_fallback(book: &Book, fallback: &str) -> String {
    if let Some(rating) = book.rating {
        return format!("★ {}", decimal(rating));
    }
    match book.pages.filter(|p| *p > 0) {
        Some(pages) => format!("{pages} p."),
        None => fallback.into(),
    }
}

/// Legenda curta de RI-03. A leitura mais recente determina o estado (RN-02).
pub fn reading_caption(book: &Book, status: ReadingStatus, progress: Option<ReadingProgress>, lang: UiLanguage) -> String {
    if status.is_in_progress() {
        let percent = progress.and_then(|p| p.percentage.or_else(|| {
            let (Some(page), Some(total)) = (p.current_page, book.pages.filter(|n| *n > 0)) else {
                return None;
            };
            Some(((i64::from(page) * 100 / i64::from(total)).clamp(0, 100)) as i32)
        }));
        if let Some(percent) = percent {
            return match (status, lang) {
                (ReadingStatus::Paused, UiLanguage::Pt) => format!("Pausado · {percent}%"),
                (ReadingStatus::Paused, UiLanguage::En) => format!("Paused · {percent}%"),
                (_, UiLanguage::Pt) => format!("{percent}% lido"),
                (_, UiLanguage::En) => format!("{percent}% read"),
            };
        }
        if let Some(page) = progress.and_then(|p| p.current_page) {
            return match lang {
                UiLanguage::Pt => format!("Página {page}"),
                UiLanguage::En => format!("Page {page}"),
            };
        }
    }
    if status == ReadingStatus::Read {
        if let Some(rating) = book.rating {
            return format!("★ {}", decimal(rating));
        }
    }
    status.label(lang).into()
}

/// Cor da capa de reserva (0–11), estável por título.
pub fn cover_color(title: &str) -> usize {
    let hash = title
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    (hash % 12) as usize
}

/// Altura da capa numa prateleira, pelo número de páginas: livros grossos ficam mais altos, como
/// numa estante de verdade. Sem contagem, a altura do meio.
pub fn cover_height(pages: Option<i32>) -> i32 {
    const SHORT: i32 = 172;
    const TALL: i32 = 214;
    match pages.filter(|p| *p > 0) {
        None => (SHORT + TALL) / 2,
        Some(p) => SHORT + (TALL - SHORT) * p.clamp(80, 720).saturating_sub(80) / (720 - 80),
    }
}

/// Situação do livro na estante, como aparece em destaque (sobretítulo).
pub fn shelf_status(book: &Book) -> &'static str {
    if book.read {
        "Lido"
    } else {
        "Para ler"
    }
}

/// Linha da nota nos detalhes rápidos.
pub fn rating_line(rating: Option<f64>) -> String {
    match rating {
        Some(value) => format!("★ {} · sua nota", decimal(value)),
        None => "Ainda sem nota sua".into(),
    }
}

/// Autor, ano e páginas, só com o que existe.
pub fn byline(book: &Book) -> String {
    let mut parts = Vec::new();
    if !book.authors.is_empty() {
        parts.push(book.authors.clone());
    }
    parts.extend(book.year.map(|y| y.to_string()));
    parts.extend(book.pages.filter(|p| *p > 0).map(pages_label));
    parts.join(" · ")
}

/// "1 página", "264 páginas".
pub fn pages_label(pages: i32) -> String {
    if pages == 1 { "1 página".into() } else { format!("{pages} páginas") }
}

mod order;
pub use order::BookOrder;

#[cfg(test)]
mod presentation_tests {
    use super::*;

    fn book(pages: Option<i32>) -> Book {
        Book {
            id: 1,
            title: "T".into(),
            authors: "A".into(),
            year: None,
            pages,
            language: None,
            tags: Vec::new(),
            read: false,
            rating: None,
            cover_path: None,
            has_file: false,
        }
    }

    #[test]
    fn reading_filters_intersect_search_and_distinguish_missing_ratings() {
        let mut snapshot = tests_snapshot();
        snapshot.books[0].rating = Some(4.5);
        snapshot.books[1].rating = Some(4.0);
        snapshot.books[2].rating = None;
        let dates = mai_app::EditionDates::from([(1, mai_app::ReadingDates {
            start: Some("2024-12-31".into()), finish: Some("2025-01-01".into()),
        })]);
        let ids = |filter, found| filtered_library(&snapshot, &filter, found, &Default::default(),
            &Default::default(), &dates).into_iter().map(|b| b.id).collect::<Vec<_>>();
        assert_eq!(ids(Filter::StartedIn("2024".into()), None), [1]);
        assert_eq!(ids(Filter::FinishedIn("2025".into()), None), [1]);
        assert!(ids(Filter::FinishedIn("2024".into()), None).is_empty());
        assert_eq!(ids(Filter::MinimumHalfStars(9), None), [1]);
        assert_eq!(ids(Filter::Unrated, None), [3]);
        assert!(ids(Filter::StartedIn("2024".into()), Some(&BTreeSet::from([2]))).is_empty());
    }

    fn tests_snapshot() -> Snapshot {
        let books = (1..=3)
            .map(|id| {
                let mut b = book(None);
                b.id = id;
                b
            })
            .collect();
        Snapshot {
            books,
            collections: vec![],
            stats: mai_core::domain::LibraryStats {
                work_count: 0, edition_count: 3, file_count: 0, author_count: 0, format_count: 0,
                read_count: 0, unread_count: 3, total_pages: 0, pages_with_count: 0,
                avg_pages: None, max_pages: None, max_pages_title: None, reading_hours: None,
                pages_per_hour: 40.0, total_file_bytes: 0, avg_file_bytes: None,
                year_min: None, year_max: None, top_authors: vec![], top_series: vec![],
                series_without_gaps: 0, series_with_gaps: 0, series_unknown: 0,
                tag_counts: vec![], format_counts: vec![], year_counts: vec![], missing_year_count: 0,
            },
            tasks: vec![],
            db_path: Default::default(),
            db_bytes: 0,
        }
    }

    #[test]
    fn reading_captions_follow_current_state_and_available_progress() {
        let mut b = book(Some(200));
        b.rating = Some(4.5);
        let page = ReadingProgress { current_page: Some(50), percentage: None };
        let percent = ReadingProgress { current_page: None, percentage: Some(73) };
        assert_eq!(reading_caption(&b, ReadingStatus::Reading, Some(page), UiLanguage::Pt), "25% lido");
        assert_eq!(reading_caption(&b, ReadingStatus::Paused, Some(percent), UiLanguage::En), "Paused · 73%");
        assert_eq!(reading_caption(&b, ReadingStatus::Read, Some(percent), UiLanguage::Pt), "★ 4,5");
        assert_eq!(reading_caption(&b, ReadingStatus::WantToRead, None, UiLanguage::Pt), "Quero ler");
        assert_eq!(reading_caption(&b, ReadingStatus::Abandoned, Some(page), UiLanguage::En), "Abandoned");
        b.pages = None;
        assert_eq!(reading_caption(&b, ReadingStatus::Reading, Some(page), UiLanguage::Pt), "Página 50");
    }

    #[test]
    fn cover_height_grows_with_pages_and_stays_in_range() {
        assert_eq!(cover_height(None), 193);
        assert_eq!(cover_height(Some(0)), 193);
        assert_eq!(cover_height(Some(-5)), 193);
        assert_eq!(cover_height(Some(40)), 172);
        assert_eq!(cover_height(Some(80)), 172);
        assert_eq!(cover_height(Some(720)), 214);
        assert_eq!(cover_height(Some(5000)), 214);
        assert_eq!(cover_height(Some(i32::MAX)), 214);
        assert!(cover_height(Some(200)) < cover_height(Some(400)));
    }

    #[test]
    fn language_follows_the_system_locale_with_portuguese_as_default() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
        };
        assert_eq!(language_from_locale(env(&[])), UiLanguage::Pt);
        assert_eq!(language_from_locale(env(&[("LANG", "pt_BR.UTF-8")])), UiLanguage::Pt);
        assert_eq!(language_from_locale(env(&[("LANG", "en_US.UTF-8")])), UiLanguage::En);
        assert_eq!(language_from_locale(env(&[("LANG", "C.UTF-8")])), UiLanguage::Pt);
        assert_eq!(language_from_locale(env(&[("LANG", "de_DE")])), UiLanguage::Pt);
        // LC_ALL vence LANG; valor vazio é ignorado.
        let both = env(&[("LC_ALL", "en_GB"), ("LANG", "pt_BR")]);
        assert_eq!(language_from_locale(both), UiLanguage::En);
        let empty = env(&[("LC_ALL", ""), ("LANG", "en_US")]);
        assert_eq!(language_from_locale(empty), UiLanguage::En);
    }

    #[test]
    fn paused_books_have_their_own_shelf_and_respect_search_results() {
        let mut other = book(None);
        other.id = 2;
        let snapshot = Snapshot {
            books: vec![book(None), other],
            collections: vec![],
            stats: mai_core::domain::LibraryStats {
                work_count: 0, edition_count: 2, file_count: 0, author_count: 0, format_count: 0,
                read_count: 0, unread_count: 2, total_pages: 0, pages_with_count: 0,
                avg_pages: None, max_pages: None, max_pages_title: None, reading_hours: None,
                pages_per_hour: 40.0, total_file_bytes: 0, avg_file_bytes: None,
                year_min: None, year_max: None, top_authors: vec![], top_series: vec![],
                series_without_gaps: 0, series_with_gaps: 0, series_unknown: 0,
                tag_counts: vec![], format_counts: vec![], year_counts: vec![], missing_year_count: 0,
            },
            tasks: vec![],
            db_path: Default::default(),
            db_bytes: 0,
        };
        let statuses = ReadingStatuses::from([(1, ReadingStatus::Paused), (2, ReadingStatus::WantToRead)]);
        let shelves = library_shelves_with_statuses(&snapshot, &statuses, UiLanguage::Pt);
        assert_eq!(shelves.iter().find(|s| s.title == "Pausado").unwrap().books, [1]);
        assert_eq!(shelves.iter().find(|s| s.title == "Quero ler").unwrap().books, [2]);
        let shelves = library_shelves_with_statuses(&snapshot, &statuses, UiLanguage::En);
        assert_eq!(shelves.iter().find(|s| s.title == "Paused").unwrap().books, [1]);
        let paused = Filter::ReadingStatus(ReadingStatus::Paused);
        assert!(filtered_with_statuses(&snapshot, &paused, Some(&BTreeSet::from([2])), &statuses).is_empty());
    }

    #[test]
    fn home_prioritizes_reading_without_repeating_the_feature_or_hiding_the_preview_limit() {
        let mut snapshot = tests_snapshot();
        let statuses = ReadingStatuses::from([(1, ReadingStatus::Reading), (3, ReadingStatus::Reading)]);
        let home = home_shelves_with_statuses(&snapshot, &statuses, UiLanguage::Pt);
        assert_eq!(home[0].books, [3]);
        assert_eq!(home[1].books, [2]);

        snapshot.books.truncate(1);
        assert!(home_shelves_with_statuses(&snapshot, &statuses, UiLanguage::Pt).is_empty());
        snapshot.books.extend((2..=28).map(|id| Book { id, ..book(None) }));
        let library = library_shelves_with_statuses(&snapshot, &statuses, UiLanguage::Pt);
        let shelf = library.iter().find(|s| s.title == "Quero ler").unwrap();
        assert_eq!(shelf.books.len(), SHELF_LIMIT);
        assert!(shelf.subtitle.contains("24 de 26 itens"));
    }

    /// LA-2: o filtro por grupo e os chips, que só aparecem com mais de um grupo no acervo.
    #[test]
    fn la2_kind_filter_and_counts() {
        let mut snapshot = tests_snapshot();
        let none = ReadingStatuses::new();
        let ids = |books: Vec<&Book>| books.iter().map(|b| b.id).collect::<Vec<_>>();
        // Sem tipos lidos, tudo é livro: um grupo só, nenhum chip.
        assert!(kind_counts(&snapshot, &ItemKinds::new()).is_empty());
        assert_eq!(ids(filtered_with(&snapshot, &Filter::Kind(Kind::Book), None, &none, &ItemKinds::new())), [1, 2, 3]);
        let kinds = ItemKinds::from([(2, Kind::Article), (3, Kind::Other)]);
        assert_eq!(kind_counts(&snapshot, &kinds), [(Kind::Book, 1), (Kind::Article, 1), (Kind::Other, 1)]);
        assert_eq!(ids(filtered_with(&snapshot, &Filter::Kind(Kind::Article), None, &none, &kinds)), [2]);
        assert_eq!(ids(filtered_with(&snapshot, &Filter::Kind(Kind::Book), None, &none, &kinds)), [1]);
        // A busca continua restringindo.
        let found = BTreeSet::from([1]);
        assert!(filtered_with(&snapshot, &Filter::Kind(Kind::Article), Some(&found), &none, &kinds).is_empty());
        // Sem outros, o chip "Outros" some; com um grupo só, somem todos.
        let kinds = ItemKinds::from([(2, Kind::Article)]);
        assert_eq!(kind_counts(&snapshot, &kinds), [(Kind::Book, 2), (Kind::Article, 1)]);
        snapshot.books.retain(|b| b.id == 2);
        assert!(kind_counts(&snapshot, &kinds).is_empty());
    }

    #[test]
    fn rating_and_byline_only_show_what_exists() {
        assert_eq!(rating_line(None), "Ainda sem nota sua");
        assert_eq!(rating_line(Some(4.5)), "★ 4,5 · sua nota");
        assert_eq!(rating_line(Some(3.0)), "★ 3 · sua nota");
        let mut b = book(Some(264));
        assert_eq!(byline(&b), "A · 264 páginas");
        b.year = Some(2019);
        assert_eq!(byline(&b), "A · 2019 · 264 páginas");
        b.authors.clear();
        b.pages = Some(0);
        assert_eq!(byline(&b), "2019");
        b.pages = Some(1);
        assert_eq!(byline(&b), "2019 · 1 página");
        b.pages = Some(0);
        assert_eq!(shelf_status(&b), "Para ler");
        b.read = true;
        assert_eq!(shelf_status(&b), "Lido");
    }
}
