#![forbid(unsafe_code)]

//! The builtin Files connector (SPEC §10.1, ADR-0021): an ordinary MCP server on the official Rust SDK,
//! with no OpenChums runtime code. It reads, lists and stages files from the folders the user granted, and
//! writes new files (`create`, never overwriting) or replaces existing ones (`overwrite`).
//!
//! Configuration arrives in the launch environment: `FOLDERS` is a JSON list of absolute folder paths.
use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ErrorCode, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// The largest text `files.read` returns.
pub const MAX_READ_BYTES: u64 = 1024 * 1024;
/// The largest file `files.stage` returns, and the largest content a write accepts.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// The most entries `files.list` returns.
pub const MAX_LIST_ENTRIES: usize = 1000;

/// A refusal or failure, reported to the caller as an error result. Messages never echo file content.
#[derive(Debug, PartialEq, Eq)]
pub struct FilesError(pub String);

type Outcome = Result<Value, FilesError>;

fn refuse(message: impl Into<String>) -> FilesError {
    FilesError(message.into())
}

/// The connector: the folders the user granted, as configured.
#[derive(Clone, Debug)]
pub struct Files {
    folders: Vec<PathBuf>,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Files {
    pub fn new(folders: Vec<PathBuf>) -> Self {
        Self { folders }
    }

    /// Read `FOLDERS`, a JSON list of absolute paths, from the environment.
    pub fn from_env() -> Result<Self, String> {
        let raw = std::env::var("FOLDERS").map_err(|_| "FOLDERS is not set".to_owned())?;
        let folders: Vec<String> =
            serde_json::from_str(&raw).map_err(|_| "FOLDERS must be a JSON list of paths".to_owned())?;
        Ok(Self::new(folders.into_iter().map(PathBuf::from).collect()))
    }

    /// The granted folders that exist now, with symlinks resolved.
    fn roots(&self) -> Vec<PathBuf> {
        self.folders
            .iter()
            .filter(|f| f.is_absolute())
            .filter_map(|f| fs::canonicalize(f).ok())
            .collect()
    }

    fn inside(&self, canonical: &Path) -> bool {
        self.roots().iter().any(|r| canonical.starts_with(r))
    }

    fn absolute(path: &str) -> Result<PathBuf, FilesError> {
        let p = PathBuf::from(path);
        if !p.is_absolute() {
            return Err(refuse("Paths must be absolute."));
        }
        if p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(refuse("Paths may not contain `.` or `..` parts."));
        }
        Ok(p)
    }

    /// An existing path inside a granted folder, after symlinks are resolved.
    fn existing(&self, path: &str) -> Result<PathBuf, FilesError> {
        let p = Self::absolute(path)?;
        let canonical = fs::canonicalize(&p).map_err(|_| refuse(format!("{path} does not exist.")))?;
        if !self.inside(&canonical) {
            return Err(refuse(format!("{path} is outside the folders you granted.")));
        }
        Ok(canonical)
    }

    /// A path for a new file: its parent exists inside a granted folder.
    fn new_file(&self, path: &str) -> Result<PathBuf, FilesError> {
        let p = Self::absolute(path)?;
        let name = p
            .file_name()
            .ok_or_else(|| refuse(format!("{path} does not name a file.")))?;
        let parent = p
            .parent()
            .and_then(|d| fs::canonicalize(d).ok())
            .ok_or_else(|| refuse(format!("The folder of {path} does not exist.")))?;
        if !self.inside(&parent) {
            return Err(refuse(format!("{path} is outside the folders you granted.")));
        }
        Ok(parent.join(name))
    }

    fn regular_file(path: &Path, shown: &str) -> Result<u64, FilesError> {
        let meta = fs::metadata(path).map_err(|_| refuse(format!("{shown} cannot be read.")))?;
        if !meta.is_file() {
            return Err(refuse(format!("{shown} is not a file.")));
        }
        Ok(meta.len())
    }

