//! Inserção por nome na caixa privada ou identificador da própria edição.
use crate::{AppDirs, AppError, AttachOutcome, DownloadError, Library, PdfSource, Privacy};
use mai_runtime::fs_anchored::{open_trusted_root_dir, openat_regular_readonly};
use serde_json::{json, Value};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const LOCAL: &str = "mai_attach_pdf";
const DOWNLOAD: &str = "mai_download_pdf";
const INBOX: &str = "Confira o PDF e a caixa de entrada privada da MAI (modo 0700).";

pub fn is_tool(name: &str) -> bool {
    matches!(name, LOCAL | DOWNLOAD)
}

pub fn definitions() -> [Value; 2] {
    let mut tools = [
        (LOCAL, "filename", "A pedido da pessoa, copia um PDF da pasta entrada-mcp. Informe só o nome do arquivo."),
        (DOWNLOAD, "identifier", "Somente a pedido da pessoa. Envia DOI ao OpenAlex (ou www.ebi.ac.uk com source=europe_pmc) ou ID ao arXiv e baixa o PDF de um domínio autorizado, que recebe seu IP."),
    ].map(|(name,key,description)| json!({
        "name":name,"description":description,
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":name==DOWNLOAD},
        "inputSchema":{"type":"object","required":["edition_id",key],"additionalProperties":false,
            "properties":{"edition_id":{"type":"integer","minimum":1},(key):{"type":"string","minLength":1,"maxLength":400}}}
    }));
    tools[1]["inputSchema"]["properties"]["source"] = json!({"type":"string","enum":["europe_pmc"],"description":"Somente para DOI comum. Envia o DOI a www.ebi.ac.uk e o PMCID a pmc-oa-opendata.s3.amazonaws.com para a versão 1. Ambos veem seu IP."});
    tools
}

pub fn hosts(enabled: bool) -> io::Result<Option<Vec<String>>> {
    if !enabled {
        return Ok(None);
    }
    let Some(raw) = std::env::var_os("MAI_MCP_PDF_HOSTS") else {
        return Ok(Some(vec![]));
    };
    let invalid =
        || io::Error::other("MAI_MCP_PDF_HOSTS exige domínios ASCII exatos separados por vírgula.");
    let list: Vec<_> = raw
        .to_str()
        .ok_or_else(invalid)?
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    if list.len() > 32 || list.iter().any(|h| !mai_core::plugin::valid_host(h)) {
        return Err(invalid());
    }
    Ok(Some(list))
}

pub fn intersection(
    client: Option<Vec<String>>,
    desktop: Option<&[String]>,
) -> Option<Vec<String>> {
    let desktop = desktop?;
    let mut allowed = client?;
    allowed.retain(|h| desktop.contains(h));
    Some(allowed)
}

fn inbox(dirs: &AppDirs, name: &str) -> Result<File, &'static str> {
    if name.starts_with('.')
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || !name.to_ascii_lowercase().ends_with(".pdf")
        || name.len() > 255
    {
        return Err("Use apenas o nome do PDF na caixa de entrada.");
    }
    let dir = File::from(open_trusted_root_dir(&dirs.data.join("entrada-mcp")).map_err(|_| INBOX)?);
    let root = dir.metadata().map_err(|_| INBOX)?;
    if root.mode() & 0o777 != 0o700 {
        return Err(INBOX);
    }
    let (file, _) = openat_regular_readonly(dir.as_raw_fd(), name).map_err(|_| INBOX)?;
    let meta = file.metadata().map_err(|_| INBOX)?;
    if meta.nlink() != 1 || meta.uid() != root.uid() {
        return Err(INBOX);
    }
    Ok(file)
}

fn authorize(host: &str, allowed: &[String]) -> Result<(), String> {
    if host == "arxiv.org" || allowed.iter().any(|h| h == host) {
        return Ok(());
    }
    Err(format!(
        "O domínio {host} precisa de autorização em MAI_MCP_PDF_HOSTS."
    ))
}

