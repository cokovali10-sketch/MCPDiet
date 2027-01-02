//! Zero-dependency Streamable HTTP MCP client supporting JSON and SSE (`text/event-stream`).
//!
//! Plain `http://` endpoints use a pure `std::net::TcpStream` HTTP/1.1 client with chunked
//! decoding and `Mcp-Session-Id` tracking. `https://` endpoints delegate to the system `curl`
//! binary (strict TLS verification, zero extra Rust crates).

use crate::config::UpstreamConfig;
use crate::json::{parse_json, JsonValue};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::time::Duration;

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Active remote Streamable HTTP MCP connection.
pub struct HttpUpstream {
    pub cfg: UpstreamConfig,
    url: String,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpUpstream {
    pub fn connect(cfg: UpstreamConfig) -> Result<Self, String> {
        let url = cfg
            .url
            .clone()
            .ok_or_else(|| format!("http upstream '{}' missing url", cfg.name))?;
        let mut client = Self {
            cfg,
            url,
            session_id: None,
            next_id: 1,
        };
        let init_params = format!(
            "{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"mcpdiet\",\"version\":\"{}\"}}}}",
            env!("CARGO_PKG_VERSION")
        );
        let _ = client.request("initialize", &init_params)?;
        let _ = client.notify("notifications/initialized", "{}");
        Ok(client)
    }

    pub fn list_tools(&mut self) -> Result<JsonValue, String> {
        self.request("tools/list", "{}")
    }

    pub fn call_tool(&mut self, tool_name: &str, args_json: &str) -> Result<JsonValue, String> {
        let params = format!(
            "{{\"name\":\"{}\",\"arguments\":{}}}",
            crate::json::json_escape(tool_name),
            args_json
        );
        self.request("tools/call", &params)
    }

    fn notify(&mut self, method: &str, params_json: &str) -> Result<(), String> {
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}",
            method, params_json
        );
        let _ = self.post_json(&body)?;
        Ok(())
    }

    fn request(&mut self, method: &str, params_json: &str) -> Result<JsonValue, String> {
        let id = self.next_id;
        self.next_id += 1;
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"{}\",\"params\":{}}}",
            id, method, params_json
        );
        let (status, resp_body) = self.post_json(&body)?;
        if !(200..300).contains(&status) {
            return Err(format!(
                "http upstream '{}' returned HTTP {}: {}",
                self.cfg.name,
                status,
                resp_body.chars().take(240).collect::<String>()
            ));
        }
        let val = parse_jsonrpc_body(&resp_body, id)?;
        if let Some(err) = val.get("error") {
            return Err(format!(
                "upstream '{}' error: {}",
                self.cfg.name,
                err.to_json()
            ));
        }
        Ok(val.get("result").cloned().unwrap_or(JsonValue::Null))
    }

    fn post_json(&mut self, body: &str) -> Result<(u16, String), String> {
        if self.url.starts_with("http://") {
            let (status, headers, resp_body) = http_post_tcp(
                &self.url,
                &self.cfg.headers,
                self.session_id.as_deref(),
                body,
            )?;
            if let Some(sid) = headers.get("mcp-session-id") {
                if !sid.is_empty() {
                    self.session_id = Some(sid.clone());
                }
            }
            Ok((status, resp_body))
        } else if self.url.starts_with("https://") {
            let (status, headers, resp_body) = http_post_curl(
                &self.url,
                &self.cfg.headers,
                self.session_id.as_deref(),
                body,
            )?;
            if let Some(sid) = headers.get("mcp-session-id") {
                if !sid.is_empty() {
                    self.session_id = Some(sid.clone());
                }
            }
            Ok((status, resp_body))
        } else {
            Err(format!(
                "unsupported URL scheme for '{}': {} (use http:// or https://)",
                self.cfg.name, self.url
            ))
        }
    }
}

/// Extract the JSON-RPC response from either plain JSON or SSE (`text/event-stream`).
pub fn parse_jsonrpc_body(body: &str, expected_id: u64) -> Result<JsonValue, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(JsonValue::Null);
    }
    if let Ok(v) = parse_json(trimmed) {
        return Ok(v);
    }
    let mut last_obj = None;
    for line in trimmed.lines() {
        let l = line.trim();
        if let Some(data) = l.strip_prefix("data:") {
            let payload = data.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            if let Ok(v) = parse_json(payload) {
                if v.get("id").and_then(|id| match id {
                    JsonValue::Number(n) => n.parse::<u64>().ok(),
                    _ => None,
                }) == Some(expected_id)
                {
                    return Ok(v);
                }
                last_obj = Some(v);
            }
        }
    }
    last_obj.ok_or_else(|| "could not parse JSON or SSE response from HTTP upstream".to_string())
}

fn parse_http_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("expected http:// URL, got {}", url))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped
            .find(']')
            .ok_or_else(|| format!("invalid IPv6 host in URL: {}", url))?;
        let h = stripped[..end].to_string();
        let after = &stripped[end + 1..];
        let p = if let Some(port_s) = after.strip_prefix(':') {
            port_s
                .parse::<u16>()
                .map_err(|_| format!("invalid port in URL: {}", url))?
        } else {
            80
        };
        (h, p)
    } else if let Some((h, port_s)) = authority.rsplit_once(':') {
        let p = port_s
            .parse::<u16>()
            .map_err(|_| format!("invalid port in URL: {}", url))?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), 80)
    };
    Ok((host, port, path.to_string()))
}

