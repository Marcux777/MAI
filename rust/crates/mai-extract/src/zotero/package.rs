//! Relações privadas do pacote, lidas apenas após escolha explícita.
use super::{escape, tag, xml, Error, Node, Row};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Extras {
    pub shelves: Vec<Vec<String>>,
    pub notes: Vec<(String, String)>,
    pub files: Vec<String>,
}

pub fn parse(bytes: &[u8]) -> Result<(Vec<Row>, Vec<Extras>), Error> {
    let mut rows = super::parse(bytes)?;
    let root = xml(bytes)?;
    let index: HashMap<_, _> = root
        .children
        .iter()
        .filter(|n| !n.about.is_empty())
        .map(|n| (n.about.as_str(), n))
        .collect();
    let mut parents: HashMap<&str, Vec<&Node>> = HashMap::new();
    let mut missing = 0;
    for shelf in root.children.iter().filter(|n| n.tag == "z:Collection") {
        if shelf.about.is_empty()
            || shelf.get("dc:title").is_empty()
            || shelf.get("dc:title").len() > 400
        {
            return Err("Estante sem nome ou identificador válido.");
        }
        for link in shelf.children.iter().filter(|n| n.tag == "dcterms:hasPart") {
            if index.contains_key(link.resource.as_str()) {
                parents.entry(&link.resource).or_default().push(shelf);
            } else {
                missing += 1;
            }
        }
    }
    if missing > 0 {
        rows[0]
            .warnings
            .push(format!("{missing} relações de estante sem destino."));
    }
    let mut extras = vec![];
    let mut links_left = 50000usize;
    for (node, row) in root
        .children
        .iter()
        .filter(|n| n.child("z:itemType").is_some() && !n.private())
        .zip(&mut rows)
    {
        let mut ext = Extras::default();
        row.warnings
            .retain(|m| !m.starts_with("dcterms:isReferencedBy ") && !m.starts_with("link:link "));
        for shelf in parents.get(node.about.as_str()).into_iter().flatten() {
            let mut path = vec![];
            let mut seen = HashSet::new();
            let mut cur = *shelf;
            loop {
                if !seen.insert(&cur.about) || path.len() >= 32 {
                    return Err("Ciclo ou profundidade excessiva nas estantes.");
                }
                links_left = links_left
                    .checked_sub(1)
                    .ok_or("Estantes demais no pacote.")?;
                path.push(cur.get("dc:title").to_owned());
                match parents.get(cur.about.as_str()).map(Vec::as_slice) {
                    Some([parent]) => cur = parent,
                    None => break,
                    _ => return Err("Estante com vários pais."),
                }
            }
            path.reverse();
            ext.shelves.push(path);
        }
        for link in &node.children {
            let target = link.target(&index);
            match link.tag.as_str() {
                "dcterms:isReferencedBy" => match target.filter(|n| n.tag == "bib:Memo") {
                    Some(n)
                        if !n.get("rdf:value").is_empty() && n.get("rdf:value").len() <= 65536 =>
                    {
                        let origin = match n.get("mai:origin") {
                            "user" => "user",
                            "agent" => "agent",
                            _ => "zotero",
                        };
                        let body = &n.child("rdf:value").ok_or("Nota sem texto.")?.text;
                        if body.len() > 65536 {
                            return Err("Nota acima de 64 KiB.");
                        }
                        ext.notes.push((body.clone(), origin.into()))
                    }
                    _ => row.warnings.push("Nota ausente ou inválida.".into()),
                },
                "link:link" => match target
                    .filter(|n| n.tag == "z:Attachment")
                    .and_then(|n| n.child("z:path"))
                {
                    Some(path) => ext.files.push(if path.resource.is_empty() {
                        path.text.clone()
                    } else {
                        path.resource.clone()
                    }),
                    None => row.warnings.push("Anexo sem arquivo local.".into()),
                },
                _ => (),
            }
        }
        extras.push(ext);
    }
    Ok((rows, extras))
}

pub fn extend_item(xml: &mut String, position: usize, extras: &Extras) {
    let mut links = String::new();
    let mut nodes = String::new();
    for (i, (note, origin)) in extras.notes.iter().enumerate() {
        let id = format!("#note_{position}_{i}");
        links.push_str(&format!("<dcterms:isReferencedBy rdf:resource=\"{id}\"/>"));
        nodes.push_str(&format!("<bib:Memo rdf:about=\"{id}\">"));
        tag(&mut nodes, "rdf:value", note);
        tag(&mut nodes, "mai:origin", origin);
        nodes.push_str("</bib:Memo>\n");
    }
    for (i, file) in extras.files.iter().enumerate() {
        let id = format!("#file_{position}_{i}");
        links.push_str(&format!("<link:link rdf:resource=\"{id}\"/>"));
        nodes.push_str(&format!("<z:Attachment rdf:about=\"{id}\"><z:itemType>attachment</z:itemType><link:type>application/pdf</link:type><z:path rdf:resource=\"{}\"/></z:Attachment>\n",escape(file)));
    }
    let end = xml.rfind("</bib:").expect("item RDF gerado pela MAI");
    xml.insert_str(end, &links);
    xml.push_str(&nodes);
}

pub fn collection(id: usize, name: &str, links: &[String]) -> String {
    let mut out = format!("<z:Collection rdf:about=\"#collection_{id}\">");
    tag(&mut out, "dc:title", name);
    for link in links {
        out.push_str(&format!(
            "<dcterms:hasPart rdf:resource=\"{}\"/>",
            escape(link)
        ));
    }
    out.push_str("</z:Collection>\n");
    out
}

#[test]
fn cycles_and_missing_targets() {
    let xml = format!(
        r##"{}<bib:Book rdf:about="#i"><z:itemType>book</z:itemType><dc:title>Teste</dc:title><link:link rdf:resource="#missing"/></bib:Book><z:Collection rdf:about="#a"><dc:title>A</dc:title><dcterms:hasPart rdf:resource="#i"/><dcterms:hasPart rdf:resource="#a"/></z:Collection></rdf:RDF>"##,
        super::start()
    );
    assert!(parse(xml.as_bytes()).is_err());
    let clean = xml.replace("resource=\"#a\"", "resource=\"#unknown\"");
    let (rows, extras) = parse(clean.as_bytes()).unwrap();
    assert_eq!(extras[0].shelves[0], ["A"]);
    assert!(rows[0].warnings.iter().any(|s| s.contains("sem destino")));
    assert!(rows[0]
        .warnings
        .iter()
        .any(|s| s.contains("Anexo sem arquivo")));
}
