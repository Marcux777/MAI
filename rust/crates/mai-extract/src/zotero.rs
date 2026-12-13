//! Perfil RDF/XML de intercâmbio do Zotero. Não resolve recursos externos.
use mai_core::{
    bibliography::Fields,
    interchange::{Reference, Row, LIMIT, MAX_ITEMS},
};
use quick_xml::{
    escape::{escape, resolve_predefined_entity},
    events::Event,
    name::ResolveResult,
    NsReader, XmlVersion,
};
use std::collections::HashMap;
type Error = &'static str;
const INVALID: Error = "Documento Zotero RDF inválido.";
const NS: [(&str, &str); 9] = [
    ("mai", "urn:mai:interchange:1#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("bib", "http://purl.org/net/biblio#"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("dcterms", "http://purl.org/dc/terms/"),
    ("prism", "http://prismstandard.org/namespaces/1.2/basic/"),
    ("foaf", "http://xmlns.com/foaf/0.1/"),
    ("link", "http://purl.org/rss/1.0/modules/link/"),
    ("z", "http://www.zotero.org/namespaces/export#"),
];
const TYPES: &[(&str, &str, &str)] = &[
    ("journalArticle", "article-journal", "Article"),
    ("book", "book", "Book"),
    ("bookSection", "chapter", "BookSection"),
    (
        "conferencePaper",
        "paper-conference",
        "ConferenceProceedings",
    ),
    ("webpage", "webpage", "Document"),
    ("thesis", "thesis", "Thesis"),
    ("report", "report", "Report"),
    ("document", "document", "Document"),
    ("dataset", "dataset", "Data"),
    ("magazineArticle", "article-magazine", "Article"),
    ("newspaperArticle", "article-newspaper", "Article"),
    ("manuscript", "manuscript", "Manuscript"),
    ("patent", "patent", "Patent"),
    ("preprint", "article", "Article"),
];
const TEXT: &[(&str, &str)] = &[
    ("dc:title", "title"),
    ("dc:date", "issued"),
    ("bib:pages", "page"),
    ("dcterms:abstract", "abstract"),
    ("z:abstractNote", "abstract"),
    ("prism:volume", "volume"),
    ("prism:number", "issue"),
];

#[derive(Default)]
struct Node {
    tag: String,
    about: String,
    resource: String,
    text: String,
    children: Vec<Node>,
}
impl Node {
    fn child(&self, tag: &str) -> Option<&Self> {
        self.children.iter().find(|c| c.tag == tag)
    }
    fn get(&self, tag: &str) -> &str {
        self.child(tag).map(|n| n.text.trim()).unwrap_or_default()
    }
    fn private(&self) -> bool {
        matches!(
            self.tag.as_str(),
            "bib:Memo" | "z:Attachment" | "z:Collection"
        ) || self
            .children
            .iter()
            .any(|n| n.tag == "z:itemType" && matches!(n.text.trim(), "attachment" | "note"))
    }
    fn public_target<'a>(
        &'a self,
        index: &HashMap<&str, &'a Node>,
        tags: &[&str],
    ) -> Option<&'a Node> {
        self.target(index)
            .filter(|n| tags.contains(&n.tag.as_str()) && !n.private())
    }
    fn target<'a>(&'a self, index: &HashMap<&str, &'a Node>) -> Option<&'a Node> {
        if !self.resource.is_empty() {
            index.get(self.resource.as_str()).copied()
        } else {
            self.children.first()
        }
    }
}

fn name(ns: ResolveResult<'_>, local: &[u8]) -> Result<String, Error> {
    let ResolveResult::Bound(uri) = ns else {
        return Err(INVALID);
    };
    let prefix = NS
        .iter()
        .find(|(_, v)| v.as_bytes() == uri.as_ref())
        .map(|p| p.0)
        .unwrap_or("unknown");
    Ok(format!(
        "{prefix}:{}",
        std::str::from_utf8(local).map_err(|_| INVALID)?
    ))
}