fn http_post_tcp(
    url: &str,
    headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &str,
) -> Result<(u16, BTreeMap<String, String>, String), String> {
    let (host, port, path) = parse_http_url(url)?;
    let addr = format!("{}:{}", host, port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {}:{}: {}", host, port, e))?
        .next()
        .ok_or_else(|| format!("no address for {}:{}", host, port))?;
    let mut stream = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT)
        .map_err(|e| format!("connect {}:{}: {}", host, port, e))?;
    let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));

    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n",
        path,
        host,
        port,
        body.len()
    );
    if let Some(sid) = session_id {
        req.push_str(&format!("Mcp-Session-Id: {}\r\n", sid));
    }
    for (k, v) in headers {
        req.push_str(&format!("{}: {}\r\n", k, v));
    }
    req.push_str("\r\n");
    req.push_str(body);

    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|e| format!("send HTTP request to {}: {}", url, e))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("read HTTP response from {}: {}", url, e))?;
    parse_http_response(&raw)
}

fn http_post_curl(
    url: &str,
    headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &str,
) -> Result<(u16, BTreeMap<String, String>, String), String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("-i")
        .arg("--max-time")
        .arg("30")
        .arg("-X")
        .arg("POST")
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("-H")
        .arg("Accept: application/json, text/event-stream");
    if let Some(sid) = session_id {
        cmd.arg("-H").arg(format!("Mcp-Session-Id: {}", sid));
    }
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{}: {}", k, v));
    }
    cmd.arg("--data-binary")
        .arg("@-")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn system curl for https upstream: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|e| format!("write request body to curl: {}", e))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("wait for curl: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "curl failed for {}: {}",
            url,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_http_response(&output.stdout)
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, BTreeMap<String, String>, String), String> {
    let text = String::from_utf8_lossy(raw);
    let sep = if let Some(i) = text.find("\r\n\r\n") {
        (i, 4)
    } else if let Some(i) = text.find("\n\n") {
        (i, 2)
    } else {
        return Err("malformed HTTP response (missing header separator)".to_string());
    };
    let head = &text[..sep.0];
    let body_raw = &text[sep.0 + sep.1..];

    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false);
    let body = if is_chunked {
        decode_chunked(body_raw)
    } else {
        body_raw.to_string()
    };
    Ok((status, headers, body))
}

fn decode_chunked(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(line_end) = rest.find("\r\n").or_else(|| rest.find('\n')) {
        let size_line = rest[..line_end].trim();
        let size_hex = size_line.split(';').next().unwrap_or("0").trim();
        let Ok(len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if len == 0 {
            break;
        }
        let after_size = if rest[line_end..].starts_with("\r\n") {
            &rest[line_end + 2..]
        } else {
            &rest[line_end + 1..]
        };
        if after_size.len() < len {
            out.push_str(after_size);
            break;
        }
        out.push_str(&after_size[..len]);
        rest = &after_size[len..];
        if let Some(s) = rest.strip_prefix("\r\n") {
            rest = s;
        } else if let Some(s) = rest.strip_prefix('\n') {
            rest = s;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_sse_and_chunked_responses() {
        let sse =
            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}\n\n";
        let v = parse_jsonrpc_body(sse, 2).unwrap();
        assert!(v.get("result").and_then(|r| r.get("tools")).is_some());

        let chunked = "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(chunked), "hello world");
    }

    #[test]
    fn connects_lists_and_calls_loopback_streamable_http_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            for i in 0..4 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 {
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                    line.clear();
                }
                let body = match i {
                    0 => {
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}"#
                    }
                    1 => "",
                    2 => {
                        r#"event: message
data: {"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ping_http","description":"Remote ping","inputSchema":{"type":"object"}}]}}

"#
                    }
                    _ => {
                        r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"pong"}]}}"#
                    }
                };
                let ctype = if i == 2 {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nMcp-Session-Id: sess-42\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    ctype,
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });

        let cfg = UpstreamConfig {
            name: "remote".to_string(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(format!("http://127.0.0.1:{}/mcp", port)),
            headers: BTreeMap::new(),
            allow_tools: Vec::new(),
            deny_tools: Vec::new(),
            passthrough_tools: Vec::new(),
            passthrough_destructive: false,
        };
        let mut client = HttpUpstream::connect(cfg).unwrap();
        assert_eq!(client.session_id.as_deref(), Some("sess-42"));
        let tools = client.list_tools().unwrap();
        assert_eq!(
            tools
                .get("tools")
                .and_then(JsonValue::as_arr)
                .unwrap()
                .len(),
            1
        );
        let call_res = client.call_tool("ping_http", "{}").unwrap();
        assert!(call_res.to_json().contains("pong"));
        handle.join().unwrap();
    }
}
