use std::collections::BTreeSet;
use std::path::PathBuf;

use mai_core::domain::{CountStat, LibraryStats};
use mai_desktop_core::*;

fn book(id: i64, read: bool, pages: Option<i32>, tags: &[&str], rating: Option<f64>) -> Book {
    Book {
        id,
        title: format!("Livro {id}"),
        authors: "Autora".into(),
        year: None,
        pages,
        language: Some(if id % 2 == 0 { "pt" } else { "en" }.into()),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        read,
        rating,
        cover_path: None,
        has_file: true,
    }
}

fn snapshot(books: Vec<Book>) -> Snapshot {
    Snapshot {
        stats: LibraryStats {
            work_count: 0,
            edition_count: books.len() as i64,
            file_count: 2,
            author_count: 1,
            format_count: 0,
            read_count: 0,
            unread_count: 0,
            total_pages: 0,
            pages_with_count: 0,
            avg_pages: None,
            max_pages: None,
            max_pages_title: None,
            reading_hours: None,
            pages_per_hour: 40.0,
            total_file_bytes: 0,
            avg_file_bytes: None,
            year_min: None,
            year_max: None,
            top_authors: vec![CountStat { label: "Autora".into(), count: 3 }],
            top_series: vec![],
            series_without_gaps: 0,
            series_with_gaps: 0,
            series_unknown: 0,
            tag_counts: vec![],
            format_counts: vec![],
            year_counts: vec![],
            missing_year_count: 0,
        },
        books,
        collections: vec![Collection { id: 7, name: "favoritos".into(), books: vec![3, 1] }],
        tasks: vec![],
        db_path: PathBuf::from("/x/mai.db"),
        db_bytes: 0,
    }
}

fn sample() -> Snapshot {
    snapshot(vec![
        book(1, true, Some(200), &["romance"], Some(5.0)),
        book(2, false, Some(201), &["romance", "ficção"], None),
        book(3, true, None, &[], Some(4.0)),
        book(4, false, Some(401), &["ficção"], None),
        book(5, false, None, &[], None),
    ])
}

fn ids(books: Vec<&Book>) -> Vec<i64> {
    books.iter().map(|b| b.id).collect()
}

#[test]
fn filters_and_search_results_combine() {
    let s = sample();
    assert_eq!(ids(filtered(&s, &Filter::All, None)), [1, 2, 3, 4, 5]);
    assert_eq!(ids(filtered(&s, &Filter::ToRead, None)), [2, 4, 5]);
    assert_eq!(ids(filtered(&s, &Filter::Read, None)), [1, 3]);
    assert_eq!(ids(filtered(&s, &Filter::Collection(7), None)), [1, 3]);
    assert!(filtered(&s, &Filter::Collection(99), None).is_empty());
    assert_eq!(ids(filtered(&s, &Filter::Tag("ficção".into()), None)), [2, 4]);
    let found = BTreeSet::from([4, 1]);
    assert_eq!(ids(filtered(&s, &Filter::ToRead, Some(&found))), [4]);
    assert!(filtered(&s, &Filter::All, Some(&BTreeSet::new())).is_empty());
}

#[test]
fn shelves_show_only_what_exists() {
    let s = sample();
    let titles: Vec<String> = home_shelves(&s).into_iter().map(|s| s.title).collect();
    assert_eq!(titles, ["Adicionados recentemente", "Para ler", "Lidos", "favoritos"]);
    assert!(home_shelves(&snapshot(vec![])).is_empty());
    let many = snapshot((1..=40).map(|i| book(i, false, None, &[], None)).collect());
    assert!(library_shelves(&many).iter().all(|s| s.books.len() <= SHELF_LIMIT));
    assert_eq!(library_shelves(&many)[0].subtitle, "40 livros não lidos");
}

#[test]
fn discover_filters_unread_books_and_the_draw_stays_inside_them() {
    let s = sample();
    let by = |size| ids(discover(&s, &Discover { size, ..Default::default() }));
    assert_eq!(by(Size::Any), [2, 4, 5]);
    assert_eq!(by(Size::Short), Vec::<i64>::new());
    assert_eq!(by(Size::Medium), [2]);
    assert_eq!(by(Size::Long), [4]);
    assert!(Size::Short.accepts(Some(200)) && !Size::Medium.accepts(Some(200)));
    assert!(Size::Medium.accepts(Some(400)) && !Size::Long.accepts(Some(400)));
    let want = Discover { tag: Some("romance".into()), language: Some("pt".into()), ..Default::default() };
    assert_eq!(ids(discover(&s, &want)), [2]);
    for seed in 0..200 {
        assert!([2, 4, 5].contains(&pick(&[2, 4, 5], seed).unwrap()));
    }
    let drawn: BTreeSet<i64> = (0..200).filter_map(|seed| pick(&[2, 4, 5], seed)).collect();
    assert_eq!(drawn.len(), 3);
    assert_eq!(pick(&[], 1), None);
}

#[test]
fn statistics_use_only_real_data() {
    let stats = statistics(&sample());
    assert_eq!((stats.books, stats.read, stats.pages_read, stats.files), (5, 2, 200, 2));
    assert_eq!(stats.average_rating, Some(4.5));
    assert_eq!(stats.tags, [("ficção".to_string(), 2), ("romance".to_string(), 2)]);
    let empty = statistics(&snapshot(vec![]));
    assert_eq!((empty.books, empty.average_rating), (0, None));
}

#[test]
fn stars_cycle_full_half_and_none() {
    assert_eq!(next_rating(None, 4), Some(4.0));
    assert_eq!(next_rating(Some(4.0), 4), Some(3.5));
    assert_eq!(next_rating(Some(3.5), 4), None);
    assert_eq!(next_rating(Some(2.0), 5), Some(5.0));
    assert_eq!(next_rating(Some(1.0), 1), Some(0.5));
}

#[test]
fn stale_answers_are_discarded_and_numbers_read_in_portuguese() {
    let mut generation = Generation::default();
    let first = generation.next();
    let second = generation.next();
    assert!(!generation.is_current(first));
    assert!(generation.is_current(second));
    assert_eq!(decimal(4.0), "4");
    assert_eq!(decimal(4.5), "4,5");
    assert_eq!(thousands(9840), "9.840");
    assert_eq!(thousands(1_000_000), "1.000.000");
    assert_eq!(thousands(12), "12");
    assert_eq!(file_size(86 * 1024 * 1024), "86 MB");
    assert_eq!(caption(&book(1, false, Some(96), &[], None)), "96 p.");
    assert_eq!(caption(&book(1, true, Some(96), &[], Some(3.5))), "★ 3,5");
    assert!(cover_color("Duna") < 12 && cover_color("Duna") == cover_color("Duna"));
    assert_eq!(Screen::Book(3).tab(), Screen::Library);
}
