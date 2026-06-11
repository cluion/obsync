use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::process::{Child, Command, Stdio};

#[derive(Serialize, Deserialize, Debug)]
struct IpcMessage {
    #[serde(rename = "type")]
    msg_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    db: Option<String>,
    #[serde(rename = "docId", skip_serializing_if = "Option::is_none")]
    doc_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<serde_json::Value>,
}

struct Sidecar {
    child: Child,
    counter: u64,
}

impl Sidecar {
    fn start(couchdb_url: &str) -> Result<Self> {
        let deno_bin = option_env!("DENO_BIN").unwrap_or("deno");
        let child = Command::new(deno_bin)
            .args([
                "run",
                "--allow-net",
                "--allow-read",
                "--allow-env",
                "js/sidecar.ts",
                couchdb_url,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn deno sidecar")?;

        Ok(Self { child, counter: 0 })
    }

    fn next_id(&mut self) -> String {
        self.counter += 1;
        format!("msg-{}", self.counter)
    }

    fn send(&mut self, msg: &IpcMessage) -> Result<()> {
        let stdin = self.child.stdin.as_mut().context("no stdin")?;
        let json = serde_json::to_string(msg)? + "\n";
        stdin.write_all(json.as_bytes())?;
        stdin.flush()?;
        Ok(())
    }

    fn recv(&mut self) -> Result<serde_json::Value> {
        let stdout = self.child.stdout.as_mut().context("no stdout")?;
        let reader = std::io::BufReader::new(stdout);
        let mut lines = reader.lines();
        let line = lines.next().context("no response")??;
        let value: serde_json::Value = serde_json::from_str(&line)?;
        Ok(value)
    }

    fn request(&mut self, mut msg: IpcMessage) -> Result<serde_json::Value> {
        msg.id = Some(self.next_id());
        self.send(&msg)?;
        let resp = self.recv()?;
        if resp["type"] == "error" {
            anyhow::bail!("sidecar error: {}", resp["error"]);
        }
        Ok(resp)
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.kill();
    }
}

fn main() -> Result<()> {
    println!("=== PouchDB Sidecar PoC ===\n");

    let couchdb_url = "http://admin:admin@127.0.0.1:5984";
    println!("Starting Deno sidecar (PouchDB) connecting to {}...", couchdb_url);

    let mut sidecar = Sidecar::start(couchdb_url)?;

    // Wait for ready message
    let ready = sidecar.recv()?;
    println!("Sidecar ready: {:?}\n", ready);

    // Test 1: Ping
    println!("--- Test 1: Ping ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "ping".into(),
        id: None,
        db: None,
        doc_id: None,
        doc: None,
    })?;
    println!("Ping response: {:?}\n", resp);

    // Test 2: Info
    println!("--- Test 2: Info ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "info".into(),
        id: None,
        db: None,
        doc_id: None,
        doc: None,
    })?;
    println!("Info response: {:?}\n", resp);

    // Test 3: Create database
    println!("--- Test 3: Create Database ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "create_db".into(),
        id: None,
        db: Some("obsync_poc".into()),
        doc_id: None,
        doc: None,
    })?;
    println!("Create DB response: {:?}\n", resp);

    // Test 4: Put a document
    println!("--- Test 4: Put Document ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "put".into(),
        id: None,
        db: Some("obsync_poc".into()),
        doc_id: None,
        doc: Some(serde_json::json!({
            "_id": "test-doc-1",
            "title": "Hello from Rust via PouchDB!",
            "content": "This document was created through Rust -> Deno -> PouchDB -> CouchDB",
            "tags": ["poc", "obsync"],
        })),
    })?;
    println!("Put response: {:?}\n", resp);

    // Test 5: Get the document back
    println!("--- Test 5: Get Document ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "get".into(),
        id: None,
        db: Some("obsync_poc".into()),
        doc_id: Some("test-doc-1".into()),
        doc: None,
    })?;
    println!("Get response: {:?}\n", resp);

    // Test 6: Put more documents
    println!("--- Test 6: Put Multiple Documents ---");
    for i in 2..=5 {
        let resp = sidecar.request(IpcMessage {
            msg_type: "put".into(),
            id: None,
            db: Some("obsync_poc".into()),
            doc_id: None,
            doc: Some(serde_json::json!({
                "_id": format!("test-doc-{}", i),
                "title": format!("Document {}", i),
                "content": format!("Content for doc {}", i),
            })),
        })?;
        println!("  doc {} -> rev: {}", i, resp["rev"]);
    }
    println!();

    // Test 7: Get all docs
    println!("--- Test 7: All Docs ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "all_docs".into(),
        id: None,
        db: Some("obsync_poc".into()),
        doc_id: None,
        doc: None,
    })?;
    println!("Total docs: {}", resp["rows"].as_array().map(|a| a.len()).unwrap_or(0));

    if let Some(rows) = resp["rows"].as_array() {
        for row in rows {
            if let Some(doc) = row.get("doc") {
                println!("  {} - {}", doc["_id"], doc["title"]);
            }
        }
    }
    println!();

    // Test 8: Changes feed
    println!("--- Test 8: Changes Feed ---");
    let resp = sidecar.request(IpcMessage {
        msg_type: "changes".into(),
        id: None,
        db: Some("obsync_poc".into()),
        doc_id: None,
        doc: None,
    })?;
    println!("Changes since 0: {} results, last_seq: {}", resp["results"].as_array().map(|a| a.len()).unwrap_or(0), resp["lastSeq"]);
    println!();

    println!("=== All tests passed! ===");
    println!("Rust -> Deno -> PouchDB -> CouchDB integration works!");

    Ok(())
}
