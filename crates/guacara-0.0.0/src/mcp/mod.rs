//! A tool server for agents: the Model Context Protocol over a reader and a writer.
//!
//! The transport is newline-delimited JSON-RPC 2.0 (what an agent host starts as a subprocess and speaks to over
//! standard input and output), `tools` only, handled one request at a time. JSON is what the protocol demands, and it
//! is built and read with Guatiao's. [`serve`] writes nothing but protocol messages to its writer; the settings in
//! [`AgentSettings`] decide what an agent may do, and every call goes through the library as a caller named `mcp`,
//! unattended: the server never prompts, so a locked instance answers locked and needs a person.
//!
//! A tool's result is a JSON document with an `outcome` word (`done`, `missing`, `locked`, `refused`, ...) and, when
//! it is not done, a `why`. Nothing it holds is a secret value, except what `read_secret` is allowed to give.

#[cfg(feature = "rest")]
pub(crate) mod granted;
mod tools;

use core::sync::atomic::AtomicBool;
use std::io::{BufRead, Read, Write};

use guacara_api::Caller;
use guacara_api::guatiao::{Alloc, FromValue, List, Map, TryAsRef, Value};
use guatiao_serde::Presentation;

use crate::{AgentSettings, Guacara};

/// The protocol revisions this server speaks, newest first. `initialize` is answered with the client's revision when
/// it is one of these, else with the first.
pub const REVISIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The longest request line read; a longer one is refused and skipped.
const MAX_LINE: usize = 4 * 1024 * 1024;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

const INSTRUCTIONS: &str = "Obtain secrets without reading them. Use use_secret to run a program with a secret in its \
environment, on its input or in a file; add_item and update_item, where the host allows writing, take references to other \
secrets or ask for values to be generated; read_secret only works where the host allows revealing a value. A secret is named by a reference: \
secret:<instance>/<item>#<field>.";

/// What a tool answered: the document, and whether it is a failure the agent should notice.
pub(crate) struct Reply {
    body: Map,
    error: bool,
}

/// The tools a server has.
pub(crate) trait Tools {
    /// What a client is told of them all.
    fn instructions(&self) -> &'static str;

    /// The answer to `tools/list`.
    fn list(&self) -> Value;

    /// Does `name` for a client that says it is `on_behalf`; `None` for a tool there is not.
    fn call(&self, name: &str, arguments: &Value, on_behalf: Option<&str>) -> Option<Reply>;
}

/// What a tool call is handled with.
pub(crate) struct Server<'a> {
    pub(crate) guacara: &'a Guacara,
    pub(crate) agents: &'a AgentSettings,
    pub(crate) interrupt: &'a AtomicBool,
}

/// Serves requests read from `input` until it ends, writing each answer to `output` as one line.
///
/// `interrupt` ends a program `use_secret` is running when it is raised. Nothing but protocol messages is written to
/// `output`.
///
/// # Errors
///
/// An I/O error reading `input` or writing `output`.
pub fn serve(
    guacara: &Guacara,
    agents: &AgentSettings,
    interrupt: &AtomicBool,
    mut input: impl BufRead,
    mut output: impl Write,
) -> std::io::Result<()> {
    let server = Server {
        guacara,
        agents,
        interrupt,
    };
    let mut session = Session::new(&server);
    loop {
        let mut line = String::new();
        let read = (&mut input)
            .take(MAX_LINE as u64 + 1)
            .read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        if line.len() > MAX_LINE && !line.ends_with('\n') {
            // Skip what is left of the line.
            let mut rest = Vec::new();
            input.read_until(b'\n', &mut rest)?;
            let answer = error(Value::null(), INVALID_REQUEST, "the request is too large");
            send(&mut output, &answer)?;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = session.answer(line.trim()) {
            send(&mut output, &answer)?;
        }
    }
}

fn send(output: &mut impl Write, message: &Value) -> std::io::Result<()> {
    let text = guatiao_serde::text::json::to_string(message, Presentation::new())
        .map_err(|_| std::io::Error::other("a message could not be written as JSON"))?;
    output.write_all(text.as_bytes())?;
    output.write_all(b"\n")?;
    output.flush()
}

fn response(id: Value, result: Value) -> Value {
    let mut message = Map::new();
    message.set("jsonrpc", "2.0");
    message.set("id", id);
    message.set("result", result);
    message.into()
}

fn error(id: Value, code: i64, text: &str) -> Value {
    let mut failure = Map::new();
    failure.set("code", code);
    failure.set("message", text);
    let mut message = Map::new();
    message.set("jsonrpc", "2.0");
    message.set("id", id);
    message.set("error", failure);
    message.into()
}

fn text_of(value: &Value) -> Option<String> {
    String::from_value(value).ok()
}

impl Tools for Server<'_> {
    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    fn list(&self) -> Value {
        tools::list()
    }

    fn call(&self, name: &str, arguments: &Value, on_behalf: Option<&str>) -> Option<Reply> {
        tools::exists(name).then_some(())?;
        let mut caller = Caller::new("mcp");
        caller.on_behalf = on_behalf.map(str::to_owned);
        caller.attended = false;
        caller.purpose = TryAsRef::<Map>::try_as_ref(arguments)
            .and_then(|a| a.get("purpose"))
            .and_then(text_of);
        Some(tools::call(self, &caller, name, arguments))
    }
}

