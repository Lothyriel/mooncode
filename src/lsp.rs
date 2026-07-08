use crate::{AppState, error::AppError};
use axum::extract::ws::{CloseFrame, Message, WebSocketUpgrade, close_code};
use axum::{
    extract::{Path, State, ws::WebSocket},
    response::Response,
};
use dashmap::DashMap;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    task::JoinHandle,
};
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct LspSessionManager {
    sessions: Arc<DashMap<String, Arc<LspSession>>>,
    root: PathBuf,
    lua_runtime: String,
    idle_ttl: Duration,
}

struct LspSession {
    id: String,
    workspace: PathBuf,
    active: AtomicBool,
    process: Mutex<Option<Child>>,
    cleanup_task: Mutex<Option<JoinHandle<()>>>,
}

struct LspTransport {
    session: Arc<LspSession>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    server_workspace_uri: String,
}

impl LspSessionManager {
    pub(crate) fn new(root: PathBuf, lua_runtime: String, idle_ttl: Duration) -> Self {
        Self {
            sessions: Arc::new(DashMap::new()),
            root,
            lua_runtime,
            idle_ttl,
        }
    }

    pub(crate) async fn create_session(
        &self,
        source: &str,
        definitions: &str,
    ) -> Result<String, AppError> {
        tokio::fs::create_dir_all(&self.root).await?;

        let id = Uuid::new_v4().simple().to_string();
        let workspace = self.root.join(&id);
        tokio::fs::create_dir_all(&workspace).await?;
        tokio::fs::write(workspace.join("api.d.lua"), definitions).await?;
        tokio::fs::write(workspace.join("main.lua"), source).await?;

        let api_path = workspace.join("api.d.lua").to_string_lossy().into_owned();
        let luarc = serde_json::json!({
            "runtime.version": self.lua_runtime,
            "workspace.checkThirdParty": false,
            "workspace.library": [api_path],
        });

        let luarc = serde_json::to_vec_pretty(&luarc).map_err(|error| {
            AppError::internal(format!("failed to render .luarc.json: {error}"))
        })?;
        tokio::fs::write(workspace.join(".luarc.json"), luarc).await?;

        let session = Arc::new(LspSession {
            id: id.clone(),
            workspace,
            active: AtomicBool::new(false),
            process: Mutex::new(None),
            cleanup_task: Mutex::new(None),
        });

        self.sessions.insert(id.clone(), Arc::clone(&session));
        self.schedule_cleanup(&session).await;

        Ok(id)
    }

    pub(crate) async fn proxy_websocket(
        &self,
        session_id: String,
        mut socket: WebSocket,
    ) -> Result<(), AppError> {
        let transport = match self.open_transport(&session_id).await {
            Ok(transport) => transport,
            Err(error) => {
                let reason = truncate_close_reason(&error.to_string());
                let _ = socket
                    .send(Message::Close(Some(CloseFrame {
                        code: close_code::ERROR,
                        reason: reason.into(),
                    })))
                    .await;
                return Err(error);
            }
        };
        let session = Arc::clone(&transport.session);
        let result = proxy_lsp(
            socket,
            transport.stdin,
            transport.stdout,
            transport.server_workspace_uri,
        )
        .await;
        self.finish_connection(&session).await;

        result.map_err(|error| AppError::internal(format!("LSP proxy failed: {error}")))
    }

