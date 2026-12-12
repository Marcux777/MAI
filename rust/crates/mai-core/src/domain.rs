use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMetadata {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub identifiers: Vec<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub pages: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub source: String,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub publisher: Option<String>,
    pub language: Option<String>,
    pub ids: BTreeMap<String, String>,
    pub cover_url: Option<String>,
    pub pages: Option<i32>,
    pub author_ids: BTreeMap<String, BTreeMap<String, String>>,
    pub categories: Vec<String>,
    pub series: Option<String>,
    pub series_position: Option<f64>,
    pub payload_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredCandidate {
    pub stage: String,
    pub candidate: Candidate,
    pub score: f64,
    pub title_sim: f64,
    pub author_sim: f64,
}

/// Single serializer of `identify_result.candidates_json` (flat format of Python
/// `review/service.py::_candidate_to_dict`: `provider`, `title`, `authors`, ...).
pub fn candidates_to_json_value(ranked: &[ScoredCandidate]) -> Vec<serde_json::Value> {
    ranked
        .iter()
        .map(|sc| {
            serde_json::json!({
                "stage": sc.stage,
                "provider": sc.candidate.source,
                "score": sc.score,
                "title": sc.candidate.title,
                "authors": sc.candidate.authors,
                "ids": sc.candidate.ids,
                "publisher": sc.candidate.publisher,
                "year": sc.candidate.year,
                "pages": sc.candidate.pages,
                "language": sc.candidate.language,
                "cover_url": sc.candidate.cover_url,
                "categories": sc.candidate.categories,
                "series": sc.candidate.series,
                "series_position": sc.candidate.series_position,
            })
        })
        .collect()
}

pub fn candidates_to_json(ranked: &[ScoredCandidate]) -> String {
    serde_json::to_string(&candidates_to_json_value(ranked)).unwrap_or_else(|_| "[]".to_string())
}

/// Reads an entry of `candidates_json` in either format: flat (current) or the nested
/// `{stage, candidate:{source,..}, score,..}` written by earlier Rust builds (existing databases).
pub fn normalize_candidate_entry(entry: &serde_json::Value) -> serde_json::Value {
    let (Some(obj), Some(cand)) = (
        entry.as_object(),
        entry.get("candidate").and_then(|c| c.as_object()),
    ) else {
        return entry.clone();
    };
    let mut flat = serde_json::Map::new();
    flat.insert(
        "stage".into(),
        obj.get("stage").cloned().unwrap_or_else(|| "search".into()),
    );
    flat.insert(
        "provider".into(),
        cand.get("source")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    );
    flat.insert(
        "score".into(),
        obj.get("score").cloned().unwrap_or_else(|| 0.0.into()),
    );
    for key in [
        "title",
        "authors",
        "ids",
        "publisher",
        "year",
        "pages",
        "language",
        "cover_url",
        "categories",
        "series",
        "series_position",
    ] {
        flat.insert(
            key.into(),
            cand.get(key).cloned().unwrap_or(serde_json::Value::Null),
        );
    }
    serde_json::Value::Object(flat)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconcileOutcome {
    pub chosen: Option<Candidate>,
    pub top_score: f64,
    pub ranked: Vec<ScoredCandidate>,
    pub needs_review: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookRow {
    pub edition_id: i64,
    pub work_id: i64,
    pub title: String,
    pub authors: String,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub series: Option<String>,
    pub language: Option<String>,
    pub tags: String,
    pub fmt: Option<String>,
    pub added_at: Option<String>,
    pub file_path: Option<String>,
    pub cover_url: Option<String>,
    pub read_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentifierRow {
    pub scheme: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_host: Option<String>,
    pub id: i64,
    pub path: String,
    pub ext: Option<String>,
    pub size: Option<i64>,
    pub sha256: Option<String>,
    pub mime: Option<String>,
    pub drm: bool,
    pub added_at: Option<String>,
    pub last_seen: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderRow {
    pub provider: String,
    pub remote_id: Option<String>,
    pub score: Option<f64>,
    pub fetched_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalRatingRow {
    pub source: String,
    pub average: Option<f64>,
    pub count: Option<i64>,
    pub scale: Option<f64>,
    pub url: Option<String>,
    pub fetched_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryRow {
    pub stage: String,
    pub provider: String,
    pub score: Option<f64>,
    pub accepted: bool,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditionDetail {
    pub edition_id: i64,
    pub work_id: i64,
    pub title: String,
    pub subtitle: String,
    pub publisher: Option<String>,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub format: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub rating: Option<f64>,
    pub read_status: String,
    pub series: Option<String>,
    pub series_position: Option<f64>,
    pub tags: Vec<String>,
    pub identifiers: Vec<IdentifierRow>,
    pub files: Vec<FileRow>,
    pub providers: Vec<ProviderRow>,
    pub external_ratings: Vec<ExternalRatingRow>,
    pub history: Vec<HistoryRow>,
    /// Tipo e dados bibliográficos (decisao-csl, K6).
    #[serde(default)]
    pub csl: crate::csl::CslFacts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionRow {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub item_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionsSummary {
    pub total_editions: i64,
    pub unfiled_count: i64,
    pub items: Vec<CollectionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountStat {
    pub label: String,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YearStat {
    pub year: i32,
    pub count: i64,
}

/// 27-field LibraryStats matching `src/mai_qt/services.py` and spec REQ14.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryStats {
    pub work_count: i64,
    pub edition_count: i64,
    pub file_count: i64,
    pub author_count: i64,
    pub format_count: i64,
    pub read_count: i64,
    pub unread_count: i64,
    pub total_pages: i64,
    pub pages_with_count: i64,
    pub avg_pages: Option<f64>,
    pub max_pages: Option<i32>,
    pub max_pages_title: Option<String>,
    pub reading_hours: Option<f64>,
    pub pages_per_hour: f64,
    pub total_file_bytes: i64,
    pub avg_file_bytes: Option<f64>,
    pub year_min: Option<i32>,
    pub year_max: Option<i32>,
    pub top_authors: Vec<CountStat>,
    pub top_series: Vec<CountStat>,
    pub series_without_gaps: i64,
    pub series_with_gaps: i64,
    pub series_unknown: i64,
    pub tag_counts: Vec<CountStat>,
    pub format_counts: Vec<CountStat>,
    pub year_counts: Vec<YearStat>,
    pub missing_year_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookFilter {
    pub query: Option<String>,
    pub author: Option<String>,
    pub tag: Option<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub collection_id: Option<i64>,
    pub unfiled_only: bool,
    pub read_status: Option<String>,
    pub format: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

impl Default for BookFilter {
    fn default() -> Self {
        Self {
            query: None,
            author: None,
            tag: None,
            language: None,
            year: None,
            collection_id: None,
            unfiled_only: false,
            read_status: None,
            format: None,
            limit: 25,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BookPatch {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub publisher: Option<String>,
    pub pub_year: Option<i32>,
    pub pages: Option<i32>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub rating: Option<Option<f64>>,
    pub read_status: Option<String>,
    pub authors: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub identifiers: Option<Vec<(String, String)>>,
    pub series: Option<Option<String>>,
    pub series_position: Option<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BulkUpdate {
    pub edition_ids: Vec<i64>,
    pub tags: Option<Vec<String>>,
    pub merge_tags: bool,
    pub read_status: Option<String>,
    pub rating: Option<f64>,
    pub rating_set: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub edition_id: i64,
    pub work_title: String,
    pub edition_title: Option<String>,
    pub top_score_thousandths: i64,
    pub file_path: Option<String>,
    pub auto_accepted: bool,
    pub candidates_json: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: i64,
    pub kind: String,
    pub payload_json: Option<String>,
    pub status: String,
    pub result_json: Option<String>,
    pub attempts: i32,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizeManifestRecord {
    pub id: i64,
    pub created_at: Option<String>,
    pub template: String,
    pub root: String,
    pub status: String,
    pub watcher_state: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizeOpRecord {
    pub id: i64,
    pub manifest_id: i64,
    pub edition_id: i64,
    pub src_path: String,
    pub dst_path: String,
    pub reason: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub src_sha256: Option<String>,
    pub dst_sha256: Option<String>,
    pub displaced_file_id: Option<i64>,
    pub displaced_keep_path: Option<String>,
    pub staging_tmp_path: Option<String>,
    pub staging_tmp_dev: Option<i64>,
    pub staging_tmp_ino: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStatusSnapshot {
    pub watcher: String,
    pub queue: i64,
    pub running: i64,
    pub last_ingest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedMetadata {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub identifiers: Vec<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub pages: Option<i32>,
    pub format: Option<String>,
    pub drm: bool,
}
