use mai_core::domain::{
    BookFilter, BookPatch, BookRow, BulkUpdate, CollectionRow, CollectionsSummary, EditionDetail,
    LibraryStats, ReviewItem,
};
use mai_core::ports::{BookRepository, PortError};
use mai_core::social::{GoodreadsRow, GoodreadsSyncOptions, GoodreadsSyncResult};

use crate::books::{
    delete_editions_tx, get_detail_conn, list_books_conn, list_pending_reviews_conn,
    update_edition_tx, update_editions_bulk_tx,
};
use crate::collections::{
    add_collection_items_tx, create_collection_tx, delete_collection_tx, list_collections_conn,
    remove_collection_items_tx, rename_collection_tx,
};
use crate::pool::DbPool;
use crate::social::sync_goodreads_conn;
use crate::stats::get_library_stats_conn;

pub struct SqliteBookRepository<'a> {
    pool: &'a DbPool,
}

impl<'a> SqliteBookRepository<'a> {
    pub fn new(pool: &'a DbPool) -> Self {
        Self { pool }
    }

    pub fn list_pending_reviews(
        &self,
        min_score: f64,
        max_score: f64,
        inclusive_max: bool,
        limit: usize,
        offset: usize,
    ) -> Result<(i64, Vec<ReviewItem>), PortError> {
        self.pool.read(|conn| {
            list_pending_reviews_conn(conn, min_score, max_score, inclusive_max, limit, offset)
        })
    }
}

impl BookRepository for SqliteBookRepository<'_> {
    fn list_books(&self, filter: &BookFilter) -> Result<(i64, Vec<BookRow>), PortError> {
        self.pool.read(|conn| list_books_conn(conn, filter))
    }

    fn get_detail(&self, edition_id: i64) -> Result<Option<EditionDetail>, PortError> {
        self.pool.read(|conn| get_detail_conn(conn, edition_id))
    }

    fn update_edition(
        &self,
        edition_id: i64,
        patch: &BookPatch,
    ) -> Result<EditionDetail, PortError> {
        self.pool
            .write_immediate(|conn| update_edition_tx(conn, edition_id, patch))
    }

    fn update_editions_bulk(&self, bulk: &BulkUpdate) -> Result<usize, PortError> {
        self.pool
            .write_immediate(|conn| update_editions_bulk_tx(conn, bulk))
    }

    fn delete_editions(&self, edition_ids: &[i64]) -> Result<(usize, Vec<String>), PortError> {
        self.pool
            .write_immediate(|conn| delete_editions_tx(conn, edition_ids))
    }

    fn get_library_stats(&self, pages_per_hour: f64) -> Result<LibraryStats, PortError> {
        self.pool
            .read(|conn| get_library_stats_conn(conn, pages_per_hour))
    }

    fn list_collections(&self) -> Result<CollectionsSummary, PortError> {
        self.pool.read(list_collections_conn)
    }

    fn create_collection(
        &self,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<CollectionRow, PortError> {
        self.pool
            .write_immediate(|conn| create_collection_tx(conn, name, parent_id))
    }

    fn rename_collection(&self, collection_id: i64, name: &str) -> Result<(), PortError> {
        self.pool
            .write_immediate(|conn| rename_collection_tx(conn, collection_id, name))
    }

    fn delete_collection(&self, collection_id: i64) -> Result<bool, PortError> {
        self.pool
            .write_immediate(|conn| delete_collection_tx(conn, collection_id))
    }

    fn add_collection_items(
        &self,
        collection_id: i64,
        edition_ids: &[i64],
    ) -> Result<usize, PortError> {
        self.pool
            .write_immediate(|conn| add_collection_items_tx(conn, collection_id, edition_ids))
    }

    fn remove_collection_items(
        &self,
        collection_id: i64,
        edition_ids: &[i64],
    ) -> Result<usize, PortError> {
        self.pool
            .write_immediate(|conn| remove_collection_items_tx(conn, collection_id, edition_ids))
    }

    fn sync_goodreads(
        &self,
        rows: &[GoodreadsRow],
        options: &GoodreadsSyncOptions,
    ) -> Result<GoodreadsSyncResult, PortError> {
        if options.dry_run {
            self.pool.read(|conn| sync_goodreads_conn(conn, rows, options))
        } else {
            self.pool
                .write_immediate(|conn| sync_goodreads_conn(conn, rows, options))
        }
    }
}
