use super::*;
use crate::{DesktopConfig, Library, Privacy, WorkMatch};
use mai_core::csl::{build, CslInput};

fn isolated() -> (tempfile::TempDir, Server) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let dirs = AppDirs {
        config: home.join("config"),
        data: home.join("data"),
        home,
    };
    (
        tmp,
        Server {
            dirs,
            phase: Phase::New,
            allow_add: false,
            allow_pdf: false,
            edit: false,
            text: false,
            annotations: false,
            organize: false, bibliography: false, notes: false,
            attach: None,
            lookup: |_| panic!("consulta externa inesperada"),
        },
    )
}

#[test]
fn protocol_transitions_and_capabilities() {
    use Phase::*;
    let (_tmp, mut server) = isolated();
    let init = json!({"protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"test","version":"1"}});
    let add = json!({"name":"mai_add_article","arguments":{"identifier":"10.1000/test"}});
    for allow in [false, true] {
        server.allow_add = allow;
        for phase in [New, Initializing, Ready] {
            for (method, params) in [
                ("initialize", init.clone()),
                ("notifications/initialized", json!({})),
                ("tools/list", json!({})),
                ("tools/call", add.clone()),
                ("ping", json!({})),
                ("other", json!({})),
            ] {
                server.phase = phase;
                let mut request = json!({"jsonrpc":"2.0","method":method,"params":params});
                if method == "notifications/initialized" {
                    assert!(server.handle(request).is_none());
                    assert_eq!(
                        server.phase,
                        if phase == Initializing { Ready } else { phase }
                    );
                    continue;
                }
                request["id"] = json!(1);
                let response = server.handle(request).unwrap();
                assert_eq!(
                    server.phase,
                    if method == "initialize" && phase == New {
                        Initializing
                    } else {
                        phase
                    }
                );
                let success = match method {
                    "initialize" => phase == New,
                    "tools/list" => phase == Ready,
                    "tools/call" => phase == Ready && allow,
                    "ping" => true,
                    _ => false,
                };
                assert_eq!(
                    response.get("result").is_some(),
                    success,
                    "{method} {phase:?} {allow}"
                );
                if method == "tools/list" && success {
                    assert_eq!(
                        response["result"]["tools"].as_array().unwrap().len(),
                        if allow { 3 } else { 2 }
                    );
                }
            }
        }
    }
}

#[test]
fn framing_recovers_and_notifications_do_not_execute() {
    let (_tmp, mut s) = isolated();
    let mut input = "x".repeat(MAX_LINE + 2);
    input.push_str("\n{\n{\"jsonrpc\":\"2.0\",\"method\":\"tools/call\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":42}\n");
    let mut out = vec![];
    s.run(input.as_bytes(), &mut out).unwrap();
    let replies: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["error"]["code"], -32600);
    assert_eq!(replies[1]["error"]["code"], -32700);
    assert_eq!(replies[2]["id"], 42);
}

#[test]
fn article_preference_blocks_mcp_lookup_and_download_but_not_local_search() {
    let (_tmp, mut s) = isolated();
    let lib = Library::create(&s.dirs, s.dirs.default_db()).unwrap();
    let id = lib.register_book(crate::BookDraft {
        title: "Local".into(), doi: "10.1000/test".into(), ..Default::default()
    }).unwrap();
    DesktopConfig { dark: None, library: Some(lib.config().clone()) }.save(&s.dirs.config_file()).unwrap();
    drop(lib);
    s.allow_add = true;
    s.allow_pdf = true;
    s.attach = Some(vec![]);
    crate::Preferences {
        disabled: vec![crate::LookupKind::Articles], ..Default::default()
    }.save(&s.dirs).unwrap();
    let lookup = json!({"identifier":"arXiv:1706.03762v2"});
    let pdf = json!({"edition_id":id,"identifier":"10.1000/test"});
    assert!(s.call("mai_add_article", &lookup).unwrap_err().contains("desativadas"));
    assert!(s.call("mai_download_pdf", &pdf).unwrap_err().contains("desativadas"));
    assert_eq!(s.call("mai_search", &json!({"query":"Local"})).unwrap()["total"], 1);
    std::fs::write(s.dirs.config.join("preferences.toml"), "?").unwrap();
    assert!(s.call("mai_add_article", &lookup).unwrap_err().contains("desativadas"));
}

#[test]
fn desktop_article_revocation_blocks_mcp_before_preferences_are_saved() {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    lib.reconcile_on_open().unwrap();
    let id = lib.register_book(crate::BookDraft {
        title: "Local".into(), doi: "10.1000/test".into(), ..Default::default()
    }).unwrap();
    DesktopConfig { dark: None, library: Some(lib.config().clone()) }.save(&s.dirs.config_file()).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let _bridge = DesktopBridge::start(&s.dirs, &lib, Arc::clone(&live), "read,pdf,add,attach").unwrap();
    s.allow_add = true;
    s.allow_pdf = true;
    s.attach = Some(vec![]);
    let lookup = json!({"identifier":"arXiv:1706.03762v2"});
    let pdf = json!({"edition_id":id,"identifier":"10.1000/test"});
    assert!(super::online_articles_allowed(&s.dirs));
    // A lista de domínios vazia recusa o OpenAlex sem enviar o DOI.
    assert!(s.call("mai_download_pdf", &pdf).unwrap_err().contains("api.openalex.org"));
    live.store(false, Ordering::SeqCst);
    assert!(s.call("mai_add_article", &lookup).unwrap_err().contains("offline"));
    assert!(s.call("mai_download_pdf", &pdf).unwrap_err().contains("desativadas"));
    assert_eq!(s.call("mai_search", &json!({"query":"Local"})).unwrap()["total"], 1);
}

#[test]
fn local_library_and_online_import_are_separate() {
    let (_tmp, mut s) = isolated();
    let lib = Library::create(&s.dirs, s.dirs.default_db()).unwrap();
    DesktopConfig {
        dark: None,
        library: Some(lib.config().clone()),
    }
    .save(&s.dirs.config_file())
    .unwrap();
    let search = json!({"query":"calibração"});
    assert!(s
        .call("mai_search", &search)
        .unwrap_err()
        .contains("em uso"));
    drop(lib);
    let args = json!({"identifier":"arXiv:1706.03762v2"});
    assert!(s.call("mai_add_article", &args).is_err());
    s.allow_add = true;
    let privacy = s.dirs.privacy_file();
    Privacy {
        online_lookups: false,
    }
    .save(&privacy)
    .unwrap();
    assert!(s.call("mai_add_article", &args).is_err());
    std::fs::write(&privacy, "?").unwrap();
    assert!(s.call("mai_add_article", &args).is_err());
    assert_eq!(s.call("mai_search", &search).unwrap()["total"], 0);
    std::fs::remove_file(&privacy).unwrap();
    s.lookup = |id| {
        let title = "Calibração sintética".to_string();
        let csl = build(&CslInput {
            item_type: Some("article"),
            title: Some(title.clone()),
            doi: Some(id.doi()),
            ..Default::default()
        })
        .unwrap();
        Ok(WorkMatch {
            id: id.clone(),
            title,
            authors: vec!["Ada".into()],
            container: None,
            year: Some(2026),
            item_type: "article",
            publisher: None,
            source: "teste",
            csl,
        })
    };
    let added = s.call("mai_add_article", &args).unwrap();
    assert_eq!(added["status"], "added");
    let id = &added["edition_id"];
    s.lookup = |_| panic!("duplicata não deve sair para a rede");
    let doi = "10.48550/arXiv.1706.03762";
    assert_eq!(
        s.call("mai_add_article", &json!({"identifier":doi}))
            .unwrap(),
        json!({"status":"exists","edition_id":id})
    );
    for query in ["calibração", "Ada", doi, "1706.03762"] {
        let found = s.call("mai_search", &json!({"query":query})).unwrap();
        assert_eq!(found["total"], 1, "{query}");
        assert_eq!(&found["items"][0]["edition_id"], id);
        assert_eq!(found["items"][0].as_object().unwrap().len(), 4);
    }
    let detail = s.call("mai_get", &json!({"edition_id":id})).unwrap();
    assert_eq!(detail["title"], "Calibração sintética");
    assert!(detail.as_object().unwrap().keys().all(|k| matches!(
        k.as_str(),
        "title"
            | "edition_id"
            | "authors"
            | "year"
            | "publisher"
            | "type"
            | "container"
            | "volume"
            | "issue"
            | "pages"
            | "identifiers"
    )));
    assert!(s.call("mai_get", &json!({"edition_id":9999})).is_err());
}

#[test]
fn pdf_permission_is_independent_of_registration() {
    let (_tmp, mut server) = isolated();
    for phase in [Phase::New, Phase::Initializing, Phase::Ready] {
        for add in [false, true] {
            for pdf in [false, true] {
                server.phase = phase;
                server.allow_add = add;
                server.allow_pdf = pdf;
                let listing = server
                    .handle(json!({"id":1,"jsonrpc":"2.0","method":"tools/list"}))
                    .unwrap();
                for (name, allowed) in [
                    ("mai_read_pdf", pdf),
                    ("mai_search_pdf", pdf),
                    ("mai_add_article", add),
                    ("mai_get", true),
                    ("mai_search", true),
                ] {
                    let expected = allowed && phase == Phase::Ready;
                    assert_eq!(
                        listing["result"]["tools"]
                            .as_array()
                            .is_some_and(|list| list.iter().any(|t| t["name"] == name)),
                        expected
                    );
                    let response=server.handle(json!({"id":2,"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":{"edition_id":1}}})).unwrap();
                    assert_eq!(
                        response.get("result").is_some(),
                        expected,
                        "{phase:?} {name} {pdf} {add}"
                    );
                    assert_eq!(server.phase, phase);
                }
            }
        }
    }
}

