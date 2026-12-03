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
}

impl BookOrder {
    pub const ALL: [Self; 5] = [Self::Recent, Self::Title, Self::TitleDescending, Self::Author, Self::Rating];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => "Mais recentes",
            Self::Title => "Título A–Z",
            Self::TitleDescending => "Título Z–A",
            Self::Author => "Autor A–Z",
            Self::Rating => "Maior nota",
        }
    }

    /// Recebe livros na ordem do acervo. Calcula as chaves textuais uma vez por livro.
    pub fn apply(self, books: &mut [impl Borrow<Book>]) {
        match self {
            Self::Recent => {},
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
            order.apply(&mut actual);
            assert_eq!(actual.map(|book| book.id), expected);
        }
    }
}
