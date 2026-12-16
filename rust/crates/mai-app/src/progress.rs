//! Casos de uso de RF-PRG-01/02. A escrita usa a transação do pool e a validação pura do domínio.
use crate::{AppError, Library};
use mai_core::reading::Reading;
use mai_core::session::ReadingSession;

fn validate_session_date(date: &str, today: chrono::NaiveDate) -> Result<(), AppError> {
    match chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(day) if day <= today => Ok(()),
        _ => Err(AppError::Session(mai_core::session::SessionError::InvalidDate)),
    }
}

impl Library {
    fn set_reading_date(&self, edition_id: i64, number: i32, field: mai_db::reading::ReadingDateField, date: Option<&str>) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| mai_db::reading::set_date_conn(conn, edition_id, number, field, date))
            .map_err(|error| match error {
                mai_core::ports::PortError::InvalidInput(_) => AppError::InvalidReadingDate,
                other => AppError::from(other),
            })?;
        Ok(())
    }

    pub fn set_reading_start(&self, edition_id: i64, number: i32, date: Option<&str>) -> Result<(), AppError> {
        self.set_reading_date(edition_id, number, mai_db::reading::ReadingDateField::Started, date)
    }

    pub fn set_reading_finish(&self, edition_id: i64, number: i32, date: Option<&str>) -> Result<(), AppError> {
        self.set_reading_date(edition_id, number, mai_db::reading::ReadingDateField::Finished, date)
    }

    pub fn start_reread(&self, id: i64) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| {
            use mai_core::{ports::PortError, reading::ReadingStatus};
            if mai_db::reading::status_for_edition_conn(conn,id)? != Some(ReadingStatus::Read) {
                return Err(PortError::Conflict("leitura não concluída".into()));
            }
            mai_db::reading::start_reread_conn(conn,id)?;
            mai_db::reading::set_catalog_status_tx(conn,id,ReadingStatus::Reading)
        })?;
        Ok(())
    }

    pub fn set_stop_page(&self, id:i64, number:i32, page:i32) -> Result<(),AppError> {
        if page < 1 { return Err(AppError::BookInput("A página de parada deve ser positiva.")); }
        self.pool().write_immediate(|conn| mai_db::reading::set_stop_conn(conn,id,number,page))?;
        Ok(())
    }

    pub fn reading_ratings(&self, id:i64) -> Result<std::collections::BTreeMap<i32,f64>,AppError> {
        Ok(self.pool().read(|conn| mai_db::reading::ratings_conn(conn,Some(id)))?
            .into_iter().map(|(_,number,rating)| (number,rating)).collect())
    }

    pub fn readings(&self, edition_id: i64) -> Result<Vec<Reading>, AppError> {
        Ok(self
            .pool()
            .read(|conn| mai_db::reading::readings_for_edition_conn(conn, edition_id))?)
    }

    pub fn reading(&self, edition_id: i64, number: i32) -> Result<Reading, AppError> {
        Ok(self
            .pool()
            .read(|conn| mai_db::reading::reading_conn(conn, edition_id, number))?)
    }

    /// Page/percentage/clear share one contract; invalid combinations are rejected by the domain.
    pub fn set_reading_progress(
        &self,
        edition_id: i64,
        number: i32,
        page: Option<i32>,
        percentage: Option<i32>,
    ) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| {
            mai_db::reading::set_progress_conn(conn, edition_id, number, page, percentage)
        })?;
        Ok(())
    }

    pub fn create_reading_session(&self, edition_id: i64, reading_number: i32, date: &str, start_page: i32, end_page: i32, duration_seconds: i64) -> Result<i64, AppError> {
        validate_session_date(date, chrono::Local::now().date_naive())?;
        Ok(self.pool().write_immediate(|conn| mai_db::session::create_session_conn(
            conn, edition_id, reading_number, date, start_page, end_page, duration_seconds,
        ))?)
    }

    pub fn reading_sessions(&self, edition_id: i64, reading_number: i32) -> Result<Vec<ReadingSession>, AppError> {
        Ok(self.pool().read(|conn| mai_db::session::sessions_for_reading_conn(conn, edition_id, reading_number))?)
    }

    pub fn sessions_for_edition(&self, edition_id: i64) -> Result<Vec<ReadingSession>, AppError> {
        Ok(self.pool().read(|conn| mai_db::session::sessions_for_edition_conn(conn, edition_id))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mai_core::{ports::PortError, progress::ProgressError, reading::ReadingStatus};
    use std::os::unix::fs::DirBuilderExt;

    #[test]
    fn session_date_accepts_today_and_rejects_tomorrow() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        assert!(validate_session_date("2026-12-31", today).is_ok());
        assert!(matches!(
            validate_session_date("2027-01-01", today),
            Err(AppError::Session(mai_core::session::SessionError::InvalidDate))
        ));
    }

    #[test]
    fn future_session_leaves_history_and_progress_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library.register_book(crate::BookDraft {
            title: "Sessões".into(), pages: Some(100), ..Default::default()
        }).unwrap();
        library.set_reading_status(id, ReadingStatus::Reading).unwrap();
        library.set_reading_progress(id, 1, Some(20), None).unwrap();
        let tomorrow = chrono::Local::now().date_naive().succ_opt().unwrap().to_string();
        assert!(matches!(
            library.create_reading_session(id, 1, &tomorrow, 20, 35, 900),
            Err(AppError::Session(mai_core::session::SessionError::InvalidDate))
        ));
        assert!(library.reading_sessions(id, 1).unwrap().is_empty());
        assert_eq!(library.reading(id, 1).unwrap().current_page, Some(20));
    }

    #[test]
    fn preliminary_real_column_requires_authorization_and_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .unwrap();
        let dirs = crate::AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library
            .register_book(crate::BookDraft {
                title: "Legacy progress".into(),
                ..Default::default()
            })
            .unwrap();
        let config = library.config().clone();
        // Apenas este catálogo sintético é alterado para reproduzir a versão preliminar.
        library.pool().write_immediate(|conn| {
            let ddl: String = conn.query_row("SELECT sql FROM sqlite_master WHERE name='reading'", [], |r| r.get(0))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let old = ddl.replace("progress_percentage INTEGER", "progress_percentage REAL")
                .replace("typeof(progress_percentage) = 'integer' AND ", "");
            conn.execute_batch(&format!("DROP TABLE reading; {old};"))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            conn.execute("INSERT INTO reading(edition_id,number,status,progress_percentage) VALUES(?1,1,'paused',50.0)", [id])
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        }).unwrap();
        drop(library);
        let before = std::fs::read(&config.db_path).unwrap();
        assert!(matches!(
            Library::open(&dirs, config.clone()),
            Err(AppError::Catalog("db_upgrade_requires_authorization"))
        ));
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        assert_eq!(std::fs::read(&config.db_path).unwrap(), before);
        let (library, backup) =
            Library::open_upgrading(&dirs, config.clone(), &plan, &dirs.default_backups()).unwrap();
        assert!(backup.is_file());
        assert_eq!(
            library.reading(id, 1).unwrap().progress_percentage,
            Some(50)
        );
        drop(library);
        assert_eq!(Library::upgrade_plan(&config), Ok(None));
        assert!(std::fs::metadata(&backup).unwrap().len() > 0);
    }

    #[test]
    fn service_uses_current_total_and_survives_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .unwrap();
        let dirs = crate::AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library
            .register_book(crate::BookDraft {
                title: "Progress test".into(),
                pages: Some(100),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(10), None),
            Err(AppError::NotFound)
        );
        library
            .set_reading_status(id, ReadingStatus::Paused)
            .unwrap();
        library.set_reading_progress(id, 1, Some(80), None).unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(101), None),
            Err(AppError::Progress(ProgressError::BeyondTotal))
        );
        library
            .pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE edition SET pages=50 WHERE id=?1", [id])
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(80), None),
            Err(AppError::Progress(ProgressError::BeyondTotal))
        );
        library.set_reading_progress(id, 1, None, Some(0)).unwrap();
        let config = library.config().clone();
        drop(library);
        let library = Library::open(&dirs, config).unwrap();
        let r = library.reading(id, 1).unwrap();
        assert_eq!(
            (r.current_page, r.progress_percentage, r.status),
            (None, Some(0), ReadingStatus::Paused)
        );
        library.set_reading_progress(id, 1, None, None).unwrap();
        assert_eq!(library.reading(id, 1).unwrap().progress_percentage, None);
    }

    #[test]
    fn sessions_upgrade_requires_backup_and_preserves_existing_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library.register_book(crate::BookDraft { title: "Sessões".into(), pages: Some(100), ..Default::default() }).unwrap();
        library.set_reading_status(id, ReadingStatus::Reading).unwrap();
        library.set_reading_progress(id, 1, None, Some(20)).unwrap();
        library.pool().write_immediate(|conn| {
            conn.execute_batch("DROP INDEX idx_reading_session_reading_date; DROP TABLE reading_session;")
                .map_err(|e| PortError::Storage(e.to_string()))
        }).unwrap();
        let config = library.config().clone();
        drop(library);
        let before = std::fs::read(&config.db_path).unwrap();
        assert!(matches!(Library::open(&dirs, config.clone()), Err(AppError::Catalog("db_upgrade_requires_authorization"))));
        assert_eq!(std::fs::read(&config.db_path).unwrap(), before);
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        let (library, backup) = Library::open_upgrading(&dirs, config.clone(), &plan, &dirs.default_backups()).unwrap();
        assert!(backup.is_file());
        assert_eq!(library.reading(id, 1).unwrap().progress_percentage, Some(20));
        library.create_reading_session(id, 1, "2026-12-11", 20, 35, 900).unwrap();
        assert_eq!(library.reading(id, 1).unwrap().current_page, Some(35));
        assert_eq!(library.reading(id, 1).unwrap().progress_percentage, None);
        drop(library);
        let reopened = Library::open(&dirs, config).unwrap();
        assert_eq!(reopened.reading_sessions(id, 1).unwrap().len(), 1);
    }
}
