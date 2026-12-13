use super::tools::message;
use crate::Library;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

pub(super) fn confirm(preview: &str) -> bool {
    let Ok(mut dialog) = Command::new("zenity")
        .args([
            "--text-info",
            "--title=MAI · Nota proposta pela IA",
            "--width=540",
            "--height=420",
            "--timeout=60",
            "--checkbox=Conferi a edição e autorizo esta nota",
            "--ok-label=Guardar nota",
            "--cancel-label=Recusar",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let sent = dialog
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(preview.as_bytes()).is_ok());
    dialog.wait().is_ok_and(|status| status.success()) && sent
}

pub(super) fn create(
    library: &Library,
    args: &Value,
    approve: impl FnOnce(&str) -> bool,
) -> Result<Value, String> {
    let id = args["edition_id"]
        .as_i64()
        .filter(|&id| id > 0)
        .ok_or("Edição inválida.")?;
    let body = args["body"]
        .as_str()
        .filter(|s| {
            !s.trim().is_empty()
                && s.len() <= 4000
                && !s
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        })
        .ok_or("Texto inválido ou acima de 4000 bytes.")?;
    if args.as_object().map(|v| v.len()) != Some(2) {
        return Err("Argumentos inválidos.".into());
    }
    if !library.active(id).map_err(message)? {
        return Err("Edição indisponível.".into());
    }
    let card = library.bibliography(id).map_err(message)?;
    let preview = format!(
        "Acervo {:?}\nEdição #{id} · {:?}\n\nTexto da IA para revisão\n\n{body}",
        library.config().db_path,
        card.fields
            .get("title")
            .map(String::as_str)
            .unwrap_or_default()
    );
    if !approve(&preview) {
        return Err("Nota sem confirmação local. Verifique a sessão gráfica e o Zenity.".into());
    }
    // Não manter a trava de visibilidade enquanto a pessoa decide.
    let _visible = library
        .visibility
        .read()
        .map_err(|_| "Acervo indisponível.")?;
    if !library.active(id).map_err(message)?
        || library.bibliography(id).map_err(message)?.revision != card.revision
    {
        return Err("Edição alterada ou indisponível.".into());
    }
    let note = library
        .pool()
        .write_immediate(|c| mai_db::notes::add_tx(c, id, body, "agent"))
        .map_err(|_| "Falha ao registrar a nota.")?;
    Ok(json!({"status":"added","id":note}))
}
