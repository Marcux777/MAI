//! Evidências vinculadas à versão do texto em que a seleção foi feita.
use crate::{reader::Document, AppError, Library};
pub use db::{Annotation, EVIDENCE_PAGE};
pub const EVIDENCE_TERM_BYTES: usize = 400;
use mai_db::annotations as db;
pub const FIELDS: [&str; 11] = [
    "Nota",
    "Problema",
    "Objetivo",
    "Método",
    "Algoritmos",
    "Dados",
    "Métricas",
    "Resultados",
    "Limitações",
    "Lacunas",
    "Relevância",
];
pub const COLORS: [&str; 4] = ["yellow", "green", "blue", "pink"];
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub unit: u32,
    pub start_byte: usize,
    pub quote: String,
    pub field: String,
    pub color: String,
    pub comment: String,
}

fn validate(color: &str, comment: &str) -> Result<(), AppError> {
    if !COLORS.contains(&color) || comment.len() > 4000 || comment.contains('\0') {
        return Err(AppError::BookInput(
            "Cor inválida ou comentário acima de 4000 bytes.",
        ));
    }
    Ok(())
}
impl AnnotationLink for Annotation {
    fn verify(&self, doc: &Document) -> bool {
        self.linked
            && self.file_id == doc.id()
            && self.edition_id == doc.edition()
            && self.sha == doc.source.sha
            && doc
                .text(self.unit)
                .and_then(|s| s.get(self.start_byte..))
                .is_some_and(|s| s.starts_with(&self.quote))
    }
}
pub trait AnnotationLink {
    fn verify(&self, doc: &Document) -> bool;
}
impl Library {
    pub fn annotate(
        &self,
        doc: &Document,
        sel: &Selection,
        agent: bool,
    ) -> Result<String, AppError> {
        validate(&sel.color, &sel.comment)?;
        if !FIELDS.contains(&sel.field.as_str())
            || sel.quote.trim().is_empty()
            || sel.quote.len() > 2000
            || sel.quote.contains('\0')
            || !doc
                .text(sel.unit)
                .and_then(|p| p.get(sel.start_byte..))
                .is_some_and(|p| p.starts_with(&sel.quote))
        {
            return Err(AppError::BookInput(
                "Confira o campo, a posição e o trecho literal de até 2000 bytes.",
            ));
        }
        doc.checked(self)?;
        let origin = if agent { "agent" } else { "user" };
        let id = uuid::Uuid::new_v4().to_string();
        let a = Annotation {
            id: id.clone(),
            edition_id: doc.edition(),
            file_id: doc.id(),
            sha: doc.source.sha.clone(),
            title: doc.title.clone(),
            unit: sel.unit,
            start_byte: sel.start_byte,
            quote: sel.quote.clone(),
            color: sel.color.clone(),
            field: sel.field.clone(),
            comment: sel.comment.clone(),
            creator: origin.into(),
            analyst: origin.into(),
            revision: 1,
            linked: true,
        };
        self.pool()
            .write_immediate(|c| {
                if agent && db::indexed(c, doc.edition(), doc.id(), a.unit)?.0 != doc.stamp {
                    return Err(mai_core::ports::PortError::NotFound("índice".into()));
                }
                db::add(c, &doc.source, &a)
            })
            .map_err(|e| match e {
                mai_core::ports::PortError::Conflict(_) => {
                    AppError::BookInput("Já existe um destaque nesse trecho para esse campo.")
                }
                other => other.into(),
            })?;
        Ok(id)
    }
    pub fn revise_annotation(
        &self,
        a: &Annotation,
        change: Option<(&str, &str)>,
    ) -> Result<(), AppError> {
        if let Some((color, comment)) = change {
            validate(color, comment)?
        }
        if !self.pool().write_immediate(|c| db::revise(c, a, change))? {
            return Err(AppError::BookInput(
                "Anotação alterada ou excluída. Reabra a consulta.",
            ));
        }
        Ok(())
    }
    fn validate_evidence(ids: &[i64], term: &str, offset: usize) -> Result<(), AppError> {
        if ids.is_empty()
            || ids.len() > 50
            || ids.iter().any(|i| *i <= 0)
            || term.len() > EVIDENCE_TERM_BYTES
            || term.contains('\0')
            || offset > i64::MAX as usize
        {
            return Err(AppError::BookInput(
                "Selecione de uma a 50 edições e confira o filtro.",
            ));
        }
        Ok(())
    }
    pub fn evidence(
        &self,
        ids: &[i64],
        term: &str,
        offset: usize,
    ) -> Result<Vec<Annotation>, AppError> {
        Self::validate_evidence(ids, term, offset)?;
        self.pool()
            .read(|c| db::list(c, ids, term, offset, None))
            .map_err(Into::into)
    }
    pub fn evidence_page(
        &self,
        ids: &[i64],
        term: &str,
        offset: usize,
    ) -> Result<(Vec<Annotation>, bool), AppError> {
        Self::validate_evidence(ids, term, offset)?;
        self.pool()
            .read(|c| db::evidence_page(c, ids, term, offset))
            .map_err(Into::into)
    }
    pub fn page_notes(&self, doc: &Document, n: u32) -> Result<Vec<Annotation>, AppError> {
        doc.checked(self)?;
        let rows = self
            .pool()
            .read(|c| db::list(c, &[doc.edition()], "", 0, Some((doc.id(), n))))?;
        if rows.len() > 500 {
            return Err(AppError::BookInput(
                "Mais de 500 destaques. Consulte o fichamento.",
            ));
        }
        if rows.iter().any(|a| !a.verify(doc)) {
            return Err(AppError::BookInput(
                "O texto desta página mudou. Confira as anotações.",
            ));
        }
        Ok(rows)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matrix_offers_another_page_only_for_an_extra_match() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let path = home.join("Lista.txt");
        std::fs::write(&path, "X ".repeat(EVIDENCE_PAGE + 1)).unwrap();
        lib.import_selected_file(&path, &crate::local_extractor(), &[]);
        let source = lib.pool().read(mai_db::fulltext::sources).unwrap().remove(0);
        let doc = lib.document(source.edition, source.id).unwrap();
        let ids = [source.edition];
        for i in 0..=EVIDENCE_PAGE {
            let sel = Selection {
                unit: 1,
                start_byte: 2 * i,
                quote: "X".into(),
                color: "blue".into(),
                field: "Nota".into(),
                comment: if i < EVIDENCE_PAGE { "Grupo" } else { "Fim" }.into(),
            };
            lib.annotate(&doc, &sel, false).unwrap();
        }
        let (first, more) = lib.evidence_page(&ids, "", 0).unwrap();
        assert!(more);
        assert_eq!(first.len(), EVIDENCE_PAGE);
        assert_eq!(lib.evidence(&ids, "", 0).unwrap().len(), EVIDENCE_PAGE);
        let (filtered, more) = lib.evidence_page(&ids, "Grupo", 0).unwrap();
        assert!(!more);
        assert_eq!(filtered.len(), EVIDENCE_PAGE);
        let (last, more) = lib.evidence_page(&ids, "", EVIDENCE_PAGE).unwrap();
        assert!(!more);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].comment, "Fim");
        assert_eq!(lib.page_notes(&doc, 1).unwrap().len(), EVIDENCE_PAGE + 1);
    }

    #[test]
    fn verify_quote_authorship_conflict_and_detachment() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        for name in ["A", "B"] {
            let path = home.join(format!("{name}.txt"));
            std::fs::write(&path, format!("É uma fonte {name}")).unwrap();
            lib.import_selected_file(&path, &crate::local_extractor(), &[]);
        }
        lib.update_text_index(|_, _| {}).unwrap();
        let sources = lib.pool().read(mai_db::fulltext::sources).unwrap();
        let ids: Vec<_> = sources.iter().map(|s| s.edition).collect();
        for s in &sources {
            let doc = lib.document(s.edition, s.id).unwrap();
            let mut sel = Selection {
                unit: 1,
                start_byte: 1,
                quote: "uma fonte".into(),
                color: "blue".into(),
                field: "Método".into(),
                comment: "Análise".into(),
            };
            assert!(lib.annotate(&doc, &sel, false).is_err());
            sel.start_byte = 3;
            lib.annotate(&doc, &sel, true).unwrap();
            assert!(lib.annotate(&doc, &sel, true).is_err());
            let a = lib.page_notes(&doc, 1).unwrap().remove(0);
            lib.revise_annotation(&a, Some(("green", &a.comment)))
                .unwrap();
            assert!(lib.revise_annotation(&a, None).is_err());
            let changed = lib.page_notes(&doc, 1).unwrap().remove(0);
            assert_eq!(changed.analyst, "agent");
            lib.revise_annotation(&changed, Some(("yellow", "Revisado")))
                .unwrap();
        }
        let rows = lib.evidence(&ids, "revisado", 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .all(|a| a.creator == "agent" && a.analyst == "user"));
        assert!(!serde_json::to_string(&rows)
            .unwrap()
            .contains(&sources[0].sha));
        lib.pool()
            .write_immediate(|c| {
                c.execute(
                    "UPDATE file SET edition_id=NULL WHERE id=?1",
                    [sources[0].id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let old = lib.evidence(&ids[..1], "", 0).unwrap().remove(0);
        assert!(!old.linked);
        lib.revise_annotation(&old, None).unwrap();
        assert_eq!(lib.evidence(&ids, "", 0).unwrap().len(), 1);
    }
}