    async fn open_transport(&self, session_id: &str) -> Result<LspTransport, AppError> {
        let session = self
            .sessions
            .get(session_id)
            .map(|session| Arc::clone(session.value()))
            .ok_or_else(|| AppError::not_found("LSP session not found"))?;

        if session.active.swap(true, Ordering::SeqCst) {
            return Err(AppError::conflict(
                "LSP session already has an active WebSocket",
            ));
        }

        self.cancel_cleanup(&session).await;

        if let Err(error) = self.kill_process(&session).await {
            session.active.store(false, Ordering::SeqCst);
            return Err(error);
        }

        tracing::info!(
            session_id = %session.id,
            workspace = %session.workspace.display(),
            "starting LuaLS process"
        );

        let spawn_result = Command::new("lua-language-server")
            .current_dir(&session.workspace)
            .arg(format!(
                "--configpath={}",
                session.workspace.join(".luarc.json").display()
            ))
            .arg(format!(
                "--logpath={}",
                session.workspace.join("log").display()
            ))
            .arg(format!(
                "--metapath={}",
                session.workspace.join("meta").display()
            ))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();

        let mut child = match spawn_result {
            Ok(child) => child,
            Err(error) => {
                session.active.store(false, Ordering::SeqCst);
                return Err(AppError::internal(format!(
                    "failed to spawn lua-language-server: {error}"
                )));
            }
        };

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::internal("lua-language-server stdin was not available"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::internal("lua-language-server stdout was not available"))?;

        if let Some(stderr) = child.stderr.take() {
            let session_id = session.id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();

                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::warn!(session_id = %session_id, stderr = %line, "LuaLS stderr");
                }
            });
        }

        *session.process.lock().await = Some(child);

        let server_workspace_uri = file_uri_for_directory(&session.workspace)?;

        Ok(LspTransport {
            session,
            stdin,
            stdout,
            server_workspace_uri,
        })
    }

    async fn finish_connection(&self, session: &Arc<LspSession>) {
        session.active.store(false, Ordering::SeqCst);
        self.schedule_cleanup(session).await;
    }

    async fn cancel_cleanup(&self, session: &Arc<LspSession>) {
        if let Some(task) = session.cleanup_task.lock().await.take() {
            task.abort();
        }
    }

    async fn schedule_cleanup(&self, session: &Arc<LspSession>) {
        self.cancel_cleanup(session).await;

        let manager = self.clone();
        let session_id = session.id.clone();
        let idle_ttl = self.idle_ttl;
        let task = tokio::spawn(async move {
            tokio::time::sleep(idle_ttl).await;

            let should_remove = manager
                .sessions
                .get(&session_id)
                .map(|session| !session.active.load(Ordering::SeqCst))
                .unwrap_or(false);

            if !should_remove {
                return;
            }

            if let Some((_, session)) = manager.sessions.remove(&session_id) {
                manager.cleanup_session(session).await;
            }
        });

        *session.cleanup_task.lock().await = Some(task);
    }

    async fn cleanup_session(&self, session: Arc<LspSession>) {
        if let Err(error) = self.kill_process(&session).await {
            tracing::warn!(%error, session_id = %session.id, "failed to kill LuaLS process");
        }

        if let Err(error) = tokio::fs::remove_dir_all(&session.workspace).await
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, session_id = %session.id, "failed to delete LSP workspace");
        }
    }

    async fn kill_process(&self, session: &Arc<LspSession>) -> Result<(), AppError> {
        let mut process = session.process.lock().await;

        if let Some(mut child) = process.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }

        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateSessionRequest {
    snippet_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateSessionResponse {
    session_id: String,
}

pub(crate) async fn create_session(
    State(state): State<Arc<AppState>>,
    axum::Json(request): axum::Json<CreateSessionRequest>,
) -> Result<axum::Json<CreateSessionResponse>, AppError> {
    let snippet = state.snippets.get(&request.snippet_id)?;
    let definitions = if let Some(definitions_url) = &snippet.definitions_url {
        state.snippets.fetch_definitions(definitions_url).await?
    } else {
        String::new()
    };
    let session_id = state
        .sessions
        .create_session(&snippet.source, &definitions)
        .await?;

    Ok(axum::Json(CreateSessionResponse { session_id }))
}

pub(crate) async fn lsp_websocket(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| async move {
        if let Err(error) = state.sessions.proxy_websocket(session_id, socket).await {
            tracing::warn!(?error, "LSP WebSocket ended with an error");
        }
    })
}