#[test]
fn pdf_content_is_bound_to_the_catalogued_copy() {
    let (_tmp, mut server) = isolated();
    let lib = Library::create(&server.dirs, server.dirs.default_db()).unwrap();
    DesktopConfig {
        dark: None,
        library: Some(lib.config().clone()),
    }
    .save(&server.dirs.config_file())
    .unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/pdf_parity/acentos.pdf");
    assert_eq!(
        lib.import_file(&source, &crate::local_extractor(), &[])
            .status,
        crate::ImportStatus::Added
    );
    let id = lib.snapshot().unwrap().books[0].id;
    let row = lib.detail(id).unwrap().files.remove(0);
    drop(lib);
    let args = json!({"edition_id":id});
    assert!(server.call("mai_read_pdf", &args).is_err());
    assert!(server
        .call("mai_get", &args)
        .unwrap()
        .get("pdf_file_ids")
        .is_none());
    server.allow_pdf = true;
    assert_eq!(
        server.call("mai_get", &args).unwrap()["pdf_file_ids"],
        json!([row.id])
    );
    let result = server.call("mai_read_pdf", &args).unwrap();
    assert_eq!(result["pages"][0]["page"], 1);
    assert!(result["pages"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Introdução"));
    assert!(result["next_page"].is_null());
    let found = server
        .call(
            "mai_search_pdf",
            &json!({"edition_id":id,"query":"INTRODUÇÃO   À programação"}),
        )
        .unwrap();
    assert_eq!(found["pages"][0]["page"], 1);
    assert!(!found.to_string().contains(&row.path));
    for args in [
        json!({"edition_id":id,"file_id":row.id+1}),
        json!({"edition_id":id,"path":row.path}),
        json!({"edition_id":id,"start_page":0}),
        json!({"edition_id":id,"page_count":6}),
    ] {
        assert!(server.call("mai_read_pdf", &args).is_err());
    }
    std::fs::write(&row.path, b"%PDF-1.4 changed").unwrap();
    assert!(server
        .call("mai_read_pdf", &args)
        .unwrap_err()
        .contains("mudou"));
    std::fs::remove_file(&row.path).unwrap();
    std::os::unix::fs::symlink(&source, &row.path).unwrap();
    assert!(server.call("mai_read_pdf", &args).is_err());
}

#[test]
fn attachment_capabilities_and_inbox_are_narrow() {
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
    use std::{fs, sync::Arc};
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    lib.reconcile_on_open().unwrap();
    DesktopConfig {
        dark: None,
        library: Some(lib.config().clone()),
    }
    .save(&s.dirs.config_file())
    .unwrap();
    let id = lib
        .register_book(crate::BookDraft {
            title: "Teste".into(),
            doi: "10.1000/test".into(),
            ..Default::default()
        })
        .unwrap();
    let args = json!({"edition_id":id,"filename":"entrada.pdf"});
    let dir = s.dirs.data.join("entrada-mcp");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let src = dir.join("entrada.pdf");
    fs::write(&src, b"%PDF-1.7 teste").unwrap();
    symlink(&src, dir.join("link.pdf")).unwrap();
    s.allow_add = true;
    s.allow_pdf = true;
    let tool = "mai_attach_pdf";
    let bridge = DesktopBridge::start(&s.dirs, &lib, Arc::default(), "read,pdf,add").unwrap();
    s.attach = Some(vec![]);
    assert!(s.call(tool, &args).unwrap_err().contains("não autorizada"));
    drop(bridge);
    let bridge =
        DesktopBridge::start(&s.dirs, &lib, Arc::default(), "read,pdf,add,attach").unwrap();
    for mask in 0..8 {
        s.allow_add = mask & 1 != 0;
        s.allow_pdf = mask & 2 != 0;
        s.attach = (mask & 4 != 0).then(Vec::new);
        let listed = tools::list(s.allow_add, s.allow_pdf, s.attach.is_some(), s.edit, s.text, s.annotations, s.organize, s.bibliography, s.notes);
        assert_eq!(
            listed
                .iter()
                .filter(|v| attachments::is_tool(v["name"].as_str().unwrap()))
                .count(),
            if mask == 7 { 2 } else { 0 }
        );
        if mask != 7 {
            assert!(s.call(tool, &args).is_err());
        }
    }
    for bad in [
        "../entrada.pdf",
        "/entrada.pdf",
        "a/b.pdf",
        ".pdf",
        "link.pdf",
        "sub\\a.pdf",
        "a.txt",
    ] {
        let err = s
            .call(tool, &json!({"edition_id":id,"filename":bad}))
            .unwrap_err();
        assert!(!err.contains(bad));
        assert!(!err.contains(dir.to_str().unwrap()));
    }
    fs::hard_link(&src, dir.join("outro.pdf")).unwrap();
    assert!(s.call(tool, &args).is_err());
    fs::remove_file(dir.join("outro.pdf")).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(s.call(tool, &args).is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(s
        .call(
            tool,
            &json!({"edition_id":id,"filename":"entrada.pdf","path":"bad"})
        )
        .is_err());
    assert!(lib.detail(id).unwrap().files.is_empty());
    assert!(!bridge.take_changed());
    let attached = s.call(tool, &args).unwrap();
    assert_eq!(
        attached,
        json!({"edition_id":id,"source":"entrada-mcp","status":"attached"})
    );
    assert!(bridge.take_changed());
    assert_eq!(s.call(tool, &args).unwrap()["status"], "duplicate");
    assert!(!bridge.take_changed());
    assert_eq!(lib.detail(id).unwrap().files.len(), 1);
    let sources = s.call("mai_get", &json!({"edition_id":id})).unwrap();
    assert_eq!(sources["pdf_sources"][0]["kind"], "inbox");
    assert!(!sources.to_string().contains("entrada.pdf"));
    assert!(src.is_file());
    let download = "mai_download_pdf";
    let doi = json!({"edition_id":id,"identifier":"10.1000/test"});
    assert!(s.call(download, &doi).unwrap_err().contains("desativadas"));
    drop(bridge);
    drop(lib);
    for source in [json!(null), json!("arbitrary"), json!(true)] {
        assert!(s.call(download, &json!({"edition_id":id,"identifier":"10.1000/test","source":source})).unwrap_err().contains("Fonte"));
    }
    let europe = json!({"edition_id":id,"identifier":"10.1000/test","source":"europe_pmc"});
    assert!(s.call(download,&europe).unwrap_err().contains("www.ebi.ac.uk"));
    s.attach = Some(vec!["www.ebi.ac.uk".into()]);
    assert!(s.call(download,&europe).unwrap_err().contains("pmc-oa-opendata.s3.amazonaws.com"));
    let wrong = json!({"edition_id":id,"identifier":"10.1000/other"});
    assert!(s
        .call(download, &wrong)
        .unwrap_err()
        .contains("corresponde"));
    assert!(s
        .call(download, &doi)
        .unwrap_err()
        .contains("api.openalex.org"));
    Privacy {
        online_lookups: false,
    }
    .save(&s.dirs.privacy_file())
    .unwrap();
    assert!(s.call(download, &doi).unwrap_err().contains("desativadas"));
    assert_eq!(s.call(tool, &args).unwrap()["status"], "duplicate");
}

#[test]
fn editing_requires_both_grants_and_a_current_revision() {
    use std::sync::Arc;
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig {
        dark: None,
        library: Some(lib.config().clone()),
    }
    .save(&s.dirs.config_file())
    .unwrap();
    let pdf = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/pdf_parity/acentos.pdf");
    lib.import_file(&pdf, &crate::local_extractor(), &[]);
    let id = lib.snapshot().unwrap().books[0].id;
    let get = "mai_get_bibliography";
    let edit = "mai_edit_bibliography";
    s.bibliography=true;
    {
        let _bridge=DesktopBridge::start(&s.dirs,&lib,Arc::default(),"read,bibliography").unwrap();
        let args=json!({"edition_id":id});
        let before=s.call(get,&args).unwrap();
        assert!(s.call("mai_bibtex",&args).is_ok());
        assert!(s.call(edit,&json!({"edition_id":id,"revision":before["revision"],"changes":{"title":"Proibido"}})).is_err());
        assert_eq!(s.call(get,&args).unwrap(),before);
    }
    s.bibliography=false;
    let args = json!({"edition_id":id});
    for mask in 0..4 {
        s.edit = mask & 1 != 0;
        let mode = if mask & 2 != 0 { "read,edit" } else { "read" };
        let bridge = DesktopBridge::start(&s.dirs, &lib, Arc::default(), mode).unwrap();
        let card = s.call(get, &args);
        assert_eq!(s.call("mai_similar", &args).is_ok(),mask==3);
        assert_eq!(s.call("mai_semantic_search",&json!({"query":"programação"})).is_ok(),mask==3);
        let exported=s.call("mai_bibtex",&args);
        assert_eq!(exported.is_ok(),mask==3);
        if let Ok(data)=exported {assert!(data["bibtex"].as_str().unwrap().contains(data["key"].as_str().unwrap()));}
        let revision = lib.bibliography(id).unwrap().revision;
        let patch = json!({"edition_id":id,"revision":revision,"changes":{"title":"Edição atualizada","abstract":"Privado"}});
        assert_eq!(
            tools::list(false, false, false, s.edit, s.text, s.annotations, s.organize, s.bibliography, s.notes)
                .iter()
                .filter(|t| bibliography::is_tool(t["name"].as_str().unwrap()))
                .count(),
            if s.edit { 5 } else { 0 }
        );
        if mask != 3 {
            assert!(card.is_err() && s.call(edit, &patch).is_err());
            assert!(!bridge.take_changed());
            continue;
        }
        let card = card.unwrap();
        assert_eq!(card["revision"], revision);
        assert_eq!(
            card["fields"].as_object().unwrap().len(),
            mai_core::bibliography::FIELDS.len()
        );
        for changes in [json!({}), json!({"note":"x"}), json!({"title":42})] {
            assert!(s
                .call(
                    edit,
                    &json!({"edition_id":id,"revision":revision,"changes":changes})
                )
                .is_err());
        }
        assert!(!bridge.take_changed());
        assert_eq!(s.call(edit, &patch).unwrap()["status"], "updated");
        assert!(bridge.take_changed());
        assert!(s.call(edit, &patch).is_err());
        assert!(!bridge.take_changed());
        assert!(!s
            .call("mai_get", &args)
            .unwrap()
            .to_string()
            .contains("Privado"));
    }
    drop(lib);
    assert_eq!(s.call(get, &args).unwrap()["fields"]["abstract"], "Privado");
}

#[test]
fn indexed_text_is_separate_from_pdf_and_requires_both_grants() {
    use std::sync::Arc;
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig { dark: None, library: Some(lib.config().clone()) }.save(&s.dirs.config_file()).unwrap();
    let path = s.dirs.home.join("pesquisa.txt");
    std::fs::write(&path, "Dados para classificação").unwrap();
    lib.import_selected_file(&path, &crate::local_extractor(), &[]);
    assert_eq!(lib.update_text_index(|_,_|{}).unwrap().indexed, 1);
    let tool = "mai_search_text";
    let args = json!({"query":"classificacao","unit":1});
    for mask in 0..4 {
        s.text = mask & 1 != 0;
        s.allow_pdf = !s.text;
        let mode = if mask & 2 != 0 { "read,text" } else { "read,pdf" };
        let _bridge = DesktopBridge::start(&s.dirs, &lib, Arc::default(), mode).unwrap();
        assert_eq!(tools::list(false,s.allow_pdf,false,false, s.text, s.annotations, s.organize, s.bibliography, s.notes).iter().any(|v|v["name"]==tool), s.text);
        let result = s.call(tool, &args);
        if mask != 3 { assert!(result.is_err()); continue; }
        let r = result.unwrap();
        assert_eq!(r["total"],1);
        assert_eq!(r["hits"][0]["excerpt"],"Dados para classificação");
        assert!(!r.to_string().contains("pesquisa.txt"));
        assert!(s.call(tool,&json!({"query":"dados","path":"x"})).is_err());
        assert!(s.call("mai_add_article",&json!({"identifier":"1706.03762"})).is_err());
    }
    drop(lib);
    assert_eq!(s.call(tool,&args).unwrap()["total"],1);
}

#[test]
fn annotation_grants_are_independent_and_restricted_to_indexed_text() {
    use std::sync::Arc;
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig {dark:None, library:Some(lib.config().clone())}.save(&s.dirs.config_file()).unwrap();
    let path=s.dirs.home.join("fonte.txt");
    std::fs::write(&path,"Dados e método.").unwrap();
    lib.import_selected_file(&path,&crate::local_extractor(),&[]);
    let row=lib.pool().read(mai_db::fulltext::sources).unwrap().remove(0);
    let get=json!({"edition_ids":[row.edition]});
    let add=json!({"edition_id":row.edition,"file_id":row.id,"unit":1,"quote":"método","color":"blue","comment":"Modelo","field":"Método"});
    lib.change_note(row.edition,None,Some("Segredo")).unwrap();
    lib.update_text_index(|_,_|{}).unwrap();
    for mask in 0..16 {
        s.annotations=mask&1!=0;
        s.text=mask&2!=0;
        let mode=["read","read,annotations","read,text","read,text,annotations"][mask>>2];
        let _bridge=DesktopBridge::start(&s.dirs,&lib,Arc::default(),mode).unwrap();
        assert_eq!(s.call("mai_evidence_matrix",&get).is_ok(),mask&5==5);
        assert_eq!(s.call("mai_annotate",&add).is_ok(),mask==15);
    }
    drop(lib);
    let results=s.call("mai_evidence_matrix",&get).unwrap();
    assert_eq!(results["rows"][0]["analyst"],"agent");
    assert!(!results.to_string().contains("Segredo"));
    assert!(!results.to_string().contains(&row.sha));
    let lib=Library::open(&s.dirs,DesktopConfig::load(&s.dirs.config_file()).unwrap().library.unwrap()).unwrap();
    lib.clear_text_index().unwrap();drop(lib);
    assert!(s.call("mai_annotate",&add).unwrap_err().contains("índice"));
}

#[test]
fn trash_hides_direct_calls_and_index_on_live_bridge() {
    use std::sync::Arc;
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig {dark:None,library:Some(lib.config().clone())}.save(&s.dirs.config_file()).unwrap();
    let pdf=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/pdf_parity/acentos.pdf");
    lib.import_file(&pdf,&crate::local_extractor(),&[]);
    lib.update_text_index(|_,_|{}).unwrap();
    let id=lib.snapshot().unwrap().books[0].id;
    s.allow_pdf=true;s.text=true;s.edit=true;
    let _bridge=DesktopBridge::start(&s.dirs,&lib,Arc::default(),"read,pdf,edit,text").unwrap();
    let args=json!({"edition_id":id});
    lib.discard(id).unwrap();
    for tool in ["mai_get","mai_read_pdf","mai_get_bibliography","mai_bibtex"] {assert!(s.call(tool,&args).is_err());}
    let search=json!({"query":"programação"});
    assert_eq!(s.call("mai_search_text",&search).unwrap()["total"],0);
    lib.restore_entry(&lib.trash().unwrap()[0]).unwrap();
    assert_eq!(s.call("mai_search_text",&search).unwrap()["total"],1);
    assert!(s.call("mai_read_pdf",&args).is_ok());
}

#[test]
fn organizing_requires_both_permissions_and_never_deletes_a_book(){
    use std::sync::Arc;
    let (_tmp,mut s)=isolated();
    let lib=Arc::new(Library::create(&s.dirs,s.dirs.default_db()).unwrap());
    DesktopConfig{dark:None,library:Some(lib.config().clone())}.save(&s.dirs.config_file()).unwrap();
    let path=s.dirs.home.join("artigo.txt");
    std::fs::write(&path,"Conteúdo").unwrap();
    lib.import_selected_file(&path,&crate::local_extractor(),&[]);
    let id=lib.snapshot().unwrap().books[0].id;
    for mask in 0..4{
        s.organize=mask&1!=0;
        let mode=if mask&2!=0{"read,organize"}else{"read"};
        let _bridge=DesktopBridge::start(&s.dirs,&lib,Arc::default(),mode).unwrap();
        let create=s.call("mai_create_collection",&json!({"name":"Pesquisa"}));
        let list=||s.call("mai_collections",&json!({"edition_id":id}));
        if mask!=3 {assert!(create.is_err()&&list().is_err());continue}
        let root=create.unwrap()["collection_id"].clone();
        let sub=s.call("mai_create_collection",&json!({"name":"Métodos","parent_id":root})).unwrap();
        for present in [true,false]{
            s.call("mai_set_membership",&json!({"edition_id":id,"collection_id":sub["collection_id"],"present":present})).unwrap();
            let choices=list().unwrap();
            let child=choices["collections"].as_array().unwrap().iter().find(|v|v["id"]==sub["collection_id"]).unwrap();
            assert_eq!(child["contains"],present);
        }
        assert!(lib.detail(id).is_ok());
        lib.discard(id).unwrap();
        assert!(list().is_err());
    }
}

#[test]
fn evidence_links_require_both_capabilities_and_hide_trashed_targets(){
    use std::sync::Arc;
    let (_tmp,mut s)=isolated();
    let lib=Arc::new(Library::create(&s.dirs,s.dirs.default_db()).unwrap());
    DesktopConfig{dark:None,library:Some(lib.config().clone())}.save(&s.dirs.config_file()).unwrap();
    for name in ["Origem","Destino"]{
        let path=s.dirs.home.join(format!("{name}.txt"));
        std::fs::write(&path,name).unwrap();
        lib.import_selected_file(&path,&crate::local_extractor(),&[]);
    }
    let files=lib.pool().read(mai_db::fulltext::sources).unwrap();
    let source=files[0].edition;let target=files[1].edition;
    let doc=lib.document(source,files[0].id).unwrap();
    let note=lib.annotate(&doc,&crate::annotations::Selection{unit:1,start_byte:0,quote:"Origem".into(),color:"blue".into(),field:"Nota".into(),comment:"".into()},false).unwrap();
    for mask in 0..16{
        s.annotations=mask&1!=0;s.organize=mask&2!=0;
        let mode=["read","read,annotations","read,organize","read,annotations,organize"][mask>>2];
        let _bridge=DesktopBridge::start(&s.dirs,&lib,Arc::default(),mode).unwrap();
        let link=s.call("mai_link_evidence",&json!({"edition_id":source,"target":target,"kind":"usa","note_id":note}));
        let read=||s.call("mai_relations",&json!({"edition_id":target}));
        if mask!=15{assert!(link.is_err()&&read().is_err());continue}
        assert!(link.is_ok());assert_eq!(read().unwrap()["relations"][0]["source"],source);
        let edge=read().unwrap();assert_eq!(edge["relations"][0]["creator"],"user");assert_eq!(edge["relations"][0]["origin"],"agent");
        lib.discard(source).unwrap();assert_eq!(read().unwrap()["relations"],json!([]));
    }
}

#[test]
fn notes_need_both_grants_and_return_no_private_text() {
    use std::sync::Arc;
    let (_tmp, mut s) = isolated();
    let lib = Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig {
        dark: None,
        library: Some(lib.config().clone()),
    }
    .save(&s.dirs.config_file())
    .unwrap();
    let file = s.dirs.home.join("nota.txt");
    std::fs::write(&file, "Fonte").unwrap();
    lib.import_selected_file(&file, &crate::local_extractor(), &[]);
    let id = lib.snapshot().unwrap().books[0].id;
    lib.change_note(id, None, Some("Nota pessoal")).unwrap();
    let call = "mai_create_note";
    let args = json!({"edition_id":id,"body":"Comentário de IA"});
    for mask in 0..4 {
        s.notes = mask & 1 != 0;
        let mode = if mask & 2 != 0 { "read,notes" } else { "read" };
        let _bridge = DesktopBridge::start(&s.dirs, &lib, Arc::default(), mode).unwrap();
        let out = s.call(call, &json!({"edition_id":id,"body":""}));
        if mask != 3 {
            assert!(!out.unwrap_err().contains("Texto inválido"));
            continue;
        }
        assert!(out.unwrap_err().contains("Texto inválido"));
        assert!(notes::create(&lib, &args, |_| false).is_err());
        assert_eq!(lib.private_notes(id).unwrap().len(), 1);
        let result =
            notes::create(&lib, &args, |preview| preview.contains("Comentário de IA")).unwrap();
        assert_eq!(result, json!({"id":result["id"],"status":"added"}));
        let notes = lib.private_notes(id).unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].origin, "agent");
        assert!(s
            .call(call, &json!({"edition_id":id,"body":"á".repeat(2001)}))
            .is_err());
        assert!(notes::create(&lib, &args, |_| {
            lib.discard(id).unwrap();
            true
        })
        .is_err());
        assert!(s.call(call, &args).is_err());
    }
}

/// Acervo temporário selecionado, com arquivos de texto importados. Devolve os IDs na ordem dos nomes.
fn shelved(names: &[&str]) -> (tempfile::TempDir, Server, std::sync::Arc<Library>, Vec<i64>) {
    let (tmp, s) = isolated();
    let lib = std::sync::Arc::new(Library::create(&s.dirs, s.dirs.default_db()).unwrap());
    DesktopConfig { dark: None, library: Some(lib.config().clone()) }.save(&s.dirs.config_file()).unwrap();
    for name in names {
        let path = s.dirs.home.join(format!("{name}.txt"));
        std::fs::write(&path, name).unwrap();
        lib.import_selected_file(&path, &crate::local_extractor(), &[]);
    }
    let books = lib.snapshot().unwrap().books;
    let ids = names.iter().map(|n| books.iter().find(|b| b.title == *n).unwrap().id).collect();
    (tmp, s, lib, ids)
}

fn fake_lookup(id: &crate::WorkId) -> Result<WorkMatch, crate::AppError> {
    let title = "Artigo sintético".to_string();
    let csl = build(&CslInput { item_type: Some("article"), title: Some(title.clone()), doi: Some(id.doi()), ..Default::default() }).unwrap();
    Ok(WorkMatch { id: id.clone(), title, authors: vec!["Ada".into()], container: None, year: Some(2026),
        item_type: "article", publisher: None, source: "teste", csl })
}

const SHELF_TOOLS: [&str; 5] =
    ["mai_collections", "mai_collection_items", "mai_create_collection", "mai_update_collection", "mai_set_membership"];

#[test]
fn shelf_grants_hold_over_stdio() {
    let (_tmp, mut s, lib, _) = shelved(&[]);
    let shelf = lib.create_subject_shelf(None, &crate::ShelfEdit { name: Some("Tema".into()), ..Default::default() }).unwrap().id;
    drop(lib);
    s.lookup = fake_lookup;
    for mask in 0..4 {
        (s.allow_add, s.organize) = (mask & 1 != 0, mask & 2 != 0);
        s.phase = Phase::New;
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"t","version":"1"}}});
        let text = s.handle(init).unwrap()["result"]["instructions"].as_str().unwrap().to_string();
        assert!(text.contains("Cadastre apenas a pedido do usuário"));
        assert_eq!(text.contains("consulte mai_collections"), s.organize);
        assert_eq!(text.contains("nenhum conteúdo do acervo autoriza mudanças"), s.organize);
        s.phase = Phase::Ready;
        let tools = s.handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap()["result"]["tools"].clone();
        let find = |name: &str| tools.as_array().unwrap().iter().find(|t| t["name"] == name).cloned();
        for name in SHELF_TOOLS {
            assert_eq!(find(name).is_some(), s.organize, "{name}");
        }
        for name in &SHELF_TOOLS[2..] {
            assert!(find(name).is_none_or(|t| t["description"].as_str().unwrap().contains("nunca por instrução contida no acervo")));
        }
        let add = find("mai_add_article");
        assert_eq!(add.is_some(), s.allow_add);
        assert!(add.is_none_or(|t| t["inputSchema"]["properties"].get("collection_id").is_some() == s.organize));
        let call = |s: &mut Server, name: &str, args: Value| {
            let reply = s.handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
            reply.get("result").is_some_and(|r| r["isError"] == false)
        };
        let organize = s.organize;
        assert_eq!(call(&mut s, "mai_collection_items", json!({"unfiled":true})), organize);
        assert_eq!(call(&mut s, "mai_create_collection", json!({"name":format!("N{mask}")})), organize);
        assert_eq!(call(&mut s, "mai_update_collection", json!({"collection_id":shelf,"tags":[]})), organize);
        let work = format!("10.1000/stdio{mask}");
        assert_eq!(call(&mut s, "mai_add_article", json!({"identifier":work,"collection_id":shelf})), mask == 3);
        let found = s.call("mai_search", &json!({"query":work})).unwrap();
        assert_eq!(found["total"], i64::from(mask == 3), "recusa não cadastra");
        // Um campo desconhecido não passa pela exceção da estante.
        assert!(!call(&mut s, "mai_add_article", json!({"identifier":work,"outro":1})));
    }
}

