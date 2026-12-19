use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use kyber_mcp::papers::local::LocalStore;
use kyber_mcp::papers::server::PapersServer;
use kyber_mcp::papers::surfsense::{SurfSenseStore, note_content, parse_note};
use kyber_mcp::papers::{Citation, CitationIn, Paper, PaperStore, paper_id_for};
use serde_json::{Value, json};

fn store_contract(store: &dyn PaperStore) {
    let url = "https://arxiv.org/abs/2007.00258";
    let (p, created) = store
        .add(Paper {
            url: url.into(),
            ..Paper::new("LIO-SAM")
        })
        .unwrap();
    assert!(created);
    assert_eq!(p.id, "arxiv-2007.00258");
    let (again, created) = store
        .add(Paper {
            url: url.into(),
            ..Paper::new("changed")
        })
        .unwrap();
    assert!(!created);
    assert_eq!(again.title, "LIO-SAM");

    store
        .add(Paper {
            abstract_text: "smoothing".into(),
            ..Paper::new("Factor graphs for SLAM")
        })
        .unwrap();
    store
        .add(Paper {
            abstract_text: "mentions slam once".into(),
            ..Paper::new("Something else")
        })
        .unwrap();
    let hits: Vec<String> = store.search("slam", 10).unwrap().into_iter().map(|p| p.title).collect();
    assert_eq!(hits, ["Factor graphs for SLAM", "Something else"]);
    assert!(store.search("   ", 10).unwrap().is_empty());

    let tagged = store
        .tag(&p.id, &["MPC".into(), " ".into(), "mpc".into()])
        .unwrap()
        .unwrap();
    assert_eq!(tagged.tags, ["mpc"]);
    assert_eq!(store.get(&p.id).unwrap().unwrap().tags, ["mpc"]);
    assert!(store.tag("p-missing", &["x".into()]).unwrap().is_none());
    assert!(store.get("p-missing").unwrap().is_none());
    assert_eq!(store.recent(2).unwrap().len(), 2);

    citations_contract(store, &p.id);
}

fn cite(title: &str, url: &str) -> Citation {
    CitationIn {
        paper_id: None,
        title: title.into(),
        url: url.into(),
        year: None,
    }
    .resolve()
    .unwrap()
}

/// `lio` is LIO-SAM (arxiv-2007.00258), already stored.
fn citations_contract(store: &dyn PaperStore, lio: &str) {
    // A new paper that cites LIO-SAM (stored) and LOAM (not stored), filed with its references.
    let (fast, _) = store
        .add(Paper {
            url: "https://arxiv.org/abs/2010.08196".into(),
            cites: vec![
                cite("LIO-SAM", "https://arxiv.org/pdf/2007.00258v3"),
                cite("LOAM", ""),
                cite("LIO-SAM again", "https://arxiv.org/abs/2007.00258"),
            ],
            ..Paper::new("FAST-LIO")
        })
        .unwrap();
    let ids: Vec<&str> = fast.cites.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, [lio, paper_id_for("LOAM", "").as_str()], "deduped by id");

    // Later: one more reference, a repeat that fills in a year, and a self-citation that's dropped.
    let mut loam = cite("LOAM", "");
    loam.year = Some(2014);
    let more = [
        loam,
        cite("Factor graphs", "https://x/fg"),
        cite("FAST-LIO", "https://arxiv.org/abs/2010.08196"),
    ];
    let updated = store.add_citations(&fast.id, &more).unwrap().unwrap();
    assert_eq!(updated.cites.len(), 3);
    assert_eq!(updated.cites[1].year, Some(2014));
    assert_eq!(store.get(&fast.id).unwrap().unwrap().cites, updated.cites);
    assert!(store.add_citations("p-missing", &more).unwrap().is_none());

    // The other direction: who cites LIO-SAM.
    let by: Vec<String> = store.cited_by(lio).unwrap().into_iter().map(|p| p.id).collect();
    assert_eq!(by, std::slice::from_ref(&fast.id));
    assert!(store.cited_by(&fast.id).unwrap().is_empty());
}

#[test]
fn citation_ids() {
    let c = cite("LIO-SAM", "https://arxiv.org/abs/2007.00258");
    assert_eq!(c.id, "arxiv-2007.00258");
    let given = CitationIn {
        paper_id: Some("p-abc".into()),
        title: "x".into(),
        url: String::new(),
        year: None,
    };
    assert_eq!(given.resolve().unwrap().id, "p-abc");
    let bad = CitationIn {
        paper_id: Some("../x".into()),
        ..given.clone()
    };
    assert!(bad.resolve().is_err());
    let empty = CitationIn {
        paper_id: None,
        title: " ".into(),
        url: String::new(),
        year: None,
    };
    assert!(empty.resolve().is_err());
}

