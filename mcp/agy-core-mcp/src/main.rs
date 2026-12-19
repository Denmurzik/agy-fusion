mod batch_read_tool;
mod code_exec_tool;
mod edit_tool;
mod fetch_tool;
mod glob_tool;
mod grep_tool;
mod outline_tool;
mod util;

use serde_json::{json, Value};
use std::io::{self, BufRead, BufWriter, Write};
use std::sync::{Arc, Mutex};
use std::thread;

fn send_json(writer: &Arc<Mutex<BufWriter<io::Stdout>>>, val: &Value) {
    if let Ok(mut w) = writer.lock() {
        if let Ok(line) = serde_json::to_string(val) {
            let _ = w.write_all(line.as_bytes());
            let _ = w.write_all(b"\n");
            let _ = w.flush();
        }
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn err_response(id: Value, code: i64, msg: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": msg
        }
    })
}

fn dispatch_tool(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "grep" => grep_tool::execute(args),
        "glob" => glob_tool::execute(args),
        "batch_read" => batch_read_tool::execute(args),
        "outline" => outline_tool::execute(args),
        "multi_edit" => edit_tool::execute(args),
        "fetch_url" => fetch_tool::execute(args),
        "code_exec" => code_exec_tool::execute(args),
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn handle_request(
    req: Value,
    writer: Arc<Mutex<BufWriter<io::Stdout>>>,
    workers: &mut Vec<thread::JoinHandle<()>>,
) {
    workers.retain(|h| !h.is_finished());

    let id = match req.get("id") {
        Some(v) if !v.is_null() => v.clone(),
        _ => return, // JSON-RPC notification -> no response
    };

    let method = match req.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            send_json(&writer, &err_response(id, -32600, "Invalid Request: missing method"));
            return;
        }
    };

    match method {
        "initialize" => {
            let proto = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05");
            let res = json!({
                "protocolVersion": proto,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "agy-core",
                    "version": "1.0.0"
                }
            });
            send_json(&writer, &ok_response(id, res));
        }
        "ping" => {
            send_json(&writer, &ok_response(id, json!({})));
        }
        "tools/list" => {
            let res = json!({
                "tools": [
                    grep_tool::schema(),
                    glob_tool::schema(),
                    batch_read_tool::schema(),
                    outline_tool::schema(),
                    edit_tool::schema(),
                    fetch_tool::schema(),
                    code_exec_tool::schema()
                ]
            });
            send_json(&writer, &ok_response(id, res));
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

            // Execute each tool call on a worker thread so parallel calls from Antigravity run concurrently
            let handle = thread::spawn(move || {
                let payload = match dispatch_tool(&tool_name, &tool_args) {
                    Ok(text) => json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                    Err(err_text) => json!({
                        "content": [{ "type": "text", "text": err_text }],
                        "isError": true
                    }),
                };
                send_json(&writer, &ok_response(id, payload));
            });
            workers.push(handle);
        }
        _ => {
            send_json(&writer, &err_response(id, -32601, &format!("Method not found: {method}")));
        }
    }
}

fn main() {
    let stdin = io::stdin();
    let writer = Arc::new(Mutex::new(BufWriter::new(io::stdout())));
    let mut reader = io::BufReader::new(stdin.lock());
    let mut line = String::new();
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(req) => handle_request(req, Arc::clone(&writer), &mut workers),
                    Err(e) => {
                        send_json(&writer, &err_response(Value::Null, -32700, &format!("Parse error: {e}")));
                    }
                }
            }
            Err(_) => break,
        }
    }

    for h in workers {
        let _ = h.join();
    }
}
