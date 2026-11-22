use std::fs;
use std::path::Path;

use mai_core::domain::ExtractedMetadata;
use mai_core::ports::PortError;

pub fn extract_mobi_meta(path: &Path) -> Result<ExtractedMetadata, PortError> {
    let bytes = fs::read(path)
        .map_err(|e| PortError::Io(format!("failed to read MOBI {}: {e}", path.display())))?;

    if bytes.len() < 86 {
        return Err(PortError::InvalidInput(format!(
            "arquivo MOBI/AZW truncado: {}",
            path.display()
        )));
    }

    let num_records = u16::from_be_bytes([bytes[76], bytes[77]]) as usize;
    if num_records == 0 || bytes.len() < 78 + num_records * 8 {
        return Err(PortError::InvalidInput(format!(
            "cabeçalho PDB inválido em {}",
            path.display()
        )));
    }

    let rec0_offset = u32::from_be_bytes([bytes[78], bytes[79], bytes[80], bytes[81]]) as usize;
    let rec0_end = if num_records > 1 {
        u32::from_be_bytes([bytes[86], bytes[87], bytes[88], bytes[89]]) as usize
    } else {
        bytes.len()
    };

    if rec0_offset >= bytes.len() || rec0_end > bytes.len() || rec0_end <= rec0_offset + 16 {
        return Err(PortError::InvalidInput(format!(
            "registro 0 PalmDOC inválido em {}",
            path.display()
        )));
    }

    let rec0 = &bytes[rec0_offset..rec0_end];
    let encryption_type = u16::from_be_bytes([rec0[12], rec0[13]]);
    let drm = encryption_type != 0;

    let mut title: Option<String> = None;
    let mut authors: Vec<String> = Vec::new();
    let mut identifiers: Vec<String> = Vec::new();

    if rec0.len() >= 16 + 116 && &rec0[16..20] == b"MOBI" {
        let mobi_hdr_len = u32::from_be_bytes([rec0[20], rec0[21], rec0[22], rec0[23]]) as usize;
        let encoding = u32::from_be_bytes([rec0[28], rec0[29], rec0[30], rec0[31]]);
        let full_name_offset = u32::from_be_bytes([rec0[84], rec0[85], rec0[86], rec0[87]]) as usize;
        let full_name_len = u32::from_be_bytes([rec0[88], rec0[89], rec0[90], rec0[91]]) as usize;
        let exth_flags = u32::from_be_bytes([rec0[128], rec0[129], rec0[130], rec0[131]]);

        if full_name_len > 0 && full_name_offset + full_name_len <= rec0.len() {
            let name = decode_mobi_str(&rec0[full_name_offset..full_name_offset + full_name_len], encoding);
            if !name.is_empty() {
                title = Some(name);
            }
        }

        let exth_start = 16 + mobi_hdr_len;
        if (exth_flags & 0x40) != 0 && exth_start + 12 <= rec0.len() && &rec0[exth_start..exth_start + 4] == b"EXTH" {
            let exth_count = u32::from_be_bytes([
                rec0[exth_start + 8],
                rec0[exth_start + 9],
                rec0[exth_start + 10],
                rec0[exth_start + 11],
            ]) as usize;
            let mut pos = exth_start + 12;
            for _ in 0..exth_count {
                if pos + 8 > rec0.len() {
                    break;
                }
                let rec_type = u32::from_be_bytes([rec0[pos], rec0[pos + 1], rec0[pos + 2], rec0[pos + 3]]);
                let rec_len = u32::from_be_bytes([rec0[pos + 4], rec0[pos + 5], rec0[pos + 6], rec0[pos + 7]]) as usize;
                if rec_len < 8 || pos + rec_len > rec0.len() {
                    break;
                }
                let payload = &rec0[pos + 8..pos + rec_len];
                let val = decode_mobi_str(payload, encoding);
                if !val.is_empty() {
                    match rec_type {
                        100 => authors.push(val),
                        113 | 504 => {
                            if identifiers.is_empty() {
                                identifiers.push(val);
                            }
                        }
                        503 => title = Some(val),
                        _ => {}
                    }
                }
                pos += rec_len;
            }
        }
    }

    if title.is_none() {
        title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_uppercase())
        .unwrap_or_else(|| "MOBI".to_string());

    Ok(ExtractedMetadata {
        title,
        authors,
        identifiers,
        language: None,
        year: None,
        pages: None,
        format: Some(ext),
        drm,
    })
}

fn decode_mobi_str(bytes: &[u8], encoding: u32) -> String {
    let trimmed = bytes
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    if encoding == 65001 {
        String::from_utf8_lossy(&trimmed).trim().to_string()
    } else {
        trimmed
            .into_iter()
            .map(|b| b as char)
            .collect::<String>()
            .trim()
            .to_string()
    }
}
