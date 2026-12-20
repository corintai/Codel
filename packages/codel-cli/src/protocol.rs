//! Read-only stdio protocols. The launcher chooses a single policy and optional snapshot.
//! Requests never supply file paths, credentials, provider settings or shell commands.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Read, Write};
use url::Url;

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Optional published snapshot, never a bindings file.
    #[arg(long)]
    catalog: Option<PathBuf>,
}
struct Workspace {
    root: PathBuf,
    display_root: PathBuf,
    entry: String,
    schema: String,
    catalog: Option<codel::ResourceCatalog>,
    buffers: BTreeMap<String, (String, String)>,
    published: BTreeSet<String>,
    symbols: BTreeSet<String>,
}
impl Workspace {
    fn open(opts: Options) -> io::Result<Self> {
        let p = opts.policy;
        let display_root = std::path::absolute(&p.source.root)?;
        let root = p.source.root.canonicalize()?;
        let entry = p
            .source
            .entry_in(&root)
            .map_err(io::Error::other)?
            .to_owned();
        let catalog = opts
            .catalog
            .map(fs::read)
            .transpose()?
            .as_deref()
            .map(codel::ResourceCatalog::from_json)
            .transpose()
            .map_err(io::Error::other)?;
        Ok(Self {
            root,
            display_root,
            entry,
            schema: p.input,
            catalog,
            buffers: BTreeMap::new(),
            published: BTreeSet::new(),
            symbols: BTreeSet::new(),
        })
    }
    fn source(&self, path: &str) -> codel::Result<String> {
        self.buffers
            .get(path)
            .map(|(_, text)| text.clone())
            .map_or_else(|| codel::read_source(&self.root, path), Ok)
    }
    fn compile(&self) -> codel::Result<Policy> {
        let p = Policy::compile(&[&self.entry], &self.source(&self.schema)?, |s| {
            self.source(s)
        })?;
        match &self.catalog {
            Some(c) => p.with_catalog(c),
            None => Ok(p),
        }
    }
    fn path(&self, uri: &str) -> Option<String> {
        let url = Url::parse(uri).ok()?;
        if url.scheme() != "file" || url.host_str().is_some() {
            return None;
        }
        let path = url.to_file_path().ok()?;
        // Editors can open the launch directory through a symlink, or send
        // the physical path (notably /private/var vs /var on macOS). Keep
        // accepting new, unsaved files, but never follow symlinks below root.
        let physical;
        let relative = if let Ok(p) = path
            .strip_prefix(&self.display_root)
            .or_else(|_| path.strip_prefix(&self.root))
        {
            p
        } else {
            physical = path.parent()?.canonicalize().ok()?.join(path.file_name()?);
            physical.strip_prefix(&self.root).ok()?
        };
        let mut full = self.root.clone();
        let mut parts = Vec::new();
        for component in relative.components() {
            let std::path::Component::Normal(name) = component else {
                return None;
            };
            full.push(name);
            if full.is_symlink() {
                return None;
            }
            parts.push(name.to_str()?);
        }
        (!parts.is_empty()).then(|| parts.join("/"))
    }
    fn uri(&self, path: &str) -> Option<String> {
        if let Some((uri, _)) = self.buffers.get(path) {
            return Some(uri.clone());
        }
        Url::from_file_path(self.display_root.join(path))
            .ok()
            .map(Into::into)
    }
    fn diagnostics(&mut self) -> Vec<Value> {
        let mut groups: BTreeMap<String, Vec<Value>> = std::mem::take(&mut self.published)
            .into_iter()
            .map(|s| (s, vec![]))
            .collect();
        let (items, severity) = match self.compile() {
            Ok(p) => {
                self.symbols = p.usage_index().keys().map(str::to_owned).collect();
                (p.warnings().to_vec(), 2)
            }
            Err(e) => (vec![json!(e)], 1),
        };
        for d in items {
            let path = match d["source"].as_str() {
                Some("input-schema") => &self.schema,
                Some(s) if !s.is_empty() => s,
                _ => &self.entry,
            };
            if let Some(uri) = self.uri(path) {
                let range = range(&self.source(path).unwrap_or_default(), &d["span"]);
                let msg = d["message"]
                    .as_str()
                    .or(d["code"].as_str())
                    .unwrap_or("Codel diagnostic");
                self.published.insert(uri.clone());
                groups
                    .entry(uri)
                    .or_default()
                    .push(json!({"source":"codel","severity":severity,
                    "code":d["code"],"message":msg,"range":range}));
            }
        }
        groups.into_iter().map(|(uri,diagnostics)|json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":diagnostics}})).collect()
    }
    fn completion(&mut self, word: Option<&Word<'_>>) -> Value {
        // A trailing dot makes the current document invalid by design.
        // Use the last successful index, or the on-disk policy when the
        // first didOpen buffer was already incomplete.
        if self.symbols.is_empty() {
            if let Ok(p) = Policy::load(&self.root, &self.entry, &self.schema) {
                self.symbols = p.usage_index().keys().map(str::to_owned).collect();
            }
        }
        let mut ids = self.symbols.clone();
        if let Ok(input) = self
            .source(&self.schema)
            .and_then(|s| codel::validate_input(&s))
        {
            add_fields(&input, "facts", &mut ids);
        }
        if let Some(c) = &self.catalog {
            ids.extend(c.search("").into_iter().map(str::to_owned));
        }
        let qualified = word.filter(|w| w.prefix.contains('.'));
        let mut suggestions = Vec::new();
        for id in ids {
            if let Some(w) = qualified {
                if id.starts_with(w.prefix) {
                    // Replace the whole token so clients never insert facts.facts.name.
                    suggestions
                        .push(json!({"label":id, "textEdit":{"range":w.range,"newText":id}}));
                }
            } else {
                suggestions.push(json!({"label":id}));
            }
        }
        Value::Array(suggestions)
    }
    fn lsp(&mut self, method: &str, params: &Value) -> Option<Value> {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        if method == "initialize" {
            return Some(
                json!({"capabilities":{"textDocumentSync":1,"hoverProvider":true,
            "definitionProvider":true,"completionProvider":{"triggerCharacters":["."]}}}),
            );
        }
        if method == "shutdown" {
            return Some(Value::Null);
        }
        let path = self.path(uri)?;
        let src = self.source(&path).ok()?;
        let word = word(&src, &params["position"]);
        if method == "textDocument/completion" {
            return Some(self.completion(word.as_ref()));
        }
        if !matches!(method, "textDocument/hover" | "textDocument/definition") {
            return None;
        }
        let p = self.compile().ok()?;
        let word = word?;
        let graph = p.usage_index();
        // State reads address members of a declaration. Services instead
        // declare an operation at the call site, with a possibly dotted ID.
        let service = word.text.rsplit_once('.').filter(|(id, op)| {
            word.service_target
                && p.definition("service", id)
                    .is_some_and(|d| d["operations"].get(*op).is_some())
        });
        let node = if let Some((id, op)) = service {
            if method == "textDocument/definition" {
                return Some(json!({"uri":uri,"range":word.range}));
            }
            let mut node = graph.describe(&format!("service.{id}")).ok()?;
            node["operation"] = json!(op);
            node
        } else {
            let token = match word.text.rsplit_once('.') {
                Some((name, "value" | "found")) if name.starts_with("state.") => name,
                _ => word.text,
            };
            if graph.keys().any(|id| id == token) {
                graph.describe(token).ok()?
            } else {
                let mut matches = graph
                    .keys()
                    .filter(|v| v.split_once('.').is_some_and(|(_, s)| s == token));
                let id = matches.next()?;
                if matches.next().is_some() {
                    return Some(Value::Null);
                }
                graph.describe(id).ok()?
            }
        };
        if method == "textDocument/hover" {
            return Some(
                json!({"contents":{"kind":"plaintext","value":serde_json::to_string_pretty(&node).ok()?}}),
            );
        }
        let src = node["source"].as_str()?;
        Some(json!({"uri":self.uri(src)?,"range":range(&self.source(src).ok()?,&node["span"])}))
    }
    fn mcp(&self, method: &str, params: &Value) -> Option<Value> {
        match method {
            "initialize" => Some(
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"codel","version":env!("CARGO_PKG_VERSION")}}),
            ),
            "ping" => Some(json!({})),
            "tools/list" => Some(json!({"tools":[
                {"name":"codel_capabilities","description":"Describe this language build","inputSchema":{"type":"object","additionalProperties":false}},
                {"name":"codel_inspect","description":"List policy symbols or inspect one qualified resource","inputSchema":{"type":"object","properties":{"resource":{"type":"string"}},"additionalProperties":false}},
                {"name":"codel_lint","description":"Compile the chosen policy offline and list diagnostics","inputSchema":{"type":"object","additionalProperties":false}},
                {"name":"codel_catalog","description":"Search the configured published snapshot","inputSchema":{"type":"object","properties":{"query":{"type":"string"}},"additionalProperties":false}}
            ]})),
            "tools/call" => {
                let name = params["name"].as_str()?;
                let args = &params["arguments"];
                let arg = match name {
                    "codel_inspect" => "resource",
                    "codel_catalog" => "query",
                    _ => "",
                };
                if !args.is_null()
                    && (!args.is_object()
                        || codel_lang::pairs(args)
                            .any(|(k, v)| k != arg || !v.is_string() || arg.is_empty()))
                {
                    return Some(tool_result(Err(codel::err(
                        "E_USAGE",
                        "invalid tool arguments",
                    ))));
                }
                let result=match name{
                    "codel_capabilities"=>Ok(codel::capabilities()),
                    "codel_inspect"=>self.compile().and_then(|p|{
                        let mut result=p.inspect(args["resource"].as_str())?;
                        if let Some(node)=result["node"].as_object_mut(){node.remove("definition");}
                        Ok(result)
                    }),
                    "codel_lint"=>self.compile().map(|p|tools::lint(&p)),
                    "codel_catalog"=>self.catalog.as_ref().map(|c|json!({"revision":c.revision(),"resources":c.search(args["query"].as_str().unwrap_or(""))})).ok_or_else(||codel::err("E_BINDING","supply a published catalog")),
                    _=>return None
                };
                Some(tool_result(result))
            }
            _ => None,
        }
    }
}
fn tool_result(r: codel::Result<Value>) -> Value {
    let failed = r.is_err();
    let value = r.unwrap_or_else(|e| json!(e));
    json!({"content":[{"type":"text","text":value.to_string()}],"isError":failed})
}
fn range(text: &str, span: &Value) -> Value {
    let position = |l: &str, c: &str| {
        let line = span[l].as_u64().unwrap_or(1).saturating_sub(1) as usize;
        let col = span[c].as_u64().unwrap_or(1).saturating_sub(1) as usize;
        let offset: usize = text
            .lines()
            .nth(line)
            .unwrap_or("")
            .chars()
            .take(col)
            .map(char::len_utf16)
            .sum();
        json!({"line":line,"character":offset})
    };
    json!({"start":position("line","column"),"end":position("end_line","end_column")})
}
fn add_fields(input: &Value, prefix: &str, ids: &mut BTreeSet<String>) {
    for (name, field) in codel_lang::pairs(&input["fields"]) {
        let path = format!("{prefix}.{name}");
        add_fields(field, &path, ids);
        ids.insert(path);
    }
}

