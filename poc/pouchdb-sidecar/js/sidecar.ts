// PouchDB Sidecar for Rust IPC
// Runs inside Deno, communicates with Rust via JSON over stdin/stdout
//
// Protocol:
//   Rust -> Sidecar:  JSON line on stdin  {"type": "...", ...}
//   Sidecar -> Rust:  JSON line on stdout {"type": "...", ...}

import PouchDB from "npm:pouchdb-core@9";
import pouchdbHttp from "npm:pouchdb-adapter-http@9";
import pouchdbMapreduce from "npm:pouchdb-mapreduce@9";
import pouchdbReplication from "npm:pouchdb-replication@9";

PouchDB.plugin(pouchdbHttp);
PouchDB.plugin(pouchdbMapreduce);
PouchDB.plugin(pouchdbReplication);

const COUCHDB_URL = Deno.args[0] || "http://admin:admin@localhost:5984";

const decoder = new TextDecoder();
const encoder = new TextEncoder();

interface IpcMessage {
  type: string;
  id?: string;
  db?: string;
  docId?: string;
  doc?: Record<string, unknown>;
  [key: string]: unknown;
}

const dbs = new Map<string, PouchDB.Database>();

function getDb(name: string): PouchDB.Database {
  if (!dbs.has(name)) {
    const remoteUrl = `${COUCHDB_URL}/${name}`;
    dbs.set(name, new PouchDB(remoteUrl));
  }
  return dbs.get(name)!;
}

function respond(msg: Record<string, unknown>) {
  const line = JSON.stringify(msg) + "\n";
  Deno.stdout.writeSync(encoder.encode(line));
}

async function handleMessage(msg: IpcMessage) {
  try {
    switch (msg.type) {
      case "ping":
        respond({ type: "pong", id: msg.id });
        break;

      case "info":
        respond({ type: "info", id: msg.id, couchdbUrl: COUCHDB_URL, denoVersion: Deno.version.deno });
        break;

      case "put": {
        const db = getDb(msg.db!);
        const result = await db.put(msg.doc as PouchDB.Core.PutDocument<unknown>);
        respond({ type: "put_ok", id: msg.id, rev: result.rev });
        break;
      }

      case "get": {
        const db = getDb(msg.db!);
        const doc = await db.get(msg.docId!);
        respond({ type: "get_ok", id: msg.id, doc });
        break;
      }

      case "all_docs": {
        const db = getDb(msg.db!);
        const result = await db.allDocs({ include_docs: true });
        respond({ type: "all_docs_ok", id: msg.id, rows: result.rows });
        break;
      }

      case "changes": {
        const db = getDb(msg.db!);
        const result = await db.changes({ since: (msg.since as string) || "0", include_docs: true });
        respond({ type: "changes_ok", id: msg.id, results: result.results, lastSeq: result.last_seq });
        break;
      }

      case "replicate_to": {
        const source = getDb(msg.db!);
        const targetUrl = msg.target as string;
        const target = new PouchDB(targetUrl);
        const result = await source.replicate.to(target);
        respond({ type: "replicate_ok", id: msg.id, docsRead: result.docs_read, docsWritten: result.docs_written });
        break;
      }

      case "replicate_from": {
        const target = getDb(msg.db!);
        const sourceUrl = msg.source as string;
        const source = new PouchDB(sourceUrl);
        const result = await source.replicate.to(target);
        respond({ type: "replicate_ok", id: msg.id, docsRead: result.docs_read, docsWritten: result.docs_written });
        break;
      }

      case "create_db": {
        const dbName = msg.db!;
        const resp = await fetch(`${COUCHDB_URL}/${dbName}`, { method: "PUT" });
        const body = await resp.json();
        respond({ type: "create_db_ok", id: msg.id, ok: body.ok, status: resp.status });
        break;
      }

      default:
        respond({ type: "error", id: msg.id, error: `unknown type: ${msg.type}` });
    }
  } catch (err: unknown) {
    const errMsg = err instanceof Error ? err.message : (typeof err === "object" ? JSON.stringify(err) : String(err));
    respond({ type: "error", id: msg.id, error: errMsg });
  }
}

async function readLoop() {
  const buf = new Uint8Array(65536);
  let leftover = "";

  while (true) {
    const n = await Deno.stdin.read(buf);
    if (n === null) break;

    leftover += decoder.decode(buf.subarray(0, n));
    const lines = leftover.split("\n");
    leftover = lines.pop()!;

    for (const line of lines) {
      if (!line.trim()) continue;
      try {
        const msg = JSON.parse(line);
        await handleMessage(msg);
      } catch {
        respond({ type: "error", error: "invalid JSON" });
      }
    }
  }
}

respond({ type: "ready", couchdbUrl: COUCHDB_URL });
readLoop();
