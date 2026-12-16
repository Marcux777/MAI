use std::{borrow::Borrow, cmp::Reverse};

use mai_core::text::normalize;

use crate::Book;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BookOrder {
    #[default]
    Recent,
    Title,
    TitleDescending,
    Author,
    Rating,
    Started,
    Finished,
    Status,
    Shelf,
}

impl BookOrder {
    pub const ALL: [Self; 9] = [
        Self::Recent, Self::Title, Self::TitleDescending, Self::Author, Self::Rating,
        Self::Started, Self::Finished, Self::Status, Self::Shelf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => "Mais recentes",
            Self::Title => "Título A–Z",
            Self::TitleDescending => "Título Z–A",
            Self::Author => "Autor A–Z",
            Self::Rating => "Maior nota",
            Self::Started => "Início recente",
            Self::Finished => "Conclusão recente",
            Self::Status => "Status",
            Self::Shelf => "Estante A–Z",
        }
    }

    /// Recebe livros na ordem do acervo. Calcula as chaves textuais uma vez por livro.
    pub fn apply(self, books: &mut [impl Borrow<Book>], dates: &mai_app::EditionDates,
                 statuses: &crate::ReadingStatuses, collections: &[crate::Collection]) {
        match self {
            Self::Recent => {},
            Self::Started | Self::Finished => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                let date = dates.get(&b.id).and_then(|d| {
                    if self == Self::Started { d.start.as_deref() } else { d.finish.as_deref() }
                });
                (Reverse(date), normalize(&b.title), b.id)
            }),
            Self::Status => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                let status = crate::current_status(b, statuses);
                let rank = mai_core::reading::ReadingStatus::ALL.iter().position(|s| *s == status);
                (rank, normalize(&b.title), b.id)
            }),
            Self::Shelf => {
                let mut first = std::collections::HashMap::new();
                let mut shelves: Vec<_> = collections.iter().collect();
                shelves.sort_by_cached_key(|c| normalize(&c.name));
                for (rank, shelf) in shelves.iter().enumerate() {
                    for id in &shelf.books {
                        first.entry(*id).or_insert(rank);
                    }
                }
                books.sort_by_cached_key(|b| {
                    let b = b.borrow();
                    (first.get(&b.id).copied().unwrap_or(usize::MAX), normalize(&b.title), b.id)
                });
            }
            Self::Title => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                (normalize(&b.title), b.id)
            }),
            Self::TitleDescending => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                (Reverse(normalize(&b.title)), b.id)
            }),
            Self::Author => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                let author = normalize(&b.authors);
                (author.is_empty(), author, normalize(&b.title), b.id)
            }),
            Self::Rating => books.sort_by_cached_key(|b| {
                let b = b.borrow();
                let rating = b.rating.filter(|n| (0.0..=5.0).contains(n));
                (Reverse(rating.map(RatingKey)), normalize(&b.title), b.id)
            }),
        }
    }
}

struct RatingKey(f64);

impl PartialEq for RatingKey {
    fn eq(&self, other: &Self) -> bool { self.cmp(other).is_eq() }
}

impl Eq for RatingKey {}

impl PartialOrd for RatingKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

impl Ord for RatingKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.0.total_cmp(&other.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: i64, title: &str, author: &str, rating: Option<f64>) -> Book {
        Book {
            id, title: title.into(), authors: author.into(), year: None, pages: None, language: None,
            tags: vec![], read: false, rating, cover_path: None, has_file: false,
        }
    }

    #[test]
    fn reading_orders_use_dates_status_and_first_shelf_without_duplicating_books() {
        use mai_app::ReadingDates;
        use mai_core::reading::ReadingStatus;
        let source = [book(1, "A", "", None), book(2, "B", "", None), book(3, "C", "", None)];
        let dates = mai_app::EditionDates::from([
            (1, ReadingDates { start: None, finish: Some("2025-01-02".into()) }),
            (2, ReadingDates { start: Some("2024-12-31".into()), finish: Some("2025-02-01".into()) }),
            (3, ReadingDates { start: Some("2025-01-01".into()), finish: None }),
        ]);
        let statuses = crate::ReadingStatuses::from([(1, ReadingStatus::Read), (2, ReadingStatus::Reading)]);
        let shelves = [
            crate::Collection { id: 1, name: "Z".into(), books: vec![1, 2] },
            crate::Collection { id: 2, name: "Água".into(), books: vec![2] },
        ];
        for (order, expected) in [
            (BookOrder::Started, [3, 2, 1]), (BookOrder::Finished, [2, 1, 3]),
            (BookOrder::Status, [3, 2, 1]), (BookOrder::Shelf, [2, 1, 3]),
        ] {
            let mut books = source.clone();
            order.apply(&mut books, &dates, &statuses, &shelves);
            assert_eq!(books.map(|b| b.id), expected);
        }
    }

    #[test]
    fn order_respects_accents_ties_and_missing_values() {
        let z = book(3, "Zoologia", "", Some(2.0));
        let a = book(2, "Água", "Érico", Some(4.5));
        let e = book(1, "este livro", "Ana", Some(4.5));
        let n = book(4, "ábaco", "", None);
        let source = [&z, &a, &e, &n];
        for (order, expected) in [
            (BookOrder::Recent, [3, 2, 1, 4]),
            (BookOrder::Title, [4, 2, 1, 3]),
            (BookOrder::TitleDescending, [3, 1, 2, 4]),
            (BookOrder::Author, [1, 2, 4, 3]),
            (BookOrder::Rating, [2, 1, 3, 4]),
        ] {
            let mut actual = source;
            order.apply(&mut actual, &Default::default(), &Default::default(), &[]);
            assert_eq!(actual.map(|book| book.id), expected);
        }
    }
}