fn xml(input: &[u8]) -> Result<Node, Error> {
    if input.len() > LIMIT {
        return Err("RDF acima de 16 MiB.");
    }
    let mut reader = NsReader::from_str(std::str::from_utf8(input).map_err(|_| INVALID)?);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Node::default()];
    let mut count = 0;
    loop {
        let top = stack.last_mut().ok_or(INVALID)?;
        match reader.read_event().map_err(|_| INVALID)? {
            Event::Start(e) => {
                count += 1;
                if count > 150_000 || stack.len() > 32 {
                    return Err("Estrutura RDF excessiva.");
                }
                let (ns, local) = reader.resolver().resolve_element(e.name());
                let mut node = Node {
                    tag: name(ns, local.as_ref())?,
                    ..Default::default()
                };
                for attr in e.attributes() {
                    let attr = attr.map_err(|_| INVALID)?;
                    let (ns, local) = reader.resolver().resolve_attribute(attr.key);
                    if !matches!(ns, ResolveResult::Bound(_)) {
                        continue;
                    }
                    let key = name(ns, local.as_ref())?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| INVALID)?;
                    match key.as_str() {
                        "rdf:about" => node.about = value.into_owned(),
                        "rdf:resource" => node.resource = value.into_owned(),
                        _ => (),
                    }
                }
                stack.push(node);
            }
            Event::End(_) => {
                let node = stack.pop().ok_or(INVALID)?;
                stack.last_mut().ok_or(INVALID)?.children.push(node);
            }
            Event::Text(e) => top.text.push_str(&e.decode().map_err(|_| INVALID)?),
            Event::CData(e) => top.text.push_str(&e.decode().map_err(|_| INVALID)?),
            Event::GeneralRef(e) => {
                if let Some(c) = e.resolve_char_ref().map_err(|_| INVALID)? {
                    top.text.push(c);
                } else {
                    top.text.push_str(
                        resolve_predefined_entity(&e.decode().map_err(|_| INVALID)?)
                            .ok_or(INVALID)?,
                    );
                }
            }
            Event::Decl(_) | Event::Comment(_) => (),
            Event::Eof => break,
            _ => return Err(INVALID),
        }
    }
    if stack.len() != 1 || stack[0].children.len() != 1 || !stack[0].text.trim().is_empty() {
        return Err(INVALID);
    }
    let root = stack[0].children.pop().ok_or(INVALID)?;
    if root.tag != "rdf:RDF" {
        return Err(INVALID);
    }
    Ok(root)
}

fn metadata<'a>(
    node: &'a Node,
    index: &HashMap<&str, &'a Node>,
    warnings: &mut Vec<String>,
) -> Result<Reference, Error> {
    let kind = TYPES
        .iter()
        .find(|t| t.0 == node.get("z:itemType"))
        .ok_or("Tipo de item Zotero não reconhecido.")?
        .1;
    let mut literals = Vec::new();
    let mut f = Fields::from([("type".into(), kind.into())]);
    for child in &node.children {
        if let Some((_, key)) = TEXT.iter().find(|p| p.0 == child.tag) {
            f.insert(key.to_string(), child.text.trim().into());
            continue;
        }
        match child.tag.as_str() {
            "z:itemType" => (),
            "bib:authors" | "bib:editors" | "z:translators" => {
                let key = match child.tag.as_str() {
                    "bib:authors" => "author",
                    "bib:editors" => "editor",
                    _ => "translator",
                };
                let mut names = vec![];
                for li in &child
                    .public_target(index, &["rdf:Seq"])
                    .ok_or("Sequência de autores ausente.")?
                    .children
                {
                    let person = li
                        .public_target(index, &["foaf:Person", "foaf:Organization"])
                        .ok_or("Autor RDF sem destino.")?;
                    let family = person.get("foaf:surname");
                    let given = person.get("foaf:givenName");
                    let literal = person.get("foaf:name");
                    if !literal.is_empty() {
                        if literal.chars().any(char::is_control) {
                            return Err("Nome RDF inválido.");
                        }
                        literals.push((key, names.len(), literal));
                        names.push(literal.to_string());
                        continue;
                    }
                    if family.is_empty() {
                        return Err("Nome de autor ausente.");
                    }
                    names.push(if given.is_empty() {
                        family.into()
                    } else {
                        format!("{family}, {given}")
                    });
                }
                f.insert(key.into(), names.join("\n"));
            }
            "dc:publisher" => {
                if let Some(org) = child.public_target(index, &["foaf:Organization"]) {
                    f.insert("publisher".into(), org.get("foaf:name").into());
                } else {
                    warnings.push("Editora sem destino.".into());
                }
            }
            "dc:subject" if !child.text.trim().is_empty() => {
                let kw = f.entry("keyword".into()).or_default();
                if !kw.is_empty() {
                    kw.push_str("; ");
                }
                kw.push_str(child.text.trim());
            }
            "dc:identifier" => identifier(child, index, &mut f, warnings),
            "dcterms:isPartOf" => {
                if let Some(container) = child.public_target(
                    index,
                    &[
                        "bib:Journal",
                        "bib:Book",
                        "bib:Periodical",
                        "bib:Newspaper",
                        "bib:ConferenceProceedings",
                        "bib:Series",
                        "z:Website",
                    ],
                ) {
                    for part in &container.children {
                        match part.tag.as_str() {
                            "dc:title" => {
                                f.insert("container-title".into(), part.text.trim().into());
                            }
                            "prism:volume" => {
                                f.insert("volume".into(), part.text.trim().into());
                            }
                            "prism:number" => {
                                f.insert("issue".into(), part.text.trim().into());
                            }
                            "dc:identifier" => identifier(part, index, &mut f, warnings),
                            _ => warnings
                                .push(format!("{} não representado no periódico.", part.tag)),
                        }
                    }
                } else {
                    warnings.push("Publicação sem destino.".into());
                }
            }
            _ => warnings.push(format!("{} omitido na importação simples.", child.tag)),
        }
    }
    if !f.contains_key("title") {
        return Err("Título ausente.");
    }
    if !["ISBN", "DOI", "PMID"].iter().any(|k| f.contains_key(*k)) {
        warnings.push("Sem identificador. Pode gerar duplicata.".into());
    }
    let mut result = Reference::from_fields(&f)?;
    for (key, index, literal) in literals {
        let slot = result.record[key]
            .get_mut(index)
            .ok_or("Nome RDF inválido.")?;
        *slot = Default::default();
        slot["literal"] = literal.into();
    }
    if result.record.to_string().len() > mai_core::csl::MAX_CSL_BYTES {
        return Err("Registro acima de 64 KiB.");
    }
    Ok(result)
}

