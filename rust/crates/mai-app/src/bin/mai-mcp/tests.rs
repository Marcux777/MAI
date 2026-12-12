use super::*;
use mai_app::{DesktopConfig, Library, Privacy, WorkMatch};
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