async fn proxy_lsp(
    socket: WebSocket,
    mut stdin: ChildStdin,
    mut stdout: ChildStdout,
    server_workspace_uri: String,
) -> io::Result<()> {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    let client_workspace_uri = "file:///workspace".to_string();

    let client_to_lsp = async {
        while let Some(message) = ws_receiver.next().await {
            let message = message.map_err(to_io_error)?;

            match message {
                Message::Text(text) => {
                    let text = translate_lsp_json(
                        text.as_str(),
                        &client_workspace_uri,
                        &server_workspace_uri,
                    )?;
                    write_lsp_message(&mut stdin, text.as_bytes()).await?
                }
                Message::Binary(bytes) => {
                    let text = std::str::from_utf8(&bytes).map_err(|error| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("client sent non-UTF-8 LSP JSON: {error}"),
                        )
                    })?;
                    let text =
                        translate_lsp_json(text, &client_workspace_uri, &server_workspace_uri)?;
                    write_lsp_message(&mut stdin, text.as_bytes()).await?
                }
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => {}
            }
        }

        let _ = stdin.shutdown().await;
        Ok(())
    };

    let lsp_to_client = async {
        while let Some(body) = read_lsp_message(&mut stdout).await? {
            let text = String::from_utf8(body).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("LSP server sent non-UTF-8 JSON: {error}"),
                )
            })?;
            let text = translate_lsp_json(&text, &server_workspace_uri, &client_workspace_uri)?;

            ws_sender
                .send(Message::Text(text.into()))
                .await
                .map_err(to_io_error)?;
        }

        let _ = ws_sender
            .send(Message::Close(Some(CloseFrame {
                code: close_code::NORMAL,
                reason: "LuaLS stdout closed".into(),
            })))
            .await;

        Ok(())
    };

    tokio::select! {
        result = client_to_lsp => result,
        result = lsp_to_client => result,
    }
}

async fn read_lsp_message<R>(reader: &mut R) -> io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut header = Vec::new();
    let mut byte = [0u8; 1];

    loop {
        let read = reader.read(&mut byte).await?;
        if read == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "LSP header ended unexpectedly",
                ))
            };
        }

        header.push(byte[0]);

        if header.len() > 8 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "LSP header exceeded 8 KiB",
            ));
        }

        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }

    let header = std::str::from_utf8(&header).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("LSP header was not UTF-8: {error}"),
        )
    })?;

    let content_length = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;

            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "LSP message was missing Content-Length",
            )
        })?;

    if content_length > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LSP message body exceeded 16 MiB",
        ));
    }

    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

async fn write_lsp_message<W>(writer: &mut W, body: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    writer.write_all(body).await?;
    writer.flush().await
}

fn to_io_error(error: axum::Error) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, error.to_string())
}

fn file_uri_for_directory(path: &std::path::Path) -> Result<String, AppError> {
    let uri = url::Url::from_directory_path(path).map_err(|_| {
        AppError::internal(format!(
            "failed to convert workspace path to file URI: {}",
            path.display()
        ))
    })?;

    Ok(uri.as_str().trim_end_matches('/').to_string())
}

fn translate_lsp_json(json: &str, from_workspace: &str, to_workspace: &str) -> io::Result<String> {
    let mut value = serde_json::from_str::<serde_json::Value>(json).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid LSP JSON message: {error}"),
        )
    })?;

    translate_json_value(&mut value, from_workspace, to_workspace);
    serde_json::to_string(&value).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("failed to serialize LSP JSON message: {error}"),
        )
    })
}

fn translate_json_value(value: &mut serde_json::Value, from_workspace: &str, to_workspace: &str) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                translate_json_value(item, from_workspace, to_workspace);
            }
        }
        serde_json::Value::Object(fields) => {
            for value in fields.values_mut() {
                translate_json_value(value, from_workspace, to_workspace);
            }
        }
        serde_json::Value::String(value) => {
            if value == from_workspace {
                *value = to_workspace.to_string();
            } else if let Some(suffix) = value.strip_prefix(&format!("{from_workspace}/")) {
                *value = format!("{to_workspace}/{suffix}");
            }
        }
        serde_json::Value::Bool(_) | serde_json::Value::Null | serde_json::Value::Number(_) => {}
    }
}

fn truncate_close_reason(reason: &str) -> String {
    const MAX_REASON_BYTES: usize = 120;

    if reason.len() <= MAX_REASON_BYTES {
        return reason.to_string();
    }

    let truncate_at = reason
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= MAX_REASON_BYTES)
        .last()
        .unwrap_or(0);

    reason[..truncate_at].to_string()
}