    /// `files.list`: the entries of a directory, sorted by name.
    pub fn list(&self, path: &str) -> Outcome {
        let dir = self.existing(path)?;
        let mut entries = vec![];
        for entry in fs::read_dir(&dir).map_err(|_| refuse(format!("{path} is not a readable folder.")))? {
            let Ok(entry) = entry else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            let kind = if meta.is_dir() {
                "directory"
            } else if meta.is_file() {
                "file"
            } else {
                "other"
            };
            entries.push(json!({
                "name": entry.file_name().to_string_lossy(),
                "kind": kind,
                "size": meta.len(),
            }));
        }
        entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let truncated = entries.len() > MAX_LIST_ENTRIES;
        entries.truncate(MAX_LIST_ENTRIES);
        Ok(json!({"path": dir.display().to_string(), "entries": entries, "truncated": truncated}))
    }

    /// `files.read`: a UTF-8 text file of at most 1 MiB.
    pub fn read(&self, path: &str) -> Result<String, FilesError> {
        let file = self.existing(path)?;
        if Self::regular_file(&file, path)? > MAX_READ_BYTES {
            return Err(refuse(format!("{path} is larger than 1 MiB; stage it instead.")));
        }
        let bytes = fs::read(&file).map_err(|_| refuse(format!("{path} cannot be read.")))?;
        String::from_utf8(bytes).map_err(|_| refuse(format!("{path} is not UTF-8 text; stage it instead.")))
    }

    /// `files.stage`: a file of at most 16 MiB with its media type, for an embedded resource.
    pub fn stage(&self, path: &str) -> Result<(PathBuf, &'static str, Vec<u8>), FilesError> {
        let file = self.existing(path)?;
        if Self::regular_file(&file, path)? > MAX_FILE_BYTES {
            return Err(refuse(format!("{path} is larger than 16 MiB.")));
        }
        let bytes = fs::read(&file).map_err(|_| refuse(format!("{path} cannot be read.")))?;
        Ok((file.clone(), media_type(&file), bytes))
    }

    fn temp_beside(target: &Path) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        target.with_file_name(format!(".openchums-{}-{stamp}-{n}.tmp", std::process::id()))
    }

    fn write_temp(target: &Path, bytes: &[u8]) -> Result<PathBuf, FilesError> {
        let temp = Self::temp_beside(target);
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()));
        match written {
            Ok(()) => Ok(temp),
            Err(_) => {
                let _ = fs::remove_file(&temp);
                Err(refuse("The file could not be written."))
            }
        }
    }

    /// `files.create`: write a new file. It never replaces an existing one: the file appears complete and
    /// exclusively (a hard link from a finished temporary file), so the call is reversible by deleting it.
    /// Repeating a create with the same content reports `unchanged`.
    pub fn create(&self, path: &str, bytes: &[u8]) -> Outcome {
        let target = self.new_file(path)?;
        let temp = Self::write_temp(&target, bytes)?;
        let linked = fs::hard_link(&temp, &target);
        let _ = fs::remove_file(&temp);
        match linked {
            Ok(()) => {
                Ok(json!({"status": "created", "path": target.display().to_string(), "bytes": bytes.len()}))
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let same = fs::symlink_metadata(&target).is_ok_and(|m| m.is_file())
                    && fs::read(&target).is_ok_and(|existing| existing == bytes);
                if same {
                    Ok(
                        json!({"status": "unchanged", "path": target.display().to_string(), "bytes": bytes.len()}),
                    )
                } else {
                    Err(refuse(format!(
                        "{path} already exists; nothing was written. Replacing a file is files.overwrite."
                    )))
                }
            }
            Err(_) => Err(refuse(format!("{path} could not be created."))),
        }
    }

    /// `files.overwrite`: replace an existing regular file atomically, keeping its permissions.
    pub fn overwrite(&self, path: &str, bytes: &[u8]) -> Outcome {
        let given = Self::absolute(path)?;
        let is_file = fs::symlink_metadata(&given).map(|m| m.is_file());
        match is_file {
            Err(_) => {
                return Err(refuse(format!(
                    "{path} does not exist; nothing was written. A new file is files.create."
                )));
            }
            Ok(false) => return Err(refuse(format!("{path} is not a regular file."))),
            Ok(true) => {}
        }
        let target = self.existing(path)?;
        let permissions = fs::metadata(&target).map(|m| m.permissions()).ok();
        let temp = Self::write_temp(&target, bytes)?;
        if let Some(p) = permissions {
            let _ = fs::set_permissions(&temp, p);
        }
        if fs::rename(&temp, &target).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(refuse(format!("{path} could not be replaced.")));
        }
        Ok(json!({"status": "overwritten", "path": target.display().to_string(), "bytes": bytes.len()}))
    }
}