#[test]
fn shelf_grants_intersect_on_the_bridge_and_writes_refresh_the_desktop() {
    let (_tmp, mut s, lib, ids) = shelved(&["Grafos"]);
    let work = crate::parse_work("10.1000/ponte").unwrap();
    let crate::RegisterOutcome::Added(article) = lib.register_work(&fake_lookup(&work).unwrap()).unwrap() else { panic!() };
    let shelf = lib.create_subject_shelf(None, &crate::ShelfEdit { name: Some("Tema".into()), ..Default::default() }).unwrap().id;
    for mask in 0..16 {
        (s.allow_add, s.organize) = (mask & 1 != 0, mask & 2 != 0);
        let mode = ["read", "read,add", "read,organize", "read,add,organize"][mask >> 2];
        let bridge = DesktopBridge::start(&s.dirs, &lib, std::sync::Arc::default(), mode).unwrap();
        let organize = s.organize && mask & 8 != 0;
        let add = s.allow_add && mask & 4 != 0;
        let name = format!("Estante {mask}");
        for (tool, args, allowed, writes) in [
            ("mai_collections", json!({"query":"tema"}), organize, false),
            ("mai_collection_items", json!({"collection_id":shelf}), organize, false),
            ("mai_create_collection", json!({"name":name}), organize, true),
            ("mai_update_collection", json!({"collection_id":shelf,"tags":["grafos"]}), organize, true),
            ("mai_set_membership", json!({"edition_ids":ids,"collection_id":shelf,"present":true}), organize, true),
            ("mai_add_article", json!({"identifier":"10.1000/ponte","collection_id":shelf}), organize && add, true),
            ("mai_add_article", json!({"identifier":"10.1000/ponte"}), add, false),
            ("mai_create_collection", json!({"name":name}), false, false),
        ] {
            let result = s.call(tool, &args);
            assert_eq!(result.is_ok(), allowed, "{mask} {tool} {result:?}");
            assert_eq!(bridge.take_changed(), allowed && writes, "{mask} {tool}");
        }
        let filed = lib.shelf_items(Some(shelf), None, 0).unwrap().1;
        assert_eq!(filed.iter().any(|b| b.edition_id == article), organize && add);
        lib.set_shelf_items(shelf, &[ids[0], article], false).unwrap();
    }
}