struct Word<'a> {
    text: &'a str,
    prefix: &'a str,
    service_target: bool,
    range: Value,
}

fn word<'a>(text: &'a str, pos: &Value) -> Option<Word<'a>> {
    let row = usize::try_from(pos["line"].as_u64()?).ok()?;
    let col = usize::try_from(pos["character"].as_u64()?).ok()?;
    let line = text.lines().nth(row)?;
    let mut bytes = 0;
    let mut remaining = col;
    for c in line.chars() {
        if remaining == 0 {
            break;
        }
        remaining = remaining.checked_sub(c.len_utf16())?;
        bytes += c.len_utf8();
    }
    if remaining != 0 {
        return None;
    }
    let delim = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.');
    let start = line[..bytes]
        .rfind(delim)
        .map_or(0, |i| i + line[i..].chars().next().unwrap().len_utf8());
    let end = bytes + line[bytes..].find(delim).unwrap_or(line.len() - bytes);
    // A Service operation can have the same spelling as a State read.
    // Distinguish the selector in a mapping from an expression operand.
    let key = line[..start]
        .trim_end_matches([' ', '\t', '\'', '"'])
        .strip_suffix(':')
        .and_then(|s| s.rsplit(['{', ',', ' ', '\t']).find(|s| !s.is_empty()));
    // Identifiers contain only ASCII, so byte offsets within the token
    // are also offsets in UTF-16 code units.
    (start < end).then(|| Word {
        text: &line[start..end],
        prefix: &line[start..bytes],
        service_target: matches!(key, Some("service" | "'service'" | "\"service\"")),
        range: json!({
            "start":{"line":row,"character":col-(bytes-start)},
            "end":{"line":row,"character":col+(end-bytes)}
        }),
    })
}