/// One client's conversation: what it said of itself, and the tools it has.
pub(crate) struct Session<'a> {
    tools: &'a dyn Tools,
    on_behalf: Option<String>,
}

impl<'a> Session<'a> {
    pub(crate) fn new(tools: &'a dyn Tools) -> Self {
        Self {
            tools,
            on_behalf: None,
        }
    }

    /// Answers the message `text`, where it takes an answer.
    pub(crate) fn answer(&mut self, text: &str) -> Option<Value> {
        match guatiao_serde::text::json::from_str(text, Alloc::rust(), Presentation::new()) {
            Ok(message) => self.handle(&message),
            Err(_) => Some(error(Value::null(), PARSE_ERROR, "not JSON")),
        }
    }

    /// Answers one message; a notification, or a message that is a response, is answered with nothing.
    fn handle(&mut self, message: &Value) -> Option<Value> {
        let Some(map) = TryAsRef::<Map>::try_as_ref(message) else {
            return Some(error(Value::null(), INVALID_REQUEST, "not a request"));
        };
        let id = map.get("id").cloned();
        let Some(method) = map.get("method").and_then(text_of) else {
            // A response to something this server never asked, or not a message at all.
            return if map.contains_key("result") || map.contains_key("error") {
                None
            } else {
                Some(error(
                    id.unwrap_or_else(Value::null),
                    INVALID_REQUEST,
                    "no method",
                ))
            };
        };
        let params = map.get("params");
        let result = match method.as_str() {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(Map::new().into()),
            "tools/list" => Ok(self.tools.list()),
            "tools/call" => self.call(params),
            other if other.starts_with("notifications/") => return None,
            _ => Err((METHOD_NOT_FOUND, "no such method".to_owned())),
        };
        // A request without an id is a notification: nothing is answered.
        let id = id?;
        Some(match result {
            Ok(result) => response(id, result),
            Err((code, why)) => error(id, code, &why),
        })
    }

    fn initialize(&mut self, params: Option<&Value>) -> Value {
        let params = params.and_then(|p| TryAsRef::<Map>::try_as_ref(p));
        let requested = params
            .and_then(|p| p.get("protocolVersion"))
            .and_then(text_of);
        let version = requested
            .as_deref()
            .and_then(|r| REVISIONS.iter().find(|v| **v == r))
            .copied()
            .unwrap_or(REVISIONS[0]);
        self.on_behalf = params
            .and_then(|p| p.get("clientInfo"))
            .and_then(|c| TryAsRef::<Map>::try_as_ref(c))
            .and_then(|c| {
                let name = c.get("name").and_then(text_of)?;
                Some(match c.get("version").and_then(text_of) {
                    Some(v) => format!("{name} {v}"),
                    None => name,
                })
            });
        let mut capabilities = Map::new();
        capabilities.set("tools", Map::new());
        let mut info = Map::new();
        info.set("name", "guacara");
        info.set("version", env!("CARGO_PKG_VERSION"));
        let mut result = Map::new();
        result.set("protocolVersion", version);
        result.set("capabilities", capabilities);
        result.set("serverInfo", info);
        result.set("instructions", self.tools.instructions());
        result.into()
    }

    fn call(&self, params: Option<&Value>) -> Result<Value, (i64, String)> {
        let params = params
            .and_then(|p| TryAsRef::<Map>::try_as_ref(p))
            .ok_or((INVALID_PARAMS, "tools/call takes a name".to_owned()))?;
        let name = params
            .get("name")
            .and_then(text_of)
            .ok_or((INVALID_PARAMS, "tools/call takes a name".to_owned()))?;
        let empty = Value::from(Map::new());
        let arguments = params.get("arguments").unwrap_or(&empty);
        let on_behalf = self.on_behalf.as_deref();
        let reply = self.tools.call(&name, arguments, on_behalf);
        let reply = reply.ok_or((INVALID_PARAMS, "no such tool".to_owned()))?;
        let document: Value = reply.body.into();
        let text = guatiao_serde::text::json::to_string(&document, Presentation::new())
            .map_err(|_| (INVALID_PARAMS, "the result could not be written".to_owned()))?;
        let mut part = Map::new();
        part.set("type", "text");
        part.set("text", text);
        let mut content = List::new();
        content.push(part);
        let mut result = Map::new();
        result.set("content", content);
        result.set("structuredContent", document);
        result.set("isError", reply.error);
        Ok(result.into())
    }
}