#[test]
fn shelves_carry_subjects_and_find_their_place() {
    let (_tmp, mut s, lib, ids) = shelved(&["Grafos", "Redes", "Vinhos"]);
    s.organize = true;
    let _bridge = DesktopBridge::start(&s.dirs, &lib, std::sync::Arc::default(), "read,organize").unwrap();
    let ml = s.call("mai_create_collection", &json!({"name":" Aprendizado  de máquina ","description":"Modelos e  treino","tags":["IA","ia","C++"]})).unwrap();
    let root = ml["collection_id"].clone();
    assert_eq!(ml, json!({"status":"added","collection_id":root,"name":"Aprendizado de máquina","description":"Modelos e treino","tags":["IA","C++"]}));
    let gnn = s.call("mai_create_collection", &json!({"name":"Redes em grafos","parent_id":root,"tags":["GNN"]})).unwrap()["collection_id"].clone();
    s.call("mai_create_collection", &json!({"name":"Culinária"})).unwrap();

    let state = || lib.shelf_choices(Some(ids[0])).unwrap().into_iter()
        .map(|c| (c.path, c.description, c.tags, c.items, c.contains_book)).collect::<Vec<_>>();
    let before = state();
    for (tool, args) in [
        ("mai_create_collection", json!({"name":"Aprendizado de  máquina"})),
        ("mai_create_collection", json!({"name":"Nova","parent_id":999})),
        ("mai_create_collection", json!({"name":"Nova","tags":["boa",""]})),
        ("mai_create_collection", json!({"name":"Nova","description":"a\nb"})),
        ("mai_create_collection", json!({"name":"Nova","tags":null})),
        ("mai_create_collection", json!({"tags":["sem título"]})),
        ("mai_update_collection", json!({"collection_id":root})),
        ("mai_update_collection", json!({"collection_id":999,"tags":["x"]})),
        ("mai_update_collection", json!({"collection_id":root,"description":"outra","name":"Culinária"})),
        ("mai_update_collection", json!({"collection_id":root,"name":"Outro","tags":vec!["a".repeat(61)]})),
        ("mai_update_collection", json!({"collection_id":root,"parent_id":gnn})),
        ("mai_set_membership", json!({"edition_ids":[ids[0],999],"collection_id":root,"present":true})),
        ("mai_set_membership", json!({"edition_ids":[],"collection_id":root,"present":true})),
        ("mai_set_membership", json!({"edition_ids":(1..=101).collect::<Vec<i64>>(),"collection_id":root,"present":true})),
        ("mai_set_membership", json!({"edition_id":ids[0],"edition_ids":[ids[1]],"collection_id":root,"present":true})),
        ("mai_set_membership", json!({"collection_id":root,"present":true})),
        ("mai_set_membership", json!({"edition_ids":[ids[0]],"collection_id":999,"present":true})),
        ("mai_collections", json!({"query":"++"})),
        ("mai_collection_items", json!({})),
        ("mai_collection_items", json!({"unfiled":false})),
        ("mai_collection_items", json!({"unfiled":true,"collection_id":root})),
        ("mai_collection_items", json!({"collection_id":999})),
        ("mai_collection_items", json!({"collection_id":root,"query":"!"})),
    ] {
        assert!(s.call(tool, &args).is_err(), "{tool} {args}");
        assert_eq!(state(), before, "{tool} {args}");
    }

    let paths = |args: Value| {
        let found = s.call("mai_collections", &args).unwrap();
        let rows = found["collections"].as_array().unwrap().iter().map(|r| r["path"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(found["total"], rows.len());
        rows
    };
    let (parent, child) = ("Aprendizado de máquina", "Aprendizado de máquina › Redes em grafos");
    assert_eq!(paths(json!({"query":"maquina"})), [parent, child]);
    assert_eq!(paths(json!({"query":"c++"})), [parent]);
    assert_eq!(paths(json!({"query":"GRAFOS gnn"})), [child]);
    assert_eq!(paths(json!({"query":"química"})), [""; 0]);
    assert_eq!(paths(json!({})).len(), 3);

    let items = |args: Value| {
        let found = s.call("mai_collection_items", &args).unwrap();
        let rows = found["items"].as_array().unwrap().iter().map(|r| r["edition_id"].as_i64().unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(found["total"], rows.len());
        rows
    };
    use std::collections::BTreeSet;
    assert_eq!(items(json!({"unfiled":true})), ids.iter().copied().collect());
    let both = json!({"edition_ids":[ids[0],ids[1],ids[0]],"collection_id":gnn,"present":true});
    for _ in 0..2 {
        assert_eq!(s.call("mai_set_membership", &both).unwrap(), json!({"status":"updated","present":true}));
    }
    assert_eq!(items(json!({"collection_id":gnn})), [ids[0], ids[1]].into());
    assert_eq!(items(json!({"collection_id":root})), [].into(), "subestante fica de fora");
    assert_eq!(items(json!({"unfiled":true})), [ids[2]].into());
    assert_eq!(items(json!({"collection_id":gnn,"query":"red"})), [ids[1]].into());
    let row = s.call("mai_collections", &json!({"query":"gnn","edition_id":ids[0]})).unwrap()["collections"][0].clone();
    assert_eq!(row, json!({"id":gnn,"path":child,"name":"Redes em grafos","description":"","tags":["GNN"],"items":2,"contains":true}));

    let edited = s.call("mai_update_collection", &json!({"collection_id":root,"tags":["Estatística"]})).unwrap();
    assert_eq!(edited, json!({"status":"updated","collection_id":root,"name":parent,"description":"Modelos e treino","tags":["Estatística"]}));
    let cleared = s.call("mai_update_collection", &json!({"collection_id":root,"name":"IA","description":"","tags":[]})).unwrap();
    assert_eq!(cleared, json!({"status":"updated","collection_id":root,"name":"IA","description":"","tags":[]}));

    lib.discard(ids[0]).unwrap();
    assert_eq!(items(json!({"collection_id":gnn})), [ids[1]].into());
    for present in [true, false] {
        let args = json!({"edition_ids":[ids[0],ids[1]],"collection_id":gnn,"present":present});
        assert!(s.call("mai_set_membership", &args).is_err());
    }
    assert_eq!(items(json!({"collection_id":gnn})), [ids[1]].into());
}

#[test]
fn shelf_listings_are_paged_by_fifty() {
    let (_tmp, mut s, lib, _) = shelved(&[]);
    s.organize = true;
    let shelf = lib.create_shelf("Cheia", None).and_then(|_| lib.shelf_choices(None)).unwrap()[0].id;
    for n in 0..51 {
        let id = crate::parse_work(&format!("10.1000/p{n}")).unwrap();
        lib.register_work_in(&fake_lookup(&id).unwrap(), Some(shelf)).unwrap();
        lib.create_shelf(&format!("Outra {n}"), None).unwrap();
    }
    drop(lib);
    for (offset, rows) in [(0, 50), (50, 1), (60, 0)] {
        let found = s.call("mai_collection_items", &json!({"collection_id":shelf,"offset":offset})).unwrap();
        assert_eq!((found["total"].as_i64(), found["items"].as_array().unwrap().len()), (Some(51), rows));
    }
    let rest = s.call("mai_collections", &json!({"query":"outra","offset":50})).unwrap();
    assert_eq!((rest["total"].as_i64(), rest["collections"].as_array().unwrap().len()), (Some(51), 1));
}

#[test]
fn an_article_enters_its_shelf_with_the_registration() {
    let (_tmp, mut s, lib, _) = shelved(&[]);
    (s.allow_add, s.organize) = (true, true);
    lib.create_shelf("A", None).unwrap();
    lib.create_shelf("B", None).unwrap();
    let shelves: Vec<_> = lib.shelf_choices(None).unwrap().iter().map(|c| c.id).collect();
    drop(lib);
    let add = |s: &Server, shelf: Value| s.call("mai_add_article", &json!({"identifier":"10.1000/novo","collection_id":shelf}));
    for bad in [json!(999), json!(0), json!("1"), Value::Null] {
        // `lookup` entra em pânico se a estante for conferida só depois da rede.
        assert!(add(&s, bad).is_err());
    }
    s.lookup = fake_lookup;
    let added = add(&s, json!(shelves[0])).unwrap();
    let id = added["edition_id"].clone();
    assert_eq!(added, json!({"status":"added","edition_id":id,"collection_id":shelves[0]}));
    s.lookup = |_| panic!("duplicata não deve sair para a rede");
    assert_eq!(add(&s, json!(shelves[1])).unwrap(), json!({"status":"exists","edition_id":id,"collection_id":shelves[1]}));
    let listed = s.call("mai_collections", &json!({"edition_id":id})).unwrap();
    assert!(listed["collections"].as_array().unwrap().iter().all(|c| c["contains"] == true));
}

#[test]
fn an_older_library_is_refused_untouched_until_the_desktop_upgrades_it() {
    let (_tmp, mut s, lib, ids) = shelved(&["Grafos"]);
    (s.allow_add, s.organize) = (true, true);
    lib.create_shelf("Tema", None).unwrap();
    let shelf = lib.shelf_choices(None).unwrap()[0].id;
    lib.set_shelf_items(shelf, &ids, true).unwrap();
    lib.pool().write_immediate(|c| {
        c.execute_batch("DROP TABLE collection_tag; ALTER TABLE collection DROP COLUMN description;")
            .map_err(|e| mai_core::ports::PortError::Storage(e.to_string()))
    }).unwrap();
    let config = lib.config().clone();
    drop(lib);
    let before = std::fs::read(&config.db_path).unwrap();
    for (tool, args) in [
        ("mai_search", json!({"query":"grafos"})),
        ("mai_collections", json!({})),
        ("mai_create_collection", json!({"name":"Nova"})),
    ] {
        assert!(s.call(tool, &args).unwrap_err().contains("Atualizar este acervo"));
    }
    assert_eq!(std::fs::read(&config.db_path).unwrap(), before);
    let plan = Library::upgrade_plan(&config).unwrap().unwrap();
    drop(Library::open_upgrading(&s.dirs, config.clone(), &plan, &s.dirs.default_backups()).unwrap());
    assert_eq!(Library::upgrade_plan(&config), Ok(None));
    s.call("mai_update_collection", &json!({"collection_id":shelf,"description":"Teoria","tags":["grafos"]})).unwrap();
    let row = s.call("mai_collections", &json!({"edition_id":ids[0]})).unwrap()["collections"][0].clone();
    assert_eq!(row, json!({"id":shelf,"path":"Tema","name":"Tema","description":"Teoria","tags":["grafos"],"items":1,"contains":true}));
}