fn identifier<'a>(
    c: &'a Node,
    index: &HashMap<&str, &'a Node>,
    f: &mut Fields,
    warnings: &mut Vec<String>,
) {
    if let Some(uri) = c.public_target(index, &["dcterms:URI"]) {
        f.insert("URL".into(), uri.get("rdf:value").into());
        return;
    }
    if let Some((k, v)) = c.text.trim().split_once(' ') {
        if matches!(k, "DOI" | "ISBN" | "ISSN" | "PMID") && !f.contains_key(k) {
            f.insert(k.into(), v.trim().into());
            return;
        }
    }
    warnings.push("Identificador sem correspondência ou repetido.".into());
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Row>, Error> {
    let root = xml(bytes)?;
    let mut index = HashMap::new();
    for node in &root.children {
        if !node.about.is_empty() && index.insert(node.about.as_str(), node).is_some() {
            return Err("Identificador RDF repetido.");
        }
    }
    // Um mesmo recurso pode ser apontado por milhares de itens. Limitar também
    // o tamanho expandido antes de copiar nomes e propriedades das publicações.
    fn weight(n: &Node) -> usize {
        64 + n.text.len() + n.tag.len() + n.children.iter().map(weight).sum::<usize>()
    }
    let weights: HashMap<_, _> = index
        .iter()
        .map(|(key, node)| (*key, weight(node)))
        .collect();
    let mut pending = vec![(&root, 0)];
    let mut budget = 4 * LIMIT;
    while let Some((n, hops)) = pending.pop() {
        budget = budget.checked_sub(64).ok_or("Grafo RDF excessivo.")?;
        pending.extend(n.children.iter().map(|child| (child, hops)));
        if hops < 3 && !n.resource.is_empty() {
            if let Some(target) = index.get(n.resource.as_str()) {
                budget = budget
                    .checked_sub(weights[n.resource.as_str()])
                    .ok_or("Grafo RDF excessivo.")?;
                pending.push((target, hops + 1));
            }
        }
    }
    let mut rows = vec![];
    for node in &root.children {
        if node.child("z:itemType").is_none() || node.private() {
            continue;
        }
        if rows.len() >= MAX_ITEMS {
            return Err("Máximo de 5 mil referências.");
        }
        let mut warnings = vec![];
        let item = metadata(node, &index, &mut warnings);
        rows.push(Row { item, warnings });
    }
    if rows.is_empty() {
        return Err("Nenhuma referência Zotero identificada.");
    }
    Ok(rows)
}

pub fn start() -> String {
    let mut root = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF");
    for (prefix, uri) in NS {
        root.push_str(&format!(" xmlns:{prefix}=\"{uri}\""));
    }
    root.push_str(">\n");
    root
}

fn tag(out: &mut String, key: &str, value: &str) {
    if !value.is_empty() {
        out.push_str(&format!("<{key}>{}</{key}>\n", escape(value)));
    }
}

pub fn item(position: usize, reference: &Reference, warnings: &mut Vec<String>) -> String {
    let f = &reference.fields;
    let (ty, _, kind) = TYPES
        .iter()
        .find(|t| t.1 == f["type"])
        .copied()
        .unwrap_or_else(|| {
            warnings.push("Tipo sem equivalente exportado como documento.".into());
            ("document", "document", "Document")
        });
    let mut out = format!("<bib:{kind} rdf:about=\"#item_{position}\">\n");
    tag(&mut out, "z:itemType", ty);
    for (k, v) in f {
        if v.is_empty() || k == "type" {
            continue;
        }
        if let Some((name, _)) = TEXT.iter().find(|p| p.1 == k) {
            tag(&mut out, name, v);
            continue;
        }
        match k.as_str() {
            "container-title" => {
                let container = if kind == "BookSection" {
                    "Book"
                } else {
                    "Journal"
                };
                out.push_str(&format!("<dcterms:isPartOf><bib:{container}>"));
                tag(&mut out, "dc:title", v);
                out.push_str(&format!("</bib:{container}></dcterms:isPartOf>\n"));
            }
            "DOI" | "ISBN" | "ISSN" | "PMID" => tag(&mut out, "dc:identifier", &format!("{k} {v}")),
            "keyword" => tag(&mut out, "dc:subject", v),
            "URL" => {
                out.push_str("<dc:identifier><dcterms:URI>");
                tag(&mut out, "rdf:value", v);
                out.push_str("</dcterms:URI></dc:identifier>\n");
            }
            "publisher" => {
                out.push_str("<dc:publisher><foaf:Organization>");
                tag(&mut out, "foaf:name", v);
                out.push_str("</foaf:Organization></dc:publisher>\n");
            }
            "author" | "editor" | "translator" => {
                let key = match k.as_str() {
                    "author" => "bib:authors",
                    "editor" => "bib:editors",
                    _ => "z:translators",
                };
                out.push_str(&format!("<{key}><rdf:Seq>"));
                for person in reference.record[k].as_array().into_iter().flatten() {
                    out.push_str("<rdf:li><foaf:Person>");
                    if let Some(literal) = person["literal"].as_str() {
                        tag(&mut out, "foaf:name", literal);
                    } else {
                        tag(
                            &mut out,
                            "foaf:surname",
                            person["family"].as_str().unwrap_or_default(),
                        );
                        tag(
                            &mut out,
                            "foaf:givenName",
                            person["given"].as_str().unwrap_or_default(),
                        );
                    }
                    out.push_str("</foaf:Person></rdf:li>");
                }
                out.push_str(&format!("</rdf:Seq></{key}>\n"));
            }
            _ => warnings.push(format!("{k} omitido no perfil RDF.")),
        }
    }
    out.push_str(&format!("</bib:{kind}>\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xml_and_external_references() {
        let f = Fields::from([
            ("type".into(), "article-journal".into()),
            ("title".into(), "Água & <Ar>".into()),
            ("author".into(), "Silva, José\nCentro".into()),
            ("DOI".into(), "10.1000/abc".into()),
            ("container-title".into(), "Revista".into()),
        ]);
        let rdf = format!(
            "{}{}</rdf:RDF>",
            start(),
            item(1, &Reference::from_fields(&f).unwrap(), &mut vec![])
        );
        let rows = parse(rdf.as_bytes()).unwrap();
        let saved = &rows[0].item.as_ref().unwrap().fields;
        for (k, v) in f {
            assert_eq!(saved[&k], v);
        }
        let literal = rdf.replace(">Centro<", ">Centro, Universidade<");
        let org = parse(literal.as_bytes()).unwrap();
        let org = org[0].item.as_ref().unwrap();
        assert_eq!(org.record["author"][1]["literal"], "Centro, Universidade");
        assert!(item(1, org, &mut vec![]).contains("<foaf:name>Centro, Universidade</foaf:name>"));
        let cross = format!(
            r##"{}<bib:Article rdf:about="#a"><z:itemType>journalArticle</z:itemType><dc:title>Público</dc:title><dcterms:isPartOf rdf:resource="#n"/></bib:Article><bib:Memo rdf:about="#n"><dc:title>Privado</dc:title></bib:Memo></rdf:RDF>"##,
            start()
        );
        let private = parse(cross.as_bytes()).unwrap();
        assert_eq!(private.len(), 1);
        assert!(private[0].item.as_ref().unwrap().fields["container-title"].is_empty());
        assert!(!format!("{private:?}").contains("Privado"));
        let unknown = rdf.replace("journalArticle", "other");
        assert!(parse(unknown.as_bytes()).unwrap()[0].item.is_err());
        assert!(parse(
            rdf.replace("<rdf:RDF", "<!DOCTYPE rdf:RDF><rdf:RDF")
                .as_bytes()
        )
        .is_err());
        assert!(parse(rdf.replace("&amp;", "&external;").as_bytes()).is_err());
        assert!(parse(rdf.trim_end_matches("</rdf:RDF>").as_bytes()).is_err());
    }
}

pub mod package;
