//! Localizador explícito de PDF aberto. Não participa da busca automática.
use crate::PluginHttp;
use mai_core::ports::PortError;
use serde_json::Value;
use std::sync::{atomic::AtomicBool, Arc};

const BUCKET: &str = "pmc-oa-opendata.s3.amazonaws.com";
const SEARCH: &str = "https://www.ebi.ac.uk/europepmc/webservices/rest/search";

pub fn pdf_url(doi: &str, online: Arc<AtomicBool>) -> Result<Option<String>, PortError> {
    let doi = mai_core::ids::normalize_doi(doi)
        .filter(|doi| {
            doi.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"./_-();:".contains(&c))
        })
        .ok_or_else(|| {
            PortError::InvalidInput("DOI incompatível com a consulta Europe PMC".into())
        })?;
    let http = PluginHttp::europe_pmc(Arc::clone(&online));
    let query = vec![
        ("query".into(), format!("DOI:\"{doi}\"")),
        ("format".into(), "json".into()),
        ("resultType".into(), "core".into()),
        ("pageSize".into(), "1".into()),
    ];
    let Some(id) = http
        .get_json(SEARCH, query)?
        .and_then(|data| pick(&data, &doi))
    else {
        return Ok(None);
    };
    let repository = PluginHttp::new(&[BUCKET], online);
    let url = format!("https://{BUCKET}/{id}.1/{id}.1.json");
    Ok(repository
        .get_json(&url, vec![])?
        .and_then(|data| verified_pdf(&data, &id, &doi)))
}

fn verified_pdf(data: &Value, id: &str, doi: &str) -> Option<String> {
    let key = format!("{id}.1/{id}.1.pdf");
    if data["pmcid"] != id
        || data["version"] != 1
        || !data["doi"].as_str()?.eq_ignore_ascii_case(doi)
        || data["is_pmc_openaccess"] != true
        || data["is_retracted"] != false
        || data["pdf_url"].as_str()?.split('?').next()? != format!("s3://pmc-oa-opendata/{key}")
    {
        return None;
    }
    Some(format!("https://{BUCKET}/{key}"))
}

fn pick(data: &Value, doi: &str) -> Option<String> {
    let [article] = data["resultList"]["result"].as_array()?.as_slice() else {
        return None;
    };
    if !article["doi"].as_str()?.eq_ignore_ascii_case(doi) || article["isOpenAccess"] != "Y" {
        return None;
    }
    let pmcid = article["pmcid"].as_str()?.strip_prefix("PMC")?;
    if !(1..=12).contains(&pmcid.len()) || !pmcid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let url = format!("https://europepmc.org/articles/PMC{pmcid}?pdf=render");
    article["fullTextUrlList"]["fullTextUrl"]
        .as_array()?
        .iter()
        .any(|item| {
            item["availabilityCode"] == "OA" && item["documentStyle"] == "pdf" && item["url"] == url
        })
        .then(|| format!("PMC{pmcid}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_open_pdf_of_the_requested_doi() {
        let url = "https://europepmc.org/articles/PMC1817752?pdf=render";
        let doi = "10.1371/journal.pone.0000308";
        let mut data = json!({"resultList":{"result":[{
            "doi":doi,"isOpenAccess":"Y","pmcid":"PMC1817752",
            "fullTextUrlList":{"fullTextUrl":[{"documentStyle":"pdf","availabilityCode":"OA","url":url}]}
        }]}});
        assert_eq!(pick(&data, doi).as_deref(), Some("PMC1817752"));
        assert!(pick(&data, "10.1000/outro").is_none());
        for (key, value) in [
            ("documentStyle", "html"),
            ("availabilityCode", "S"),
            ("url", "https://example.org/p.pdf"),
            ("url", "https://europepmc.org/articles/PMC42?pdf=render"),
        ] {
            let mut changed = data.clone();
            changed["resultList"]["result"][0]["fullTextUrlList"]["fullTextUrl"][0][key] =
                json!(value);
            assert!(pick(&changed, doi).is_none());
        }
        data["resultList"]["result"][0]["isOpenAccess"] = json!("N");
        assert!(pick(&data, doi).is_none());
        assert!(pdf_url(doi, Arc::default()).is_err());
    }

    #[test]
    fn repository_requires_same_article_open_non_retracted_v1_and_exact_key() {
        let data = json!({"pmcid":"PMC42","version":1,"doi":"10.1000/item","is_pmc_openaccess":true,
            "is_retracted":false,"pdf_url":"s3://pmc-oa-opendata/PMC42.1/PMC42.1.pdf?md5=abc"});
        let read = |d: &Value| verified_pdf(d, "PMC42", "10.1000/item");
        assert_eq!(
            read(&data).unwrap(),
            "https://pmc-oa-opendata.s3.amazonaws.com/PMC42.1/PMC42.1.pdf"
        );
        for (field, value) in [
            ("pmcid", json!("PMC43")),
            ("version", json!(2)),
            ("doi", json!("10.1000/other")),
            ("is_retracted", json!(true)),
            ("is_pmc_openaccess", json!(false)),
            ("pdf_url", json!("s3://pmc-oa-opendata/PMC42.1/PMC42.2.pdf")),
        ] {
            let mut changed = data.clone();
            changed[field] = value;
            assert!(read(&changed).is_none());
            changed.as_object_mut().unwrap().remove(field);
            assert!(read(&changed).is_none());
        }
    }
}