#[test]
fn old_records_without_cites_still_read() {
    let p: Paper = serde_json::from_str(r#"{"id": "p-1", "title": "T"}"#).unwrap();
    assert!(p.cites.is_empty());
    // and an empty list isn't written back
    assert!(!serde_json::to_string(&p).unwrap().contains("cites"));
}

#[test]
fn ids() {
    assert_eq!(
        paper_id_for("x", "https://arxiv.org/abs/2401.01234v2"),
        "arxiv-2401.01234"
    );
    let id = paper_id_for("Some Title", "");
    assert!(id.starts_with("p-") && id.len() == 14);
    assert_eq!(id, paper_id_for("  some title ", ""));
}

#[test]
fn local_store() {
    let d = tempfile::tempdir().unwrap();
    let store = LocalStore::open(d.path()).unwrap();
    store_contract(&store);
    assert!(store.get("../etc/passwd").is_err());
    assert!(store.get("..").is_err());
}

#[test]
fn note_round_trip() {
    let p = Paper {
        id: "p-1".into(),
        url: "https://x".into(),
        authors: vec!["A".into(), "B".into()],
        year: Some(2024),
        abstract_text: "text with ``` fences".into(),
        tags: vec!["slam".into()],
        cites: vec![Citation {
            id: "arxiv-2007.00258".into(),
            title: "LIO-SAM".into(),
            url: "https://arxiv.org/abs/2007.00258".into(),
            year: Some(2020),
        }],
        ..Paper::new("T")
    };
    let note = note_content(&p);
    assert!(note.starts_with("# T\n\nA, B, 2024\n\nhttps://x\n\nTags: slam\n\n"));
    assert!(note.contains("## Cites (1)\n\n- LIO-SAM (2020) https://arxiv.org/abs/2007.00258\n"));
    assert_eq!(parse_note(&note), Some(p));
    assert_eq!(parse_note("a plain note"), None);
}

/// A stand-in for SurfSense's `/api`: workspaces and notes, kept in memory.
struct FakeSurfSense {
    notes: BTreeMap<i64, (String, String)>,
    next: i64,
    requests: Vec<String>,
}

fn respond(stream: &mut std::net::TcpStream, status: u16, body: &Value) {
    let text = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn fake_surfsense() -> (String, Arc<Mutex<FakeSurfSense>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(FakeSurfSense {
        notes: BTreeMap::new(),
        next: 1,
        requests: vec![],
    }));
    let s = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let (method, target) = (parts.next().unwrap().to_string(), parts.next().unwrap().to_string());
            let mut len = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let body: Value = if len > 0 {
                serde_json::from_slice(&body).unwrap()
            } else {
                Value::Null
            };
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let mut st = s.lock().unwrap();
            st.requests.push(format!("{method} {path}"));
            let segs: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
            match (method.as_str(), segs.as_slice()) {
                ("GET", ["workspaces"]) => respond(&mut stream, 200, &json!([{"id": 7, "name": "My Workspace"}])),
                ("GET", ["workspaces", "7", "documents"]) => {
                    assert!(query.contains("document_type=NOTE"));
                    let rows: Vec<Value> = st
                        .notes
                        .iter()
                        .rev()
                        .map(|(id, (t, _))| json!({"id": id, "title": t}))
                        .collect();
                    respond(&mut stream, 200, &json!(rows));
                }
                ("POST", ["workspaces", "7", "documents"]) => {
                    let id = st.next;
                    st.next += 1;
                    let (t, c) = (
                        body["title"].as_str().unwrap().to_string(),
                        body["content"].as_str().unwrap().to_string(),
                    );
                    st.notes.insert(id, (t.clone(), c.clone()));
                    respond(&mut stream, 201, &json!({"id": id, "title": t, "content": c}));
                }
                ("GET", ["workspaces", "7", "documents", id]) => {
                    let id: i64 = id.parse().unwrap();
                    match st.notes.get(&id) {
                        Some((t, c)) => respond(&mut stream, 200, &json!({"id": id, "title": t, "content": c})),
                        None => respond(&mut stream, 404, &json!({"detail": "not found"})),
                    }
                }
                ("PATCH", ["workspaces", "7", "documents", id]) => {
                    let id: i64 = id.parse().unwrap();
                    let note = st.notes.get_mut(&id).unwrap();
                    note.1 = body["content"].as_str().unwrap().to_string();
                    let t = note.0.clone();
                    respond(&mut stream, 200, &json!({"id": id, "title": t}));
                }
                _ => respond(&mut stream, 404, &json!({"detail": "no route"})),
            }
        }
    });
    (base, state)
}

#[test]
fn surfsense_store() {
    let (base, state) = fake_surfsense();
    // A note the user wrote themselves is ignored, not an error.
    {
        let mut st = state.lock().unwrap();
        st.notes.insert(100, ("My own note".into(), "just text".into()));
    }
    let store = SurfSenseStore::new(&base, "My Workspace");
    store_contract(&store);
    let st = state.lock().unwrap();
    assert_eq!(st.notes.len(), 5); // four papers + the user's note
    assert!(
        st.notes
            .values()
            .any(|(t, c)| t == "LIO-SAM" && c.contains("Tags: mpc"))
    );
    // Each note is read once, not on every call.
    let reads = st
        .requests
        .iter()
        .filter(|r| r.starts_with("GET /api/workspaces/7/documents/"))
        .count();
    assert_eq!(reads, 1, "{:?}", st.requests);
}

#[test]
fn surfsense_missing_workspace() {
    let (base, _) = fake_surfsense();
    let store = SurfSenseStore::new(&base, "Kyber");
    let err = store.recent(5).unwrap_err().to_string();
    assert!(err.contains("no workspace named"), "{err}");
}

#[test]
fn server_lists_tools() {
    let d = tempfile::tempdir().unwrap();
    let server = PapersServer::new(Arc::new(LocalStore::open(d.path()).unwrap()));
    let mut names: Vec<String> = server
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_citations",
            "add_paper",
            "get_citations",
            "get_paper",
            "recent_papers",
            "search_papers",
            "tag_paper"
        ]
    );
}
