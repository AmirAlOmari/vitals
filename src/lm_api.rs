//! LM Studio's REST API: the models on disk, and loading and unloading them.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// A model on disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub key: String,
    pub name: String,
    pub quant: String,
    pub size: u64,
    /// Identifiers of its loaded copies.
    pub instances: Vec<String>,
}

pub fn models(port: u16) -> Result<Vec<Entry>, String> {
    let v = call(port, "GET", "/api/v1/models", None, Duration::from_secs(5))?;
    let list = v["models"].as_array().ok_or("LM Studio sent an unexpected answer")?;
    Ok(list.iter().map(entry).collect())
}

fn entry(m: &Value) -> Entry {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    Entry {
        key: text(&m["key"]),
        name: text(&m["display_name"]),
        quant: text(&m["quantization"]["name"]),
        size: m["size_bytes"].as_u64().unwrap_or(0),
        instances: m["loaded_instances"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| text(&i["id"]))
            .collect(),
    }
}

/// Loads a model with the settings saved for it in LM Studio. Large ones can take minutes.
pub fn load(port: u16, key: &str) -> Result<(), String> {
    let body = json!({ "model": key });
    call(port, "POST", "/api/v1/models/load", Some(body), Duration::from_secs(900)).map(drop)
}

pub fn unload(port: u16, instance: &str) -> Result<(), String> {
    let body = json!({ "instance_id": instance });
    call(port, "POST", "/api/v1/models/unload", Some(body), Duration::from_secs(60)).map(drop)
}

fn call(
    port: u16,
    method: &str,
    path: &str,
    body: Option<Value>,
    wait: Duration,
) -> Result<Value, String> {
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            "LM Studio didn't answer in time".to_string()
        }
        _ => format!("Can't reach LM Studio: {e}"),
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut tcp = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).map_err(io)?;
    tcp.set_read_timeout(Some(wait)).map_err(io)?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    // HTTP/1.0 keeps the answer simple: no chunks, and the connection closes at the end.
    let request = format!(
        "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(request.as_bytes()).map_err(io)?;
    let mut answer = Vec::new();
    tcp.read_to_end(&mut answer).map_err(io)?;
    parse(&String::from_utf8_lossy(&answer))
}

fn parse(answer: &str) -> Result<Value, String> {
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("LM Studio sent an empty answer")?;
    let status: u16 = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if (200..300).contains(&status) && v["error"].is_null() {
        return Ok(v);
    }
    let message = v["error"]["message"].as_str().or(v["error"].as_str());
    Err(match (status, message) {
        (401 | 403, _) => "LM Studio's server asks for an API token, which Vitals doesn't support".into(),
        (_, Some(m)) => m.to_string(),
        _ => format!("LM Studio answered with error {status}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_answers_and_errors() {
        let ok = r#"{"models":[{"key":"a","display_name":"A","quantization":{"name":"Q4"},"size_bytes":7,
            "loaded_instances":[{"id":"a:2"}]},{"key":"b","quantization":null}]}"#;
        let v = parse(&format!("HTTP/1.1 200 OK\r\nX: y\r\n\r\n{ok}")).unwrap();
        let a = entry(&v["models"][0]);
        assert_eq!((a.name.as_str(), a.quant.as_str(), a.size), ("A", "Q4", 7));
        assert_eq!(a.instances, ["a:2"]);
        assert_eq!(entry(&v["models"][1]), Entry { key: "b".into(), ..Default::default() });
        let err = |s: &str| parse(s).unwrap_err();
        assert_eq!(err("HTTP/1.1 404 Not Found\r\n\r\n{\"error\":{\"message\":\"No such model\"}}"), "No such model");
        assert!(err("HTTP/1.1 401 Unauthorized\r\n\r\n{}").contains("token"));
        assert!(err("HTTP/1.1 500 X\r\n\r\n<html>").contains("500"));
        assert!(parse("").is_err());
    }
}
