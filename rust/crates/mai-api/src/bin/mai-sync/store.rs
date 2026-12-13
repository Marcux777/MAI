//! Pasta exclusiva do operador. Cada operação abre e trava o diretório antes da autorização.
use axum::http::StatusCode as Code;
use base64::{engine::general_purpose::STANDARD, Engine};
use mai_api::auth::sha256_bytes;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const BAD: Code = Code::UNPROCESSABLE_ENTITY;
const IO: Code = Code::INTERNAL_SERVER_ERROR;
const DENIED: Code = Code::UNAUTHORIZED;
pub const MAX: usize = 18 * 1024 * 1024;
type Result<T> = std::result::Result<T, Code>;
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn uuid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|v| v.to_string() == s && v.get_version_num() == 4)
}
fn group(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}
pub fn init(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(BAD);
    }
    DirBuilder::new().mode(0o700).create(path).map_err(|_| IO)?;
    create(&path.join("MAI-SYNC-1"), b"private\n").map_err(|_| IO)
}
pub fn lock(root: &Path) -> Result<File> {
    let meta = fs::symlink_metadata(root).map_err(|_| IO)?;
    if !root.is_absolute()
        || !meta.is_dir()
        || meta.permissions().mode() & 0o077 != 0
        || !root.join("MAI-SYNC-1").is_file()
    {
        return Err(IO);
    }
    let file = File::open(root).map_err(|_| IO)?;
    file.lock().map_err(|_| IO)?;
    Ok(file)
}
#[derive(Serialize, Deserialize)]
struct Grant {
    group: String,
    edit: bool,
    hash: String,
}
pub fn grant(root: &Path, name: &str, role: &str) -> Result<(String, String)> {
    if !group(name) || !matches!(role, "reader" | "editor") {
        return Err(BAD);
    }
    let guard = lock(root)?;
    let dir = root.join(format!("group-{name}"));
    if !dir.exists() {
        DirBuilder::new().mode(0o700).create(&dir).map_err(|_| IO)?;
    }
    let id = Uuid::new_v4().to_string();
    let mut secret = [0; 32];
    OsRng.try_fill_bytes(&mut secret).map_err(|_| IO)?;
    let token = format!("{id}.{}", hex(&secret));
    let grant = Grant {
        group: name.into(),
        edit: role == "editor",
        hash: hex(&sha256_bytes(token.as_bytes())),
    };
    create(
        &root.join(format!("grant-{id}")),
        &serde_json::to_vec(&grant).map_err(|_| IO)?,
    )
    .map_err(|_| IO)?;
    guard.sync_all().map_err(|_| IO)?;
    Ok((id, token))
}
pub fn revoke(root: &Path, id: &str) -> Result<()> {
    if !uuid(id) {
        return Err(BAD);
    }
    let guard = lock(root)?;
    fs::remove_file(root.join(format!("grant-{id}"))).map_err(|_| IO)?;
    guard.sync_all().map_err(|_| IO)
}
fn auth(root: &Path, token: &str) -> Result<Grant> {
    let (id, secret) = token.split_once('.').ok_or(DENIED)?;
    if !uuid(id) || secret.len() != 64 {
        return Err(DENIED);
    }
    let entry = fs::read(root.join(format!("grant-{id}"))).map_err(|_| DENIED)?;
    let grant: Grant = serde_json::from_slice(&entry).map_err(|_| DENIED)?;
    if !group(&grant.group)
        || !bool::from(
            grant
                .hash
                .as_bytes()
                .ct_eq(hex(&sha256_bytes(token.as_bytes())).as_bytes()),
        )
    {
        return Err(DENIED);
    }
    Ok(grant)
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Note {
    page: u32,
    body: String,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Document {
    id: String,
    rev: u64,
    mutation: String,
    item: Value,
    text: String,
    notes: Vec<Note>,
    pdf: String,
}
fn plain(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}
impl Document {
    fn validate(&self) -> Result<()> {
        if !uuid(&self.id)
            || !uuid(&self.mutation)
            || self.text.len() > 61440
            || !plain(&self.text)
            || self.notes.len() > 500
            || self.notes.iter().any(|n| {
                !(1..=5000).contains(&n.page)
                    || n.body.trim().is_empty()
                    || n.body.len() > 4096
                    || !plain(&n.body)
            })
        {
            return Err(BAD);
        }
        let data = serde_json::to_vec(&[&self.item]).map_err(|_| BAD)?;
        if data.len() > 65536 {
            return Err(BAD);
        }
        let row = mai_core::interchange::read_csl(&data)
            .map_err(|_| BAD)?
            .pop()
            .ok_or(BAD)?;
        if row.item.is_err() || row.warnings.iter().any(|w| w.contains("omitido")) {
            return Err(BAD);
        }
        if !self.pdf.is_empty() {
            let pdf = STANDARD.decode(&self.pdf).map_err(|_| BAD)?;
            if pdf.len() > 12 * 1024 * 1024 || !pdf.starts_with(b"%PDF-") {
                return Err(BAD);
            }
        }
        Ok(())
    }
}
fn inventory(dir: &Path) -> Result<(Value, u64)> {
    let mut list = json!({});
    let mut size = 0;
    for entry in fs::read_dir(dir).map_err(|_| IO)? {
        let entry = entry.map_err(|_| IO)?;
        let id = entry.file_name().into_string().map_err(|_| IO)?;
        if !uuid(&id) {
            continue;
        }
        let mut f = File::open(entry.path()).map_err(|_| IO)?;
        let mut header = [0u8; 8];
        f.read_exact(&mut header).map_err(|_| IO)?;
        list[id] = json!(u64::from_le_bytes(header));
        size += f.metadata().map_err(|_| IO)?.len();
    }
    Ok((list, size))
}
fn read(path: &Path) -> Result<Document> {
    let data = fs::read(path).map_err(|_| IO)?;
    let doc: Document = serde_json::from_slice(data.get(8..).ok_or(IO)?).map_err(|_| IO)?;
    if data[..8] != doc.rev.to_le_bytes() {
        return Err(IO);
    }
    Ok(doc)
}
fn save(dir: &Path, mut doc: Document) -> Result<Value> {
    doc.validate()?;
    let path = dir.join(&doc.id);
    let (list, mut size) = inventory(dir)?;
    let current = list[&doc.id].as_u64().unwrap_or(0);
    if current != 0 {
        let old = read(&path)?;
        if old.mutation == doc.mutation {
            if doc.rev.checked_add(1) != Some(current) {
                return Err(Code::CONFLICT);
            }
            doc.rev = current;
            return if doc == old {
                Ok(json!({"rev":current}))
            } else {
                Err(Code::CONFLICT)
            };
        }
        if !old.pdf.is_empty() && doc.pdf != old.pdf {
            return Err(Code::CONFLICT);
        }
        size -= path.metadata().map_err(|_| IO)?.len();
    } else if list.as_object().ok_or(IO)?.len() >= 500 {
        return Err(Code::INSUFFICIENT_STORAGE);
    }
    if current != doc.rev {
        return Err(Code::CONFLICT);
    }
    doc.rev += 1;
    let mut bytes = doc.rev.to_le_bytes().to_vec();
    serde_json::to_writer(&mut bytes, &doc).map_err(|_| IO)?;
    if bytes.len() > MAX || size + bytes.len() as u64 > 512 * 1024 * 1024 {
        return Err(Code::INSUFFICIENT_STORAGE);
    }
    let tmp = dir.join(format!(".pending-{}", Uuid::new_v4()));
    if create(&tmp, &bytes)
        .and_then(|_| fs::rename(&tmp, &path))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
        return Err(IO);
    }
    File::open(dir).and_then(|f| f.sync_all()).map_err(|_| IO)?;
    Ok(json!({"rev":doc.rev}))
}

pub fn execute(root: PathBuf, token: &str, action: &str, input: &[u8]) -> Result<Value> {
    let _guard = lock(&root)?;
    let grant = auth(&root, token)?;
    let dir = root.join(format!("group-{}", grant.group));
    match action {
        "list" => Ok(json!({"group":grant.group,"edit":grant.edit,"items":inventory(&dir)?.0})),
        "read" => {
            let id = std::str::from_utf8(input).map_err(|_| BAD)?;
            if !uuid(id) {
                return Err(BAD);
            }
            let path = dir.join(id);
            if !path.try_exists().map_err(|_| IO)? {
                return Err(Code::NOT_FOUND);
            }
            serde_json::to_value(read(&path)?).map_err(|_| IO)
        }
        "save" if grant.edit => save(&dir, serde_json::from_slice(input).map_err(|_| BAD)?),
        "save" => Err(Code::FORBIDDEN),
        _ => Err(Code::NOT_FOUND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_roles_replay_conflicts_and_revocation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("groups");
        init(&root).unwrap();
        let (id, a) = grant(&root, "a", "editor").unwrap();
        let (_, b) = grant(&root, "b", "editor").unwrap();
        let (_, reader) = grant(&root, "a", "reader").unwrap();
        let call =
            |token: &str, op: &str, data: &str| execute(root.clone(), token, op, data.as_bytes());
        let key = Uuid::new_v4().to_string();
        let mut doc = json!({"id":key,"rev":0,"mutation":Uuid::new_v4().to_string(),"item":{"type":"webpage","title":"Fonte"},"text":"teste","notes":[],"pdf":"JVBERi0="});
        let original = doc.to_string();
        assert_eq!(call(&reader, "save", &original), Err(Code::FORBIDDEN));
        assert_eq!(call(&a, "save", &original).unwrap()["rev"], 1);
        assert_eq!(call(&a, "save", &original).unwrap()["rev"], 1);
        assert_eq!(call(&reader, "read", &key).unwrap()["text"], "teste");
        assert_eq!(call(&b, "read", &key), Err(Code::NOT_FOUND));
        assert_eq!(call(&b, "list", "").unwrap()["items"], json!({}));
        doc["mutation"] = json!(Uuid::new_v4().to_string());
        assert_eq!(call(&a, "save", &doc.to_string()), Err(Code::CONFLICT));
        doc["rev"] = json!(1);
        doc["notes"] = json!([{"page":2,"body":"detalhe"}]);
        assert_eq!(call(&a, "save", &doc.to_string()).unwrap()["rev"], 2);
        assert_eq!(call(&a, "save", &original), Err(Code::CONFLICT));
        revoke(&root, &id).unwrap();
        for op in ["list", "read", "save"] {
            assert_eq!(call(&a, op, &original), Err(DENIED))
        }
        assert_eq!(call(&reader, "read", &key).unwrap()["notes"], doc["notes"]);
    }
}