/// The media type of a staged file, by extension.
pub fn media_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "csv" => "text/csv",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "application/octet-stream",
    }
}

/// The bytes a write call carries: exactly one of `content` (UTF-8) or `contentBase64`, at most 16 MiB.
pub fn write_content(args: &Map<String, Value>) -> Result<Vec<u8>, FilesError> {
    let bytes = match (args.get("content"), args.get("contentBase64")) {
        (Some(Value::String(text)), None) => text.as_bytes().to_vec(),
        (None, Some(Value::String(b64))) => STANDARD
            .decode(b64)
            .map_err(|_| refuse("contentBase64 is not valid base64."))?,
        _ => {
            return Err(refuse(
                "Give exactly one of content or contentBase64, as a string.",
            ));
        }
    };
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(refuse("The content is larger than 16 MiB."));
    }
    Ok(bytes)
}

fn tool(name: &str, description: &str, writes: bool) -> Tool {
    let mut properties =
        json!({"path": {"type": "string", "description": "An absolute path inside a granted folder."}});
    if writes {
        properties["content"] = json!({"type": "string", "description": "UTF-8 text to write."});
        properties["contentBase64"] = json!({"type": "string", "description": "Bytes to write, base64."});
    }
    serde_json::from_value(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": ["path"]}
    }))
    .expect("tool definition")
}

fn result(text: String, is_error: bool, structured: Option<Value>, extra: Option<Value>) -> CallToolResponse {
    let mut content = vec![json!({"type": "text", "text": text})];
    content.extend(extra);
    let mut v = json!({"content": content, "isError": is_error});
    if let Some(s) = structured {
        v["structuredContent"] = s;
    }
    serde_json::from_value::<CallToolResult>(v)
        .expect("tool result")
        .into()
}

impl ServerHandler for Files {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: vec![
                tool("list", "List a folder inside the granted folders.", false),
                tool("read", "Read a UTF-8 text file of at most 1 MiB.", false),
                tool(
                    "stage",
                    "Return a file of at most 16 MiB to the runtime, which stores it for you.",
                    false,
                ),
                tool(
                    "create",
                    "Write a new file. Never replaces an existing file.",
                    true,
                ),
                tool("overwrite", "Replace an existing file. Cannot be undone.", true),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let outcome = match request.name.as_ref() {
            "list" => self
                .list(&path)
                .map(|v| result(format!("Listed {path}."), false, Some(v), None)),
            "read" => self.read(&path).map(|text| result(text, false, None, None)),
            "stage" => self.stage(&path).map(|(file, mime, bytes)| {
                let resource = json!({"type": "resource", "resource": {
                    "uri": format!("file://{}", file.display()),
                    "mimeType": mime,
                    "blob": STANDARD.encode(&bytes),
                }});
                result(
                    format!("Staged {path} ({mime}, {} bytes).", bytes.len()),
                    false,
                    None,
                    Some(resource),
                )
            }),
            "create" => write_content(&args)
                .and_then(|bytes| self.create(&path, &bytes))
                .map(|v| {
                    result(
                        format!("{} {path}.", v["status"].as_str().unwrap_or_default()),
                        false,
                        Some(v),
                        None,
                    )
                }),
            "overwrite" => write_content(&args)
                .and_then(|bytes| self.overwrite(&path, &bytes))
                .map(|v| result(format!("Overwrote {path}."), false, Some(v), None)),
            other => {
                return Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("unknown tool {other}"),
                    None,
                ));
            }
        };
        Ok(outcome.unwrap_or_else(|FilesError(message)| result(message, true, None, None)))
    }
}

/// Serve MCP over standard input and output until the client closes it.
pub async fn serve_stdio(files: Files) -> Result<(), String> {
    let running = files
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .map_err(|_| "the MCP handshake failed".to_owned())?;
    let _ = running.waiting().await;
    Ok(())
}
