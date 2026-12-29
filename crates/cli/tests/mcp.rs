//! Dialogue réel avec le connecteur : mêmes échanges qu'un assistant IA, ancien ou récent.
use dirscope_core::{scan, share, Progress, ScanOptions};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn assistants_read_only_what_is_shared() {
    let base = std::env::temp_dir().join(format!("dirscope-mcp-{}", std::process::id()));
    let (data, home) = (base.join("donnees"), base.join("disque"));
    for (f, size) in [("Films/été.mkv", 50_000), ("Films/court.mp4", 9_000), ("Papiers/bulletin de paie Dupont.pdf", 5_000), (".ssh/cle_serveur_x", 700), ("notes.txt", 100)] {
        let p = home.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![1u8; size]).unwrap();
    }
    let file = data.join(if cfg!(windows) { "DirScope" } else { "dirscope" }).join("shared-analysis.bin");
    let mut child = Command::new(env!("CARGO_BIN_EXE_dirscope-cli"))
        .arg("mcp")
        .env("LOCALAPPDATA", &data)
        .env("XDG_DATA_HOME", &data)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let mut raw = |line: &str| -> Value {
        writeln!(to, "{line}").unwrap();
        let mut s = String::new();
        from.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    };
    let mut ask = |method: &str, params: Value| raw(&json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }).to_string());

    // Ancienne poignée de main
    let r = ask("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }));
    assert_eq!((&r["id"], &r["result"]["protocolVersion"]), (&json!(7), &json!("2025-06-18")));
    assert_eq!(ask("initialize", json!({ "protocolVersion": "1999-01-01" }))["result"]["protocolVersion"], "2025-11-25");
    // Protocole récent
    let meta = |v: &str| json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": v, "io.modelcontextprotocol/clientCapabilities": {} } });
    let r = ask("server/discover", meta("2026-07-28"));
    assert_eq!((&r["result"]["resultType"], &r["result"]["supportedVersions"][0]), (&json!("complete"), &json!("2026-07-28")));
    assert_eq!(ask("tools/list", meta("1900-01-01"))["error"]["code"], -32022);
    let r = ask("tools/list", meta("2026-07-28"));
    assert!(r["result"]["ttlMs"].is_number() && r["result"]["tools"].as_array().unwrap().iter().all(|t| t["annotations"]["readOnlyHint"] == true));
    // Erreurs
    assert_eq!(ask("inconnu", json!({}))["error"]["code"], -32601);
    assert_eq!(ask("tools/call", json!({ "name": "delete" }))["error"]["code"], -32602);

    let mut call = |name: &str, args: Value| {
        let r = ask("tools/call", json!({ "name": name, "arguments": args }))["result"].clone();
        (r["isError"] == true, r["content"][0]["text"].as_str().unwrap().to_owned())
    };
    assert!(call("overview", json!({})).0, "rien n'est partagé");
    let (tree, _) = scan(&home, &ScanOptions::default(), &Progress::default()).unwrap();
    share::save(&tree, Some((1 << 30, 1 << 29)), &file).unwrap();
    // Les noms sensibles ne figurent pas même dans le fichier.
    let bytes = std::fs::read(&file).unwrap();
    let has = |w: &str| bytes.windows(w.len()).any(|x| x == w.as_bytes());
    assert!(has("été.mkv") && !has("Dupont") && !has("cle_serveur"));

    let (bad, text) = call("overview", json!({}));
    assert!(!bad && text.contains("Films"), "{text}");
    let films = home.join("Films").display().to_string();
    let v: Value = serde_json::from_str(&call("list_folder", json!({ "path": films })).1).unwrap();
    assert_eq!((v["items_total"].as_u64(), v["items"][0]["path"].as_str().unwrap().ends_with("été.mkv")), (Some(2), true));
    let v: Value = serde_json::from_str(&call("largest_files", json!({ "limit": 1 })).1).unwrap();
    assert!(v["files"].as_array().unwrap().len() == 1 && v["files"][0]["path"].as_str().unwrap().ends_with("été.mkv"));
    let (_, text) = call("list_folder", json!({ "path": home.join("Papiers") }));
    assert!(text.contains("[private name]") && !text.contains("Dupont"), "{text}");
    assert!(call("find_by_name", json!({ "query": "Dupont" })).1.contains("[]"));
    assert!(call("find_by_name", json!({})).0);
    assert!(call("list_folder", json!({ "path": home.join("absent") })).0);
    assert!(!call("unused_items", json!({ "days": 1 })).0);
    // Fichier abîmé : refusé. Partage arrêté : plus rien n'est lisible.
    let mut broken = bytes.clone();
    let mid = broken.len() / 2;
    broken[mid] ^= 1;
    std::fs::write(&file, &broken[..]).unwrap();
    assert!(share::load(&file).is_err());
    assert!(share::load(&home.join("notes.txt")).is_err());
    std::fs::remove_file(&file).unwrap();
    assert!(call("overview", json!({})).0);

    drop(to);
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&base).unwrap();
}
