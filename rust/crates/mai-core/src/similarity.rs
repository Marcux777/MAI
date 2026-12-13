//! Random Indexing com contexto por documento. Ver docs/specs/organizacao-07.md.
use serde::Serialize;
use std::collections::{HashMap, HashSet};

pub const MAX_DOCS: usize = 10000;
type Vector = [f32; 256];
pub struct Record {
    pub id: i64,
    pub title: String,
    pub keywords: String,
    pub summary: String,
}
#[derive(Debug, Serialize)]
pub struct Match {
    pub edition_id: i64,
    pub title: String,
    pub score: f32,
    pub fields: Vec<&'static str>,
}
#[derive(Debug, Serialize)]
pub struct Results {
    pub model: &'static str,
    pub fields: Vec<&'static str>,
    pub neighbors: Vec<Match>,
}
impl Record {
    fn fields(&self) -> Vec<&'static str> {
        [
            ("title", &self.title),
            ("keyword", &self.keywords),
            ("abstract", &self.summary),
        ]
        .into_iter()
        .filter_map(|(k, v)| (!v.trim().is_empty()).then_some(k))
        .collect()
    }
    fn tokens(&self) -> Vec<String> {
        let text = format!("{} {} {}", self.title, self.keywords, self.summary);
        let text: String = text
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect();
        let normalized = crate::text::normalize(&text);
        let mut seen = HashSet::new();
        normalized
            .split_whitespace()
            .filter(|&t| {
                (3..=48).contains(&t.chars().count())
                    && !matches!(
                        t,
                        "uma"
                            | "um"
                            | "para"
                            | "por"
                            | "das"
                            | "dos"
                            | "com"
                            | "que"
                            | "sobre"
                            | "entre"
                            | "como"
                            | "the"
                            | "and"
                            | "for"
                            | "from"
                            | "with"
                            | "this"
                            | "that"
                            | "are"
                            | "into"
                    )
                    && seen.insert(t)
            })
            .take(96)
            .map(str::to_owned)
            .collect()
    }
}
fn project(v: &mut Vector, word: &str, weight: f32) {
    let mut state = word.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    for _ in 0..8 {
        state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = state;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        x ^= x >> 31;
        v[(x & 255) as usize] += if x & 256 == 0 { weight } else { -weight };
    }
}
fn unit(mut v: Vector) -> Vector {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0. {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}
fn add(v: &mut Vector, other: &Vector, weight: f32) {
    for (x, y) in v.iter_mut().zip(other) {
        *x += weight * y
    }
}
struct Term {
    word: String,
    df: usize,
    idf: f32,
    context: Vector,
}
pub fn similar(records: &[Record], id: i64) -> Result<Results, &'static str> {
    rank(records, Some(id), None)
}
pub fn search(records: &[Record], query: &str) -> Result<Results, &'static str> {
    if query.trim().is_empty() || query.len() > 400 || query.chars().any(char::is_control) {
        return Err("Informe um tema de até 400 bytes.");
    }
    let record = Record {
        id: 0,
        title: query.into(),
        keywords: String::new(),
        summary: String::new(),
    };
    rank(records, None, Some(record.tokens()))
}
fn rank(
    records: &[Record],
    id: Option<i64>,
    tokens: Option<Vec<String>>,
) -> Result<Results, &'static str> {
    if records.len() > MAX_DOCS {
        return Err("O limite para similaridade é de 10.000 edições ativas.");
    }
    let mut index = HashMap::new();
    let mut terms = Vec::new();
    let mut docs = Vec::new();
    for record in records {
        let mut ids = Vec::new();
        for token in record.tokens() {
            let key = *index.entry(token.clone()).or_insert_with(|| {
                terms.push(Term {
                    word: token,
                    df: 0,
                    idf: 0.,
                    context: [0.; 256],
                });
                terms.len() - 1
            });
            if terms.len() > 100000 {
                return Err("O limite para similaridade é de 100.000 termos diferentes.");
            }
            terms[key].df += 1;
            ids.push(key);
        }
        docs.push(ids);
    }
    for term in &mut terms {
        term.idf = 1. + (((records.len() + 1) as f32) / ((term.df + 1) as f32)).ln();
    }
    for doc in &docs {
        let mut raw = [0.; 256];
        for &key in doc {
            let t = &terms[key];
            project(&mut raw, &t.word, t.idf);
        }
        let context = unit(raw);
        for &key in doc {
            add(&mut terms[key].context, &context, 1.)
        }
    }
    let embed = |doc: &[usize]| {
        let mut v = [0.; 256];
        for &key in doc {
            let t = &terms[key];
            add(&mut v, &t.context, t.idf / (t.df as f32));
        }
        unit(v)
    };
    let (query, fields) = if let Some(tokens) = tokens {
        let ids = tokens
            .iter()
            .filter_map(|t| index.get(t).copied())
            .collect::<Vec<_>>();
        (embed(&ids), vec!["query"])
    } else {
        let idx = records
            .iter()
            .position(|r| Some(r.id) == id)
            .ok_or("Edição indisponível.")?;
        (embed(&docs[idx]), records[idx].fields())
    };
    let mut neighbors = Vec::new();
    for (doc, r) in docs.iter().zip(records) {
        if Some(r.id) == id || doc.is_empty() {
            continue;
        }
        let score = query
            .iter()
            .zip(embed(doc))
            .map(|(a, b)| a * b)
            .sum::<f32>()
            .min(1.);
        if score >= 0.25 {
            neighbors.push(Match {
                edition_id: r.id,
                title: r.title.clone(),
                score,
                fields: r.fields(),
            })
        }
    }
    neighbors.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.edition_id.cmp(&b.edition_id))
    });
    neighbors.truncate(10);
    Ok(Results {
        model: "RI-256 v1",
        fields,
        neighbors,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indirect_context_and_empty_query() {
        let docs: Vec<_> = ["avião", "aeronave", "avião aeronave", "higiene", "the"]
            .into_iter()
            .enumerate()
            .map(|(i, title)| Record {
                id: i as i64,
                title: title.into(),
                keywords: String::new(),
                summary: String::new(),
            })
            .collect();
        assert_eq!(
            similar(&docs, 0)
                .unwrap()
                .neighbors
                .iter()
                .map(|r| r.edition_id)
                .collect::<Vec<_>>(),
            [2, 1]
        );
        assert!(search(&docs, "avião")
            .unwrap()
            .neighbors
            .iter()
            .any(|n| n.edition_id == 1));
        assert!(search(&docs, "inexistente").unwrap().neighbors.is_empty());
        assert!(similar(&docs, 4).unwrap().neighbors.is_empty());
        assert!(similar(&docs[..2], 0).unwrap().neighbors.is_empty());
    }
}