const MAX: usize = 16 << 20;
fn read_message(input: &mut impl BufRead, lsp: bool) -> io::Result<Option<Vec<u8>>> {
    let mut len = None;
    let mut headers = 0;
    loop {
        let mut line = Vec::new();
        let limit = if lsp { 8192 } else { MAX };
        if input.take(limit as u64 + 1).read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line.len() > limit {
            return Err(io::Error::other("message too large"));
        }
        if !lsp {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return Ok(Some(line));
        }
        headers += line.len();
        if headers > 8192 {
            return Err(io::Error::other("headers too large"));
        }
        let line = std::str::from_utf8(&line).map_err(io::Error::other)?.trim();
        if line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("Content-Length") {
                if len.is_some() {
                    return Err(io::Error::other("duplicate Content-Length"));
                }
                len = Some(value.trim().parse::<usize>().map_err(io::Error::other)?);
            }
        }
    }
    let mut data = vec![
        0;
        len.filter(|n| *n <= MAX)
            .ok_or_else(|| io::Error::other("invalid Content-Length"))?
    ];
    input.read_exact(&mut data)?;
    Ok(Some(data))
}
fn send(out: &mut impl Write, lsp: bool, msg: Value) -> io::Result<()> {
    let s = msg.to_string();
    if lsp {
        write!(out, "Content-Length: {}\r\n\r\n{}", s.len(), s)?
    } else {
        writeln!(out, "{s}")?
    }
    out.flush()
}
pub fn serve(opts: Options, lsp: bool) -> io::Result<()> {
    let mut workspace = Workspace::open(opts)?;
    let (mut input, mut out) = (io::stdin().lock(), io::stdout().lock());
    let mut initialized = false;
    let mut shutdown = false;
    while let Some(raw) = read_message(&mut input, lsp)? {
        let Ok(req) = codel::strict_json::<Value>(&raw) else {
            send(
                &mut out,
                lsp,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            )?;
            continue;
        };
        let method = req["method"].as_str().unwrap_or("");
        let params = &req["params"];
        if lsp && method == "exit" {
            break;
        }
        if req["jsonrpc"] != "2.0"
            || method.is_empty()
            || (initialized && method == "initialize")
            || shutdown
        {
            if let Some(id) = req.get("id") {
                send(
                    &mut out,
                    lsp,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Invalid Request"}}),
                )?;
            }
            continue;
        }
        if !initialized && !matches!(method, "initialize" | "ping") {
            if let Some(id) = req.get("id") {
                send(
                    &mut out,
                    lsp,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"Server not initialized"}}),
                )?;
            }
            continue;
        }
        if lsp
            && matches!(
                method,
                "textDocument/didOpen"
                    | "textDocument/didClose"
                    | "textDocument/didChange"
                    | "textDocument/didSave"
            )
        {
            let doc = &params["textDocument"];
            let uri = doc["uri"].as_str().unwrap_or_default();
            if let Some(path) = workspace.path(uri) {
                let text = doc["text"]
                    .as_str()
                    .or_else(|| params["contentChanges"].as_array()?.last()?["text"].as_str());
                if method == "textDocument/didClose" {
                    workspace.buffers.remove(&path);
                } else if let Some(text) = text {
                    workspace.buffers.insert(path, (uri.into(), text.into()));
                }
                for msg in workspace.diagnostics() {
                    send(&mut out, lsp, msg)?
                }
            }
            continue;
        }
        let Some(id) = req.get("id") else { continue };
        initialized |= method == "initialize";
        shutdown = lsp && method == "shutdown";
        let result = if lsp {
            workspace.lsp(method, params)
        } else {
            workspace.mcp(method, params)
        };
        let msg = match result {
            Some(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            None if lsp
                && matches!(
                    method,
                    "textDocument/definition" | "textDocument/hover" | "textDocument/completion"
                ) =>
            {
                json!({"jsonrpc":"2.0","id":id,"result":null})
            }
            None => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method or tool"}})
            }
        };
        send(&mut out, lsp, msg)?;
    }
    Ok(())
}