pub fn call(
    dirs: &AppDirs,
    allowed: &[String],
    library: &Library,
    name: &str,
    args: &Value,
    online: Option<&Arc<AtomicBool>>,
) -> Result<Value, String> {
    let id = args["edition_id"]
        .as_i64()
        .filter(|i| *i > 0)
        .ok_or("Informe edition_id positivo.")?;
    let key = if name == LOCAL {
        "filename"
    } else {
        "identifier"
    };
    let europe = match args.get("source") {
        None => false,
        Some(v) if name == DOWNLOAD && v == "europe_pmc" => true,
        _ => return Err("Fonte de PDF inválida.".into()),
    };
    let input = args[key]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 400
                && args
                    .as_object()
                    .is_some_and(|o| o.len() == 2 + usize::from(europe))
        })
        .ok_or("Informe a edição e o nome do PDF ou identificador, sem campos extras.")?;
    let (source, result) = if name == LOCAL {
        library.detail(id).map_err(super::tools::message)?;
        (
            "entrada-mcp".into(),
            library.attach_inbox_pdf(id, inbox(dirs, input)?),
        )
    } else {
        let work = crate::parse_work(input).map_err(super::tools::message)?;
        if library.find_work(&work).map_err(super::tools::message)? != Some(id) {
            return Err("O identificador não corresponde à edição.".into());
        }
        let flag = online.cloned().unwrap_or_else(|| Arc::new(true.into()));
        if !flag.load(Ordering::SeqCst)
            || !Privacy::load(&dirs.privacy_file()).is_ok_and(|p| p.online_lookups)
        {
            return Err("Consultas online desativadas ou preferência ilegível na MAI.".into());
        }
        let lookup = if europe {
            let crate::WorkId::Doi(doi) = &work else {
                return Err("Europe PMC exige DOI fora do arXiv.".into());
            };
            authorize("www.ebi.ac.uk", allowed)?;
            authorize("pmc-oa-opendata.s3.amazonaws.com", allowed)?;
            crate::find_europe_pmc_pdf(doi, &flag)
        } else {
            if matches!(work, crate::WorkId::Doi(_)) {
                authorize("api.openalex.org", allowed)?;
            }
            crate::find_open_pdf(&work, &flag)
        };
        let url = match lookup.map_err(super::tools::message)? {
            PdfSource::Url(url) => url,
            PdfSource::PluginOff => return Err("Plugin OpenAlex desativado.".into()),
            PdfSource::Unavailable => return Err("A fonte de PDF não respondeu.".into()),
            PdfSource::NoPdf => return Err("Nenhum PDF aberto direto localizado.".into()),
        };
        let host = crate::download_host(&url).map_err(|_| "Endereço do PDF recusado.")?;
        authorize(&host, allowed)?;
        (
            host,
            library.attach_pdf(id, &crate::open_download(&flag), &url),
        )
    };
    let status = match result {
        Ok(AttachOutcome::Attached) => "attached",
        Ok(AttachOutcome::SameFile(_)) => "duplicate",
        Err(AppError::Download(DownloadError::Redirect { to, .. })) => {
            return Err(format!(
                "Redirecionamento para {to} interrompido. Confirme o destino no desktop."
            ))
        }
        Err(e) => return Err(super::tools::message(e)),
    };
    Ok(json!({"status":status,"edition_id":id,"source":source}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_sides_must_allow_the_exact_host() {
        let client = vec!["api.openalex.org".into(), "example.org".into()];
        let desktop = vec!["example.org".into(), "other.org".into()];
        assert!(intersection(None, Some(&desktop)).is_none());
        assert!(intersection(Some(client.clone()), None).is_none());
        let allowed = intersection(Some(client), Some(&desktop)).unwrap();
        for denied in [
            "api.openalex.org",
            "other.org",
            "sub.example.org",
            "example.org.invalid",
        ] {
            assert!(authorize(denied, &allowed).is_err());
        }
        assert!(authorize("example.org", &allowed).is_ok());
        assert!(authorize("arxiv.org", &[]).is_ok());
    }
}
