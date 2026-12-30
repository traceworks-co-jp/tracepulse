use crate::alert::AlertBroadcaster;
use crate::config::AppConfig;
use crate::db::models::InterfacePortDelta;
use crate::db::repository::{Repository, counter32_delta};
use crate::device::types::DeviceConfig;
use crate::error::AppError;
use crate::notifications::{NotificationRuntime, NotificationSettingsProvider};
use crate::snmp::topology::{self, NormalizedNeighbor, NormalizedTopologyProtocol};
use crate::snmp::{ReliableWalkStatus, SnmpClient, WalkOptions};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ─── Default web limits ──────────────────────────────────────────────────────
use crate::device::MAX_MONITORED_NODES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebLimits {
    pub max_devices: Option<usize>,
    pub max_discovery_cidrs: Option<usize>,
}

impl WebLimits {
    pub const fn community() -> Self {
        Self {
            max_devices: Some(MAX_MONITORED_NODES),
            max_discovery_cidrs: Some(1),
        }
    }

    /// Remove discovery-range restrictions; the instance node ceiling still applies.
    pub const fn unrestricted() -> Self {
        Self {
            max_devices: None,
            max_discovery_cidrs: None,
        }
    }

    /// Apply the instance ceiling while retaining stricter license limits.
    pub fn effective_max_devices(self) -> usize {
        self.max_devices
            .unwrap_or(MAX_MONITORED_NODES)
            .min(MAX_MONITORED_NODES)
    }
}

// ─── Scan job state ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum ScanState {
    Running,
    Done,
    Error(String),
}

#[derive(Debug, Clone)]
struct ScanJob {
    state: ScanState,
    started_at: Instant,
    total: usize,
    scanned: usize,
    found: Vec<DeviceConfig>,
}

impl ScanJob {
    fn new(total: usize) -> Self {
        Self {
            state: ScanState::Running,
            started_at: Instant::now(),
            total,
            scanned: 0,
            found: Vec::new(),
        }
    }
}

type JobStore = Arc<Mutex<HashMap<String, ScanJob>>>;

pub struct WebExtensionResponse {
    pub status: String,
    pub content_type: String,
    pub body: String,
    pub no_cache: bool,
}

pub struct WebExtensionReply {
    pub response: WebExtensionResponse,
    pub headers: Vec<(String, String)>,
}

pub struct WebExtensionBinaryReply {
    pub status: String,
    pub content_type: String,
    pub body: Vec<u8>,
    pub no_cache: bool,
    pub headers: Vec<(String, String)>,
}

pub trait WebExtensionProvider: Send + Sync {
    fn handle_request(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: &str,
    ) -> Option<WebExtensionResponse>;

    fn handle_request_with_headers(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: &str,
        _headers: &HashMap<String, String>,
    ) -> Option<WebExtensionReply> {
        self.handle_request(method, path, query, body)
            .map(|response| WebExtensionReply {
                response,
                headers: Vec::new(),
            })
    }

    fn authorize_request(
        &self,
        _method: &str,
        _path: &str,
        _headers: &HashMap<String, String>,
        _body: &str,
    ) -> Result<(), WebExtensionResponse> {
        Ok(())
    }

    fn handle_binary_request(
        &self,
        _method: &str,
        _path: &str,
        _query: &str,
        _body: &str,
        _headers: &HashMap<String, String>,
    ) -> Option<WebExtensionBinaryReply> {
        None
    }

    fn handle_binary_request_with_config(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: &str,
        headers: &HashMap<String, String>,
        _config: &Arc<Mutex<AppConfig>>,
    ) -> Option<WebExtensionBinaryReply> {
        self.handle_binary_request(method, path, query, body, headers)
    }

    fn redact_secrets(&self, _headers: &HashMap<String, String>) -> bool {
        false
    }

    fn passive_only(&self, _headers: &HashMap<String, String>) -> bool {
        false
    }

    fn record_mutation(
        &self,
        _method: &str,
        _path: &str,
        _headers: &HashMap<String, String>,
        _body: &str,
        _result: &str,
    ) {
    }

    /// Additional dashboard panels. The `.dashboard-device-management` container
    /// keeps the shared filters, toolbar and device table together for extensions.
    fn dashboard_html(&self) -> Option<String> {
        None
    }

    fn dashboard_unacknowledged_alerts(&self) -> Result<Option<usize>, String> {
        Ok(None)
    }

    fn alerts_styles(&self) -> String {
        String::new()
    }

    fn send_device_recovery(&self) -> Result<bool, String> {
        Ok(true)
    }

    fn dashboard_styles(&self) -> String {
        String::new()
    }

    fn dashboard_scripts(&self) -> String {
        String::new()
    }

    fn navigation_html(&self) -> String {
        String::new()
    }

    fn saved_topology_path(&self) -> Option<&str> {
        None
    }

    fn settings_navigation_html(&self) -> String {
        String::new()
    }

    fn account_menu_html(&self) -> String {
        String::new()
    }

    fn settings_html(&self) -> String {
        String::new()
    }

    fn settings_maintenance_html(&self) -> String {
        String::new()
    }

    fn operator_settings_html(&self) -> String {
        String::new()
    }

    fn show_core_settings(&self, _headers: &HashMap<String, String>) -> bool {
        true
    }

    fn settings_scripts(&self) -> String {
        String::new()
    }

    fn device_diagnostics_buttons(&self) -> String {
        String::new()
    }

    fn device_diagnostics_scripts(&self) -> String {
        String::new()
    }

    fn handle_websocket_upgrade(
        &self,
        _path: &str,
        _headers: &HashMap<String, String>,
        _stream: TcpStream,
    ) -> Result<(), String> {
        Err("websocket endpoint is not available".to_string())
    }

    fn observe_interface_sample(
        &self,
        _device: &DeviceConfig,
        _sample: &crate::db::models::InterfaceSample,
        _history: &[crate::db::models::InterfaceSample],
        _alerts: &AlertBroadcaster,
    ) {
    }

    fn automatic_alert_ports(
        &self,
        _repository: &Repository,
    ) -> Result<Option<Vec<(i64, i32)>>, String> {
        Ok(None)
    }
}

pub struct WebServer {
    pub host: String,
    pub port: u16,
    config: Arc<Mutex<AppConfig>>,
    config_path: std::path::PathBuf,
    repository: Arc<Mutex<Repository>>,
    jobs: JobStore,
    limits: WebLimits,
    alerts: AlertBroadcaster,
    web_extension: Option<Arc<dyn WebExtensionProvider>>,
    flow_repository: Option<Arc<dyn crate::flow::FlowRepository>>,
}

impl WebServer {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        config: AppConfig,
        repository: Repository,
    ) -> Self {
        Self::with_limits_and_broadcaster(
            host,
            port,
            config,
            repository,
            WebLimits::community(),
            AlertBroadcaster::new(),
        )
    }

    pub fn with_limits(
        host: impl Into<String>,
        port: u16,
        config: AppConfig,
        repository: Repository,
        limits: WebLimits,
    ) -> Self {
        Self::with_limits_and_broadcaster(
            host,
            port,
            config,
            repository,
            limits,
            AlertBroadcaster::new(),
        )
    }

    pub fn with_limits_and_broadcaster(
        host: impl Into<String>,
        port: u16,
        config: AppConfig,
        repository: Repository,
        limits: WebLimits,
        alerts: AlertBroadcaster,
    ) -> Self {
        let config_path = crate::config_path();
        Self {
            host: host.into(),
            port,
            config: Arc::new(Mutex::new(config)),
            config_path,
            repository: Arc::new(Mutex::new(repository)),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            limits,
            alerts,
            web_extension: None,
            flow_repository: None,
        }
    }

    pub fn with_flow_repository(
        mut self,
        repository: Arc<dyn crate::flow::FlowRepository>,
    ) -> Self {
        self.flow_repository = Some(repository);
        self
    }

    pub fn with_config_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.config_path = path.into();
        self
    }

    pub fn with_web_extension(mut self, provider: Arc<dyn WebExtensionProvider>) -> Self {
        self.web_extension = Some(provider);
        self
    }

    pub fn start(&self) -> Result<(), AppError> {
        self.start_with_shutdown(Arc::new(std::sync::atomic::AtomicBool::new(false)))
    }

    pub fn start_with_shutdown(
        &self,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(), AppError> {
        self.start_inner(shutdown, None)
    }

    pub fn start_as_service(
        &self,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        on_ready: crate::ServiceReady,
    ) -> Result<(), AppError> {
        self.start_inner(shutdown, Some(on_ready))
    }

    fn start_inner(
        &self,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        on_ready: Option<crate::ServiceReady>,
    ) -> Result<(), AppError> {
        let addr = format!("{}:{}", self.host, self.port);
        let listener = TcpListener::bind(&addr).map_err(|err| AppError::Io(err.to_string()))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| AppError::Io(err.to_string()))?;

        let community_notifications = if self.web_extension.is_none() {
            let database_path = self
                .repository
                .lock()
                .map_err(|error| AppError::Validation(error.to_string()))?
                .database_path()
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    AppError::Validation("notifications require a persistent database".into())
                })?;
            Some(Arc::new(CommunityNotificationContext {
                runtime: NotificationRuntime::start(
                    self.config_path.clone(),
                    database_path,
                    self.alerts.clone(),
                    shutdown.clone(),
                )?,
                authority: addr.clone(),
            }))
        } else {
            None
        };

        println!("Web dashboard started on http://{}/", addr);
        if on_ready.is_none() {
            open_browser(&format!("http://{}/", addr));
        }

        // バックグラウンドポーリングスレッドを起動
        {
            let repo = Arc::clone(&self.repository);
            let cfg = Arc::clone(&self.config);
            let alerts = self.alerts.clone();
            let extension = self.web_extension.clone();
            std::thread::spawn(move || {
                run_polling_loop_with_observer(cfg, repo, alerts, extension, None, true);
            });
        }
        // バックグラウンド履歴クリーンアップスレッドを起動
        let _cleanup_handle = crate::cleanup::scheduler::CleanupScheduler::spawn_background(
            Arc::clone(&self.config),
            Arc::clone(&self.repository),
            Arc::clone(&shutdown),
        );
        let flow_config = self
            .config
            .lock()
            .map(|config| crate::flow::FlowCollectorConfig::from_app_config(&config))
            .unwrap_or_default();
        if let Some(flow_repository) = &self.flow_repository {
            crate::flow::FlowCollector::start_with_repository(
                Arc::clone(flow_repository),
                flow_config,
            );
        } else {
            crate::flow::FlowCollector::start(Arc::clone(&self.repository), flow_config);
        }

        if let Some(on_ready) = on_ready {
            on_ready()?;
        }

        while !shutdown.load(std::sync::atomic::Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _peer)) => {
                    if let Err(error) = stream.set_nonblocking(false) {
                        eprintln!("failed to configure client socket: {error}");
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(10)));
                    let repo = Arc::clone(&self.repository);
                    let jobs = Arc::clone(&self.jobs);
                    let cfg = Arc::clone(&self.config);
                    let cfg_path = self.config_path.clone();
                    let limits = self.limits;
                    let web_extension = self.web_extension.clone();
                    let community_notifications = community_notifications.clone();
                    let authority = Some(addr.clone());
                    std::thread::spawn(move || {
                        let _ = handle_connection(
                            stream,
                            ConnectionContext {
                                repo,
                                jobs,
                                cfg,
                                cfg_path,
                                limits,
                                web_extension,
                                community_notifications,
                                authority,
                            },
                        );
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) if shutdown.load(std::sync::atomic::Ordering::Acquire) => {
                    break;
                }
                Err(err) => {
                    eprintln!("accept failed: {err}");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }

        Ok(())
    }
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let result = Command::new("cmd").args(["/C", "start", "", url]).spawn();

    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(url).spawn();

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let result = Command::new("xdg-open").arg(url).spawn();

    if let Err(err) = result {
        eprintln!("failed to open browser: {err}");
    }
}

// ─── HTTP helpers ────────────────────────────────────────────────────────────

struct Request {
    method: String,
    path: String,
    body: String,
    headers: HashMap<String, String>,
}

fn parse_request(stream: &TcpStream) -> Result<Request, AppError> {
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let header = header.trim();
        if header.is_empty() {
            break;
        }
        if let Some(val) = header.to_lowercase().strip_prefix("content-length:") {
            content_length = val.trim().parse().unwrap_or(0);
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    if content_length > 64 * 1024 {
        return Err(AppError::Io("request body exceeds 64 KiB".to_string()));
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    Ok(Request {
        method,
        path,
        body: String::from_utf8_lossy(&body).into_owned(),
        headers,
    })
}

fn respond(
    mut stream: TcpStream,
    status: &str,
    content_type: &str,
    body: String,
) -> Result<(), AppError> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn respond_app_js(mut stream: TcpStream, body: &str) -> Result<(), AppError> {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-cache, must-revalidate\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn respond_json(stream: TcpStream, status: &str, body: String) -> Result<(), AppError> {
    respond(stream, status, "application/json; charset=utf-8", body)
}

fn strip_community(body: String) -> String {
    fn visit(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                fields.remove("community");
                fields.remove("default_community");
                for child in fields.values_mut() {
                    visit(child);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    visit(child);
                }
            }
            _ => {}
        }
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return body;
    };
    visit(&mut value);
    value.to_string()
}

fn respond_mutation(
    stream: TcpStream,
    extension: Option<&dyn WebExtensionProvider>,
    request: &Request,
    status: &str,
    body: String,
) -> Result<(), AppError> {
    if let Some(extension) = extension {
        extension.record_mutation(
            &request.method,
            request.path.split('?').next().unwrap_or(&request.path),
            &request.headers,
            &request.body,
            &body,
        );
    }
    respond_json(stream, status, body)
}

fn respond_html(stream: TcpStream, body: String) -> Result<(), AppError> {
    respond(stream, "200 OK", "text/html; charset=utf-8", body)
}

fn respond_js(stream: TcpStream, body: &str) -> Result<(), AppError> {
    respond_app_js(stream, body)
}

fn respond_static_asset(
    mut stream: TcpStream,
    content_type: &str,
    body: &[u8],
) -> Result<(), AppError> {
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-cache, must-revalidate\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

fn respond_extension(stream: TcpStream, response: WebExtensionResponse) -> Result<(), AppError> {
    respond_extension_reply(
        stream,
        WebExtensionReply {
            response,
            headers: Vec::new(),
        },
    )
}

fn respond_extension_reply(
    mut stream: TcpStream,
    reply: WebExtensionReply,
) -> Result<(), AppError> {
    let WebExtensionReply { response, headers } = reply;
    let cache_control = if response.no_cache {
        "Cache-Control: no-store"
    } else {
        "Cache-Control: public, max-age=86400"
    };
    let extra_headers = headers
        .into_iter()
        .filter(|(name, value)| !name.contains(['\r', '\n', ':']) && !value.contains(['\r', '\n']))
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let wire = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}\r\n{}X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{}",
        response.status,
        response.content_type,
        response.body.len(),
        cache_control,
        extra_headers,
        response.body
    );
    stream.write_all(wire.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn respond_extension_binary(
    mut stream: TcpStream,
    reply: WebExtensionBinaryReply,
) -> Result<(), AppError> {
    let cache_control = if reply.no_cache {
        "Cache-Control: no-store"
    } else {
        "Cache-Control: public, max-age=86400"
    };
    let extra_headers = reply
        .headers
        .into_iter()
        .filter(|(name, value)| !name.contains(['\r', '\n', ':']) && !value.contains(['\r', '\n']))
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let headers = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}\r\n{}X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.content_type,
        reply.body.len(),
        cache_control,
        extra_headers,
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(&reply.body)?;
    stream.flush()?;
    Ok(())
}

// ─── Router ──────────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
struct CommunityNotificationContext {
    runtime: Arc<NotificationRuntime>,
    authority: String,
}

impl CommunityNotificationContext {
    fn authorized(&self, method: &str, headers: &HashMap<String, String>) -> bool {
        let Some(host) = headers.get("host") else {
            return false;
        };
        let localhost = self
            .authority
            .strip_prefix("127.0.0.1:")
            .map(|port| format!("localhost:{port}"));
        if host != &self.authority && localhost.as_ref() != Some(host) {
            return false;
        }
        matches!(method, "GET" | "HEAD")
            || headers
                .get("origin")
                .is_some_and(|origin| origin == &format!("http://{host}"))
    }
}

fn host_matches_authority(host: &str, authority: &str) -> bool {
    if authority.starts_with("0.0.0.0:") || authority.starts_with("[::]:") {
        return !host.is_empty() && !host.contains(['/', '\\', ' ', '\t']);
    }
    if host == authority {
        return true;
    }
    if let Some(port) = authority.strip_prefix("127.0.0.1:") {
        return host == format!("localhost:{port}") || host == format!("[::1]:{port}");
    }
    false
}

fn origin_matches_host(origin: &str, host: &str) -> bool {
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn community_request_allowed(
    headers: &HashMap<String, String>,
    authority: Option<&str>,
    require_origin: bool,
) -> bool {
    let Some(host) = headers.get("host") else {
        return false;
    };
    if let Some(authority) = authority
        && !host_matches_authority(host, authority)
    {
        return false;
    }
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site.eq_ignore_ascii_case("cross-site"))
    {
        return false;
    }
    match headers.get("origin") {
        Some(origin) => origin_matches_host(origin, host),
        None => !require_origin,
    }
}

fn is_common_alert_path(path: &str) -> bool {
    matches!(
        path,
        "/api/notifications" | "/api/notifications/test" | "/api/maintenance"
    ) || (path.starts_with("/api/devices/") && path.ends_with("/alert"))
}

fn common_notification_response(
    runtime: &NotificationRuntime,
    method: &str,
    path: &str,
    body: &str,
) -> Option<(&'static str, String)> {
    let reply = |status, value: serde_json::Value| Some((status, value.to_string()));
    let now = chrono::Utc::now().timestamp();
    let result = match (method, path) {
        ("GET", "/api/notifications") => {
            let document = runtime.settings.load_json();
            match serde_json::from_str::<serde_json::Value>(&document) {
                Ok(value) if value.get("error").is_some() => Err(value["error"]
                    .as_str()
                    .unwrap_or("notification settings unavailable")
                    .to_string()),
                Ok(_) => Ok(document),
                Err(error) => Err(error.to_string()),
            }
        }
        ("POST", "/api/notifications") => match runtime.settings.save_json(body) {
            Ok(()) => Ok(serde_json::json!({"ok":true}).to_string()),
            Err(error) => {
                tracing::error!(%error, "Notification settings could not be saved");
                return reply("400 Bad Request", serde_json::json!({"error":error}));
            }
        },
        ("POST", "/api/notifications/test") => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct TestChannel {
                channel: String,
            }
            let request = match serde_json::from_str::<TestChannel>(body) {
                Ok(request) => request,
                Err(error) => {
                    return reply(
                        "400 Bad Request",
                        serde_json::json!({"error":error.to_string()}),
                    );
                }
            };
            runtime
                .settings
                .send_test(&request.channel)
                .map(|message| serde_json::json!({"ok":true,"message":message}).to_string())
        }
        ("GET", "/api/maintenance") => runtime
            .maintenance
            .maintenance_status(now)
            .and_then(|status| serde_json::to_string(&status).map_err(|error| error.to_string())),
        ("POST", "/api/maintenance") => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Change {
                device_id: Option<i64>,
                enabled: bool,
                duration: Option<i64>,
                #[serde(default)]
                reason: String,
            }
            let change = match serde_json::from_str::<Change>(body) {
                Ok(change) => change,
                Err(error) => {
                    return reply(
                        "400 Bad Request",
                        serde_json::json!({"error":error.to_string()}),
                    );
                }
            };
            match runtime.maintenance.set_maintenance(
                change.device_id,
                change.enabled,
                change.duration,
                &change.reason,
                "local",
                now,
            ) {
                Ok(_) => runtime
                    .maintenance
                    .maintenance_status(now)
                    .and_then(|status| {
                        serde_json::to_string(&status).map_err(|error| error.to_string())
                    }),
                Err(error) if error == "device not found" => {
                    return reply("404 Not Found", serde_json::json!({"error":error}));
                }
                Err(error) if error.starts_with("invalid maintenance") => {
                    return reply("400 Bad Request", serde_json::json!({"error":error}));
                }
                Err(error) => Err(error),
            }
        }
        (_, "/api/notifications" | "/api/notifications/test" | "/api/maintenance") => {
            return reply(
                "405 Method Not Allowed",
                serde_json::json!({"error":"method not allowed"}),
            );
        }
        _ => return None,
    };
    Some(match result {
        Ok(body) => ("200 OK", body),
        Err(error) => {
            tracing::error!(path, %error, "Common notification request failed");
            (
                "503 Service Unavailable",
                serde_json::json!({"error":error}).to_string(),
            )
        }
    })
}

struct ConnectionContext {
    repo: Arc<Mutex<Repository>>,
    jobs: JobStore,
    cfg: Arc<Mutex<AppConfig>>,
    cfg_path: std::path::PathBuf,
    limits: WebLimits,
    web_extension: Option<Arc<dyn WebExtensionProvider>>,
    community_notifications: Option<Arc<CommunityNotificationContext>>,
    authority: Option<String>,
}

fn handle_connection(stream: TcpStream, context: ConnectionContext) -> Result<(), AppError> {
    let ConnectionContext {
        repo,
        jobs,
        cfg,
        cfg_path,
        limits,
        web_extension,
        community_notifications,
        authority,
    } = context;
    let req = parse_request(&stream)?;
    let clean_path = req.path.split('?').next().unwrap_or(&req.path);
    let query = req
        .path
        .split_once('?')
        .map(|(_, value)| value)
        .unwrap_or("");
    let redact = web_extension
        .as_deref()
        .is_some_and(|extension| extension.redact_secrets(&req.headers));
    let passive = web_extension
        .as_deref()
        .is_some_and(|extension| extension.passive_only(&req.headers));

    if let Some(extension) = web_extension.as_deref()
        && let Err(response) =
            extension.authorize_request(&req.method, clean_path, &req.headers, &req.body)
    {
        return respond_extension(stream, response);
    }

    if web_extension.is_none() && is_common_alert_path(clean_path) {
        let Some(context) = community_notifications.as_deref() else {
            return respond_json(
                stream,
                "503 Service Unavailable",
                serde_json::json!({"error":"notification service unavailable"}).to_string(),
            );
        };
        if !context.authorized(&req.method, &req.headers) {
            return respond_json(
                stream,
                "403 Forbidden",
                serde_json::json!({"error":"invalid notification request origin or host"})
                    .to_string(),
            );
        }
        if let Some((status, body)) =
            common_notification_response(&context.runtime, &req.method, clean_path, &req.body)
        {
            return respond_json(stream, status, body);
        }
    }

    if web_extension.is_none()
        && matches!(req.method.as_str(), "POST" | "PUT" | "DELETE")
        && !community_request_allowed(&req.headers, authority.as_deref(), false)
    {
        return respond_json(
            stream,
            "403 Forbidden",
            serde_json::json!({"error":"invalid request origin or host"}).to_string(),
        );
    }

    if web_extension.is_none()
        && (clean_path == "/api/alerts" || clean_path.starts_with("/api/alerts/"))
        && req.method == "POST"
        && !community_request_allowed(&req.headers, authority.as_deref(), true)
    {
        return respond_json(
            stream,
            "403 Forbidden",
            serde_json::json!({"error":"invalid alert request origin or host"}).to_string(),
        );
    }

    if req.method == "GET"
        && req
            .headers
            .get("upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        if let Some(extension) = web_extension.as_deref() {
            return extension
                .handle_websocket_upgrade(clean_path, &req.headers, stream)
                .map_err(AppError::Io);
        }
        if clean_path == "/ws/diagnostics" {
            if !community_request_allowed(&req.headers, authority.as_deref(), false) {
                return respond_json(
                    stream,
                    "403 Forbidden",
                    serde_json::json!({"error":"invalid websocket origin or host"}).to_string(),
                );
            }
            let key = req
                .headers
                .get("sec-websocket-key")
                .ok_or_else(|| AppError::Io("Sec-WebSocket-Key is required".to_string()))?;
            let connection =
                crate::diagnostics::Connection::accept(stream, key).map_err(AppError::Io)?;
            return crate::diagnostics::handle(connection).map_err(|error| {
                eprintln!("diagnostic websocket failed: {error}");
                AppError::Io(error)
            });
        }
    }

    if let Some(extension) = web_extension.as_deref()
        && let Some(response) = extension.handle_binary_request_with_config(
            &req.method,
            clean_path,
            query,
            &req.body,
            &req.headers,
            &cfg,
        )
    {
        return respond_extension_binary(stream, response);
    }

    if let Some(extension) = web_extension.as_deref()
        && let Some(response) = extension.handle_request_with_headers(
            &req.method,
            clean_path,
            query,
            &req.body,
            &req.headers,
        )
    {
        return respond_extension_reply(stream, response);
    }

    if req.method == "GET" && clean_path == "/static/brand/tracepulse-logo.svg" {
        return respond_static_asset(stream, "image/svg+xml", TRACEPULSE_LOGO_SVG.as_bytes());
    }
    if req.method == "GET" && clean_path == "/static/brand/tracepulse-logo-light.svg" {
        return respond_static_asset(
            stream,
            "image/svg+xml",
            TRACEPULSE_LOGO_LIGHT_SVG.as_bytes(),
        );
    }
    if req.method == "GET" && clean_path == "/favicon.svg" {
        return respond_static_asset(stream, "image/svg+xml", FAVICON_SVG.as_bytes());
    }
    if req.method == "GET" && clean_path == "/favicon.ico" {
        return respond_static_asset(stream, "image/x-icon", FAVICON_ICO);
    }
    if req.method == "GET" && clean_path == "/favicon-dark.ico" {
        return respond_static_asset(stream, "image/x-icon", FAVICON_DARK_ICO);
    }
    if req.method == "GET" && clean_path == "/apple-touch-icon.png" {
        return respond_static_asset(stream, "image/png", APPLE_TOUCH_ICON_PNG);
    }

    if req.method == "GET" && clean_path == "/static/js/device-detail.js" {
        return respond_js(stream, DEVICE_DETAIL_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/dashboard.js" {
        return respond_js(stream, DASHBOARD_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/alerts.js" {
        return respond_js(stream, ALERTS_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/settings.js" {
        return respond_js(stream, SETTINGS_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/notifications.js" {
        return respond_js(stream, NOTIFICATIONS_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/maintenance.js" {
        return respond_js(stream, MAINTENANCE_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/diagnostics.js" {
        return respond_js(stream, DIAGNOSTICS_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/snmp-definitions.js" {
        return respond_js(stream, SNMP_DEFINITIONS_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/discovery.js" {
        return respond_js(stream, DISCOVERY_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/topology.js" {
        return respond_js(stream, TOPOLOGY_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/theme.js" {
        return respond_js(stream, THEME_BUNDLE_JS);
    }
    if req.method == "GET" && clean_path == "/static/js/i18n.js" {
        return respond_js(stream, I18N_BUNDLE_JS);
    }

    // Route: GET /api/discovery/scan/<job_id>
    if req.method == "GET" && req.path.starts_with("/api/discovery/scan/") {
        let job_id = req
            .path
            .trim_start_matches("/api/discovery/scan/")
            .to_string();
        let body = api_scan_status(&job_id, &jobs);
        let body = if redact { strip_community(body) } else { body };
        return respond_json(stream, "200 OK", body);
    }

    if clean_path == "/api/alerts" && req.method == "GET" {
        let (status, body) = api_alert_history(query, &repo);
        return respond_json(stream, status, body);
    }
    if clean_path == "/api/alerts/ack-all" && req.method == "POST" {
        let (status, body) = api_acknowledge_all_alerts(&req.body, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }
    if clean_path == "/api/alerts/clear" && req.method == "POST" {
        let (status, body) = api_clear_alert_history(&req.body, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }
    if let Some(id) = clean_path
        .strip_prefix("/api/alerts/")
        .and_then(|path| path.strip_suffix("/ack"))
        && !id.is_empty()
        && !id.contains('/')
        && req.method == "POST"
    {
        let (status, body) = api_acknowledge_alert(id, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }
    if clean_path == "/api/alerts" || clean_path.starts_with("/api/alerts/") {
        return respond_json(
            stream,
            "405 Method Not Allowed",
            serde_json::json!({"error":"method not allowed"}).to_string(),
        );
    }

    // Route: GET /api/device/<ip>  (IP に . を含むためパスマッチで処理)
    if req.method == "GET"
        && clean_path.starts_with("/api/device/")
        && clean_path.ends_with("/snmp-credentials")
    {
        let ip = url_decode(
            clean_path
                .trim_start_matches("/api/device/")
                .trim_end_matches("/snmp-credentials"),
        );
        let (status, body) = api_get_device_snmp_credentials(&ip, &repo);
        return respond_json(stream, status, body);
    }
    if req.method == "GET"
        && clean_path.starts_with("/api/device/")
        && clean_path.ends_with("/history")
    {
        let ip = url_decode(
            clean_path
                .trim_start_matches("/api/device/")
                .trim_end_matches("/history"),
        );
        let (status, body) = api_device_history(&ip, &req.path, &repo);
        return respond_json(stream, status, body);
    }
    if req.method == "GET" && req.path.starts_with("/api/device/") {
        let ip = url_decode(clean_path.trim_start_matches("/api/device/"));
        let body = api_device_detail(&ip, &repo, &cfg, !passive);
        let body = if redact { strip_community(body) } else { body };
        return respond_json(stream, "200 OK", body);
    }

    if req.method == "GET" && req.path.starts_with("/api/flow/analytics") {
        let (window_seconds, limit) = flow_analytics_options(&req.path);
        let body = api_flow_analytics(&repo, window_seconds, limit);
        return respond_json(stream, "200 OK", body);
    }
    if req.method == "GET" && req.path == "/api/system/metrics" {
        return respond_json(stream, "200 OK", api_system_metrics());
    }

    if req.method == "DELETE" && req.path.starts_with("/api/device/") {
        let ip = url_decode(clean_path.trim_start_matches("/api/device/"));
        let (status, body) = api_delete_device(&ip, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, &status, body);
    }

    if req.method == "POST"
        && clean_path.starts_with("/api/device/")
        && clean_path.ends_with("/metadata")
    {
        let ip = url_decode(
            clean_path
                .trim_start_matches("/api/device/")
                .trim_end_matches("/metadata"),
        );
        let (status, body) = api_device_metadata(&ip, &req.body, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }
    if req.method == "POST"
        && matches!(
            clean_path,
            "/api/devices/bulk-rename" | "/api/devices/bulk-rename/preview"
        )
    {
        let (status, body) = api_bulk_rename(&req.body, &repo, clean_path.ends_with("/preview"));
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }

    if req.method == "PUT"
        && clean_path.starts_with("/api/devices/")
        && clean_path.ends_with("/alert")
    {
        let (status, body) = api_interface_alert(clean_path, &req.body, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }

    if req.method == "POST" && clean_path == "/api/devices/bulk-action" {
        let (status, body) = api_bulk_action(&req.body, &repo);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }

    if req.method == "POST" && clean_path == "/api/devices/snmp-credentials" {
        let (status, body) = api_device_snmp_credentials(&req.body, &repo, &cfg);
        return respond_mutation(stream, web_extension.as_deref(), &req, status, body);
    }

    // Route: GET /device/<ip>
    if req.method == "GET" && req.path.starts_with("/device/") {
        let ip = url_decode(clean_path.trim_start_matches("/device/"));
        return respond_html(
            stream,
            page_device_detail(&ip, &repo, web_extension.as_deref()),
        );
    }

    if req.method == "GET" && req.path.starts_with("/diagnostics") {
        return respond_html(
            stream,
            page_diagnostics(&req.path, &cfg, web_extension.as_deref()),
        );
    }

    if req.method == "GET" && clean_path == "/settings/snmp" {
        return respond_html(stream, page_snmp_definitions(web_extension.as_deref()));
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/dashboard") => respond_html(
            stream,
            page_dashboard(&repo, &cfg, web_extension.as_deref(), redact),
        ),
        ("GET", "/discovery") => respond_html(
            stream,
            page_discovery(&repo, limits, web_extension.as_deref()),
        ),
        ("GET", "/diagnostics") => respond_html(
            stream,
            page_diagnostics("/diagnostics", &cfg, web_extension.as_deref()),
        ),
        ("GET", "/settings") => respond_html(
            stream,
            page_settings(
                &cfg,
                web_extension.as_deref(),
                web_extension
                    .as_deref()
                    .is_none_or(|extension| extension.show_core_settings(&req.headers)),
            ),
        ),
        ("GET", "/settings/snmp") => {
            respond_html(stream, page_snmp_definitions(web_extension.as_deref()))
        }
        ("GET", "/alerts") => respond_html(stream, page_alerts(web_extension.as_deref())),
        ("GET", "/api/summary") => respond_json(stream, "200 OK", api_summary(&repo)),
        ("GET", "/api/devices") => respond_json(
            stream,
            "200 OK",
            if redact {
                strip_community(api_devices(&repo, &cfg))
            } else {
                api_devices(&repo, &cfg)
            },
        ),
        ("GET", "/api/settings") => respond_json(stream, "200 OK", api_get_settings(&cfg)),
        ("POST", "/diagnostics") => respond_html(
            stream,
            page_diagnostics_from_params(parse_form(&req.body), &cfg, web_extension.as_deref(), true),
        ),
        ("GET", "/api/alert-thresholds") => {
            respond_json(stream, "200 OK", api_alert_thresholds(&cfg))
        }
        ("POST", "/api/alert-thresholds") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            api_post_alert_thresholds(&req.body, &cfg, &cfg_path),
        ),
        ("POST", "/api/settings") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            api_post_settings(&req.body, &cfg, &cfg_path),
        ),
        ("GET", "/api/snmp/definitions") => {
            let result = crate::snmp::management::runtime().read()
                .map_err(|_| AppError::Validation("template state lock poisoned".into()))
                .and_then(|state| state.view());
            respond_json(stream, "200 OK", definitions_response(result))
        }
        ("POST", "/api/snmp/definitions") => respond_mutation(
            stream, web_extension.as_deref(), &req, "200 OK",
            definitions_response(
                serde_json::from_str::<crate::snmp::management::SaveDefinitions>(&req.body)
                    .map_err(|error| AppError::Validation(error.to_string()))
                    .and_then(|request| repo.lock()
                        .map_err(|_| AppError::Database("repository lock poisoned".into()))?
                        .save_snmp_definitions(request))
            ),
        ),
        ("POST", "/api/snmp/definitions/convert") => respond_mutation(
            stream, web_extension.as_deref(), &req, "200 OK",
            api_convert_definition(&req.body),
        ),
        ("POST", "/api/snmp/definitions/preview") => respond_mutation(
            stream, web_extension.as_deref(), &req, "200 OK",
            definitions_response(
                serde_json::from_str::<crate::snmp::management::PreviewDefinitions>(&req.body)
                    .map_err(|error| AppError::Validation(error.to_string()))
                    .and_then(|request| crate::snmp::management::runtime().read()
                        .map_err(|_| AppError::Validation("template state lock poisoned".into()))?
                        .preview(request))
            ),
        ),
        ("POST", "/api/snmp/probe-sysobjectid") => {
            let (status, body) = api_probe_sysobjectid(&req.body, &repo, &cfg);
            respond_mutation(stream, web_extension.as_deref(), &req, status, body)
        }
        ("POST", "/api/diagnostics/oids") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            r#"{"error":"Use /api/snmp/definitions with a generation number; legacy OID settings have moved to SQLite."}"#.into(),
        ),
        ("POST", "/api/discovery/scan") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            api_scan_start(&req.body, jobs, limits),
        ),
        ("POST", "/api/discovery/topology") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            api_discovery_topology(&req.body, &cfg, &repo, limits),
        ),
        ("POST", "/api/discovery/register") => respond_mutation(
            stream,
            web_extension.as_deref(),
            &req,
            "200 OK",
            api_register(&req.body, &repo, limits),
        ),
        _ => respond_json(
            stream,
            "404 Not Found",
            r#"{"error":"not found"}"#.to_string(),
        ),
    }
}

// ─── API handlers ─────────────────────────────────────────────────────────────

fn api_summary(repo: &Arc<Mutex<Repository>>) -> String {
    let Ok(repo) = repo.lock() else {
        return r#"{"error":"repository lock failed"}"#.to_string();
    };
    let devices = match repo.list_devices() {
        Ok(devices) => devices,
        Err(error) => {
            tracing::error!(%error, "Device credentials could not be read");
            return serde_json::json!({"error":"Device credentials could not be read; check the master key and database"}).to_string();
        }
    };
    let healthy = devices.iter().filter(|d| d.status == "online").count();
    let offline = devices.iter().filter(|d| d.status == "offline").count();
    let warning = devices.iter().filter(|d| d.status == "warning").count();
    let critical = devices.iter().filter(|d| d.status == "critical").count();
    format!(
        r#"{{"healthy":{healthy},"warning":{warning},"critical":{critical},"offline":{offline},"total":{}}}"#,
        devices.len()
    )
}

fn api_system_metrics() -> String {
    let (received, parsed, dropped, latency) = crate::flow::metrics();
    let latency = latency.map_or_else(|| "null".to_string(), |value| format!("{value:.3}"));
    let process_memory = crate::flow::process_memory_bytes()
        .map_or_else(|| "null".to_string(), |value| value.to_string());
    let live_memory = crate::flow::live_memory_bytes();
    format!(
        r#"{{"received_flows_total":{received},"parsed_flows_total":{parsed},"dropped_flows_total":{dropped},"db_write_latency_ms":{latency},"process_memory_bytes":{process_memory},"live_buffer_bytes":{live_memory},"live_buffer_limit_bytes":{}}}"#,
        512_u64 * 1024 * 1024
    )
}

fn flow_analytics_options(path: &str) -> (i64, usize) {
    let query = path.split_once('?').map(|(_, value)| value).unwrap_or("");
    let mut window_seconds = 60_i64;
    let mut limit = 10_usize;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "window" => {
                window_seconds = match value {
                    "5m" => 300,
                    "1h" => 3600,
                    "24h" => 86400,
                    _ => value
                        .strip_suffix('s')
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(60),
                };
            }
            "limit" => limit = value.parse::<usize>().unwrap_or(10).clamp(1, 100),
            _ => {}
        }
    }
    (window_seconds.clamp(1, 86400), limit)
}

fn api_flow_analytics(repo: &Arc<Mutex<Repository>>, window_seconds: i64, limit: usize) -> String {
    if window_seconds <= 60 {
        let records = crate::flow::live_records(window_seconds);
        if !records.is_empty() {
            return api_live_flow_analytics(&records, window_seconds, limit);
        }
    }
    let Ok(repo) = repo.lock() else {
        return r#"{"error":"repository lock failed"}"#.to_string();
    };
    let shares = repo.protocol_shares(window_seconds).unwrap_or_default();
    let talkers = repo.top_talkers(window_seconds, limit).unwrap_or_default();
    let summary =
        repo.flow_summary(window_seconds)
            .unwrap_or_else(|_| crate::db::models::FlowSummary {
                total_bps: 0.0,
                total_pps: 0.0,
                active_flows: 0,
                top_protocol: "-".to_string(),
            });
    let applications = repo
        .flow_applications(window_seconds, limit)
        .unwrap_or_default();
    let sources = repo
        .flow_endpoints(window_seconds, true, limit)
        .unwrap_or_default();
    let destinations = repo
        .flow_endpoints(window_seconds, false, limit)
        .unwrap_or_default();
    let timeseries = repo.flow_timeseries(window_seconds).unwrap_or_default();
    let shares_json = shares
        .iter()
        .map(|share| {
            format!(
                r#"{{"protocol":"{}","bytes":{},"percentage":{:.2},"bps":{:.0},"pps":{:.2}}}"#,
                escape_json(&share.protocol),
                share.bytes,
                share.percentage,
                share.bps,
                share.pps,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let talkers_json = talkers
    .iter()
    .map(|talker| {
      format!(
        r#"{{"source_ip":"{}","destination_ip":"{}","source_port":{},"destination_port":{},"protocol":"{}","app_name":"{}","bytes":{},"packets":{},"bps":{},"pps":{},"tcp_flags":[{}],"ingress_if_index":{},"ingress_if_name":{},"egress_if_index":{},"egress_if_name":{}}}"#,
        escape_json(&talker.source_ip),
        escape_json(&talker.destination_ip),
        talker.source_port,
        talker.destination_port,
        escape_json(&talker.protocol),
        escape_json(&talker.app_name),
        talker.bytes,
        talker.packets,
        talker.bps,
        talker.pps,
        tcp_flags_json(talker.tcp_flags),
        talker.ingress_if_index.map_or_else(|| "null".to_string(), |value| value.to_string()),
        serde_json::to_string(&flow_interface_name(talker.ingress_if_index, talker.ingress_if_name.as_deref()))
            .expect("serializing an interface name cannot fail"),
        talker.egress_if_index.map_or_else(|| "null".to_string(), |value| value.to_string()),
        serde_json::to_string(&flow_interface_name(talker.egress_if_index, talker.egress_if_name.as_deref()))
            .expect("serializing an interface name cannot fail"),
      )
    })
    .collect::<Vec<_>>()
    .join(",");
    let applications_json = applications
        .iter()
        .map(|item| {
            format!(
                r#"{{"app_name":"{}","bytes":{},"percentage":{:.2},"bps":{:.0}}}"#,
                escape_json(&item.app_name),
                item.bytes,
                item.percentage,
                item.bps
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let endpoints_json = |items: &Vec<crate::db::models::FlowEndpointShare>| {
        items
            .iter()
            .map(|item| {
                format!(
                    r#"{{"ip":"{}","bps":{:.0},"percentage":{:.2}}}"#,
                    escape_json(&item.ip),
                    item.bps,
                    item.percentage
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let timeseries_json = timeseries
        .iter()
        .map(|item| {
            format!(
                r#"{{"timestamp":"{}","udp_bps":{:.0},"tcp_bps":{:.0},"icmp_bps":{:.0}}}"#,
                escape_json(&item.timestamp),
                item.udp_bps,
                item.tcp_bps,
                item.icmp_bps
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"window_seconds":{},"summary":{{"total_bps":{:.0},"total_pps":{:.2},"active_flows":{},"top_protocol":"{}"}},"timeseries":[{}],"protocols":[{}],"applications":[{}],"top_sources":[{}],"top_destinations":[{}],"top_talkers":[{}]}}"#,
        window_seconds,
        summary.total_bps,
        summary.total_pps,
        summary.active_flows,
        escape_json(&summary.top_protocol),
        timeseries_json,
        shares_json,
        applications_json,
        endpoints_json(&sources),
        endpoints_json(&destinations),
        talkers_json
    )
}

type ConversationKey = (String, String, u16, u16, String);
type ConversationValue = (u64, u64, u8);

fn api_live_flow_analytics(
    records: &[crate::db::models::FlowRecord],
    window_seconds: i64,
    limit: usize,
) -> String {
    let mut protocols: HashMap<String, (u64, u64)> = HashMap::new();
    let mut conversations: HashMap<ConversationKey, ConversationValue> = HashMap::new();
    let mut applications: HashMap<(String, u16), u64> = HashMap::new();
    let mut sources: HashMap<String, u64> = HashMap::new();
    let mut destinations: HashMap<String, u64> = HashMap::new();
    let mut timeseries: HashMap<String, (u64, u64, u64)> = HashMap::new();
    for record in records {
        let protocol = protocols.entry(record.protocol.clone()).or_default();
        protocol.0 = protocol.0.saturating_add(record.bytes);
        protocol.1 = protocol.1.saturating_add(record.packets);
        let key = (
            record.source_ip.clone(),
            record.destination_ip.clone(),
            record.source_port,
            record.destination_port,
            record.protocol.clone(),
        );
        let conversation = conversations.entry(key).or_default();
        conversation.0 = conversation.0.saturating_add(record.bytes);
        conversation.1 = conversation.1.saturating_add(record.packets);
        conversation.2 |= record.tcp_flags;
        *applications
            .entry((record.protocol.clone(), record.destination_port))
            .or_default() += record.bytes;
        *sources.entry(record.source_ip.clone()).or_default() += record.bytes;
        *destinations
            .entry(record.destination_ip.clone())
            .or_default() += record.bytes;
        let bucket = record
            .observed_at
            .get(..16)
            .unwrap_or(&record.observed_at)
            .to_string();
        let traffic = timeseries.entry(bucket).or_default();
        match record.protocol.as_str() {
            "UDP" => traffic.0 += record.bytes,
            "TCP" => traffic.1 += record.bytes,
            "ICMP" => traffic.2 += record.bytes,
            _ => {}
        }
    }
    let total_bytes: u64 = protocols.values().map(|value| value.0).sum();
    let total_packets: u64 = protocols.values().map(|value| value.1).sum();
    let protocol_json = protocols
        .iter()
        .map(|(protocol, (bytes, packets))| {
            format!(
                r#"{{"protocol":"{}","bytes":{},"percentage":{:.2},"bps":{:.0},"pps":{:.2}}}"#,
                escape_json(protocol),
                bytes,
                *bytes as f64 * 100.0 / total_bytes.max(1) as f64,
                *bytes as f64 * 8.0 / window_seconds.max(1) as f64,
                *packets as f64 / window_seconds.max(1) as f64
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let mut conversation_rows: Vec<_> = conversations
        .into_iter()
        .map(
            |(
                (source, destination, source_port, destination_port, protocol),
                (bytes, packets, flags),
            )| {
                (
                    bytes,
                    source,
                    destination,
                    source_port,
                    destination_port,
                    protocol,
                    packets,
                    flags,
                )
            },
        )
        .collect();
    conversation_rows.sort_by_key(|left| std::cmp::Reverse(left.0));
    let talker_json = conversation_rows.into_iter().take(limit).map(|(bytes, source, destination, source_port, destination_port, protocol, packets, flags)| format!(r#"{{"source_ip":"{}","destination_ip":"{}","source_port":{},"destination_port":{},"protocol":"{}","bytes":{},"packets":{},"bps":{:.0},"pps":{:.2},"tcp_flags":[{}]}}"#, escape_json(&source), escape_json(&destination), source_port, destination_port, escape_json(&protocol), bytes, packets, bytes as f64 * 8.0 / window_seconds.max(1) as f64, packets as f64 / window_seconds.max(1) as f64, tcp_flags_json(flags))).collect::<Vec<_>>().join(",");
    let applications_json = applications
        .into_iter()
        .map(|((protocol, port), bytes)| {
            format!(
                r#"{{"app_name":"{}","bytes":{},"percentage":{:.2},"bps":{:.0}}}"#,
                escape_json(&application_name_for_live(&protocol, port)),
                bytes,
                bytes as f64 * 100.0 / total_bytes.max(1) as f64,
                bytes as f64 * 8.0 / window_seconds.max(1) as f64
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let endpoint_json = |items: HashMap<String, u64>| {
        items
            .into_iter()
            .take(limit)
            .map(|(ip, bytes)| {
                format!(
                    r#"{{"ip":"{}","bps":{:.0},"percentage":{:.2}}}"#,
                    escape_json(&ip),
                    bytes as f64 * 8.0 / window_seconds.max(1) as f64,
                    bytes as f64 * 100.0 / total_bytes.max(1) as f64
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let timeseries_json = timeseries
        .into_iter()
        .map(|(timestamp, (udp, tcp, icmp))| {
            format!(
                r#"{{"timestamp":"{}","udp_bps":{:.0},"tcp_bps":{:.0},"icmp_bps":{:.0}}}"#,
                escape_json(&timestamp),
                udp as f64 * 8.0 / 60.0,
                tcp as f64 * 8.0 / 60.0,
                icmp as f64 * 8.0 / 60.0
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"window_seconds":{},"summary":{{"total_bps":{:.0},"total_pps":{:.2},"active_flows":{},"top_protocol":"-"}},"timeseries":[{}],"protocols":[{}],"applications":[{}],"top_sources":[{}],"top_destinations":[{}],"top_talkers":[{}]}}"#,
        window_seconds,
        total_bytes as f64 * 8.0 / window_seconds.max(1) as f64,
        total_packets as f64 / window_seconds.max(1) as f64,
        records.len(),
        timeseries_json,
        protocol_json,
        applications_json,
        endpoint_json(sources),
        endpoint_json(destinations),
        talker_json
    )
}

fn application_name_for_live(protocol: &str, port: u16) -> String {
    match port {
        22 => format!("SSH ({protocol}/{port})"),
        53 => format!("DNS ({protocol}/{port})"),
        80 => format!("HTTP ({protocol}/{port})"),
        443 => format!("HTTPS ({protocol}/{port})"),
        _ => format!("{protocol}/{port}"),
    }
}

fn tcp_flags_json(flags: u8) -> String {
    let mut names = Vec::new();
    if flags & 0x02 != 0 {
        names.push("\"SYN\"");
    }
    if flags & 0x10 != 0 {
        names.push("\"ACK\"");
    }
    if flags & 0x04 != 0 {
        names.push("\"RST\"");
    }
    if flags & 0x01 != 0 {
        names.push("\"FIN\"");
    }
    if flags & 0x08 != 0 {
        names.push("\"PSH\"");
    }
    if flags & 0x20 != 0 {
        names.push("\"URG\"");
    }
    names.join(",")
}

fn flow_interface_name(index: Option<u32>, name: Option<&str>) -> String {
    match index {
        Some(0) => "Internal/Local".to_string(),
        Some(value) => name
            .map(str::to_string)
            .unwrap_or_else(|| format!("if-{value}")),
        None => "-".to_string(),
    }
}

fn api_devices(repo: &Arc<Mutex<Repository>>, cfg: &Arc<Mutex<AppConfig>>) -> String {
    let alert_config = cfg.lock().map(|c| c.alert.clone()).unwrap_or_default();
    let Ok(repo) = repo.lock() else {
        return r#"{"error":"repository lock failed"}"#.to_string();
    };
    let devices = match repo.list_devices() {
        Ok(devices) => devices,
        Err(error) => {
            tracing::error!(%error, "Device credentials could not be read");
            return serde_json::json!({"error":"Device credentials could not be read; check the master key and database"}).to_string();
        }
    };
    let dashboard_data = match repo.dashboard_device_data(&devices, alert_config.spike_threshold) {
        Ok(data) => data,
        Err(error) => {
            tracing::warn!(%error, "Dashboard device metrics could not be read");
            HashMap::new()
        }
    };
    let items: Vec<String> = devices
        .iter()
        .map(|device| {
            let data = device.id.and_then(|id| dashboard_data.get(&id));
            dashboard_device_json(device, data, false, &alert_config)
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn dashboard_device_json(
    device: &crate::db::models::Device,
    data: Option<&crate::db::repository::DashboardDeviceData>,
    redact: bool,
    config: &crate::config::AlertConfig,
) -> String {
    let score = device
        .id
        .filter(|_| device.status != "offline")
        .and_then(|_| {
            let data = data?;
            let metrics = data.metrics.as_ref()?;
            let cpu = metrics.cpu_usage?;
            let memory = metrics.memory_usage?;
            let bandwidth = data
                .interfaces
                .values()
                .filter_map(|samples| samples.first())
                .map(|sample| sample.bandwidth_utilization)
                .fold(0.0, f64::max);
            let error_rate = data
                .interfaces
                .values()
                .filter_map(|history| {
                    crate::alert::rules::interface_error_rate(history.get(1)?, history.first()?)
                })
                .fold(0.0, f64::max);
            Some(
                crate::alert::HealthScorer::new(
                    config.health_warning_threshold,
                    config.health_critical_threshold,
                )
                .score(error_rate, bandwidth, cpu, memory),
            )
        });
    let health_status = score.map(|score| {
        if score >= config.health_warning_threshold {
            "online"
        } else if score >= config.health_critical_threshold {
            "warning"
        } else {
            "critical"
        }
    });
    serde_json::json!({
        "id": device.id, "ip": device.ip, "name": device.name, "status": device.status,
        "display_name": device.display_name, "tags": device.tags,
        "sys_object_id": data.and_then(|data| data.sys_object_id.as_deref()),
        "community": if redact { "" } else { crate::crypto::MASK },
        "community_configured": !device.community.is_empty() || data.is_some_and(|data| data.community_configured),
        "snmp_individual_configured": !device.community.is_empty() || data.is_some_and(|data| data.snmp_individual_configured),
        "last_seen": device.last_seen_at.as_deref().unwrap_or(""), "error_spike": data.is_some_and(|data| data.error_spike),
        "health_score": score, "health_status": health_status,
    })
    .to_string()
}

fn metadata_response<T: serde::Serialize>(result: Result<T, AppError>) -> (&'static str, String) {
    match result {
        Ok(value) => (
            "200 OK",
            serde_json::json!({ "ok": true, "devices": value }).to_string(),
        ),
        Err(error) => {
            tracing::warn!(%error, "Device metadata request failed");
            let status = if matches!(error, AppError::Validation(_)) {
                "400 Bad Request"
            } else {
                "500 Internal Server Error"
            };
            (
                status,
                serde_json::json!({ "error": error.to_string() }).to_string(),
            )
        }
    }
}

fn api_device_metadata(
    ip: &str,
    body: &str,
    repo: &Arc<Mutex<Repository>>,
) -> (&'static str, String) {
    metadata_response((|| {
        let metadata = serde_json::from_str::<crate::device::metadata::DeviceMetadata>(body)
            .map_err(|error| AppError::Validation(error.to_string()))?;
        repo.lock()
            .map_err(|error| AppError::Database(error.to_string()))?
            .update_device_metadata(ip, metadata)?;
        Ok(())
    })())
}

fn api_bulk_rename(
    body: &str,
    repo: &Arc<Mutex<Repository>>,
    preview: bool,
) -> (&'static str, String) {
    metadata_response((|| {
        let request = serde_json::from_str::<crate::device::metadata::BulkRename>(body)
            .map_err(|error| AppError::Validation(error.to_string()))?;
        repo.lock()
            .map_err(|error| AppError::Database(error.to_string()))?
            .bulk_rename(&request, preview)
    })())
}

fn api_bulk_action(body: &str, repo: &Arc<Mutex<Repository>>) -> (&'static str, String) {
    metadata_response((|| {
        let request = serde_json::from_str::<crate::device::metadata::BulkAction>(body)
            .map_err(|error| AppError::Validation(error.to_string()))?;
        let affected = repo
            .lock()
            .map_err(|error| AppError::Database(error.to_string()))?
            .bulk_action(&request)?;
        Ok(serde_json::json!({ "affected": affected }))
    })())
}

fn api_delete_device(ip: &str, repo: &Arc<Mutex<Repository>>) -> (String, String) {
    let Ok(repo) = repo.lock() else {
        return (
            "500 Internal Server Error".to_string(),
            r#"{"error":"repository lock failed"}"#.to_string(),
        );
    };

    match repo.remove_device_by_ip(ip) {
        Ok(()) => ("200 OK".to_string(), r#"{"ok":true}"#.to_string()),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains("was not found") {
                (
                    "404 Not Found".to_string(),
                    format!(r#"{{"error":"{}"}}"#, escape_json(&msg)),
                )
            } else {
                (
                    "400 Bad Request".to_string(),
                    format!(r#"{{"error":"{}"}}"#, escape_json(&msg)),
                )
            }
        }
    }
}

fn api_device_history(
    ip: &str,
    path: &str,
    repo: &Arc<Mutex<Repository>>,
) -> (&'static str, String) {
    let result = (|| -> Result<serde_json::Value, (&'static str, String)> {
        let bad_request = || {
            (
                "400 Bad Request",
                "Invalid history range; use 1h, 6h, 24h, 7d, or RFC3339 start/end within 31 days"
                    .to_string(),
            )
        };
        let params = parse_form(path.split_once('?').map(|(_, query)| query).unwrap_or(""));
        let end = chrono::Utc::now();
        let (start, end) = match params.get("range").map(String::as_str).unwrap_or("24h") {
            "1h" => (end - chrono::Duration::hours(1), end),
            "6h" => (end - chrono::Duration::hours(6), end),
            "24h" => (end - chrono::Duration::hours(24), end),
            "7d" => (end - chrono::Duration::days(7), end),
            "custom" => {
                let parse = |key| {
                    params
                        .get(key)
                        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                        .map(|value| value.with_timezone(&chrono::Utc))
                        .ok_or_else(bad_request)
                };
                (parse("start")?, parse("end")?)
            }
            _ => return Err(bad_request()),
        };
        if start >= end || end.signed_duration_since(start) > chrono::Duration::days(31) {
            return Err(bad_request());
        }
        let repository = repo.lock().map_err(|_| {
            (
                "500 Internal Server Error",
                "Repository unavailable".to_string(),
            )
        })?;
        let device = repository
            .find_device_by_ip(ip)
            .map_err(|_| {
                (
                    "500 Internal Server Error",
                    "Device unavailable".to_string(),
                )
            })?
            .ok_or_else(|| ("404 Not Found", "Device not found".to_string()))?;
        let start = start.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let end = end.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut history = repository
            .get_monitoring_history(device.id.unwrap(), &start, &end)
            .map_err(|_| {
                (
                    "500 Internal Server Error",
                    "History unavailable".to_string(),
                )
            })?;
        history["start"] = start.into();
        history["end"] = end.into();
        Ok(history)
    })();
    match result {
        Ok(history) => ("200 OK", history.to_string()),
        Err((status, error)) => (status, serde_json::json!({"error": error}).to_string()),
    }
}

pub fn parse_alert_history_filter(
    severity: Option<&str>,
    status: Option<&str>,
    query: Option<&str>,
    days: Option<u32>,
) -> Result<crate::db::models::AlertHistoryFilter, String> {
    use crate::db::models::{AlertAcknowledgementFilter as AckFilter, AlertHistoryFilter};

    let severity = match severity.unwrap_or("").to_ascii_lowercase().as_str() {
        "" | "all" => None,
        "critical" | "warning" | "info" => Some(severity.unwrap().to_ascii_lowercase()),
        _ => return Err("severity must be critical, warning, info, or all".into()),
    };
    let status = match status.unwrap_or("all") {
        "all" => AckFilter::All,
        "unacknowledged" => AckFilter::Unacknowledged,
        "acknowledged" => AckFilter::Acknowledged,
        _ => return Err("status must be all, unacknowledged, or acknowledged".into()),
    };
    let query = query.map(str::trim).filter(|query| !query.is_empty());
    if query.is_some_and(|query| query.chars().count() > 200) {
        return Err("q must be at most 200 characters".into());
    }
    if days.is_some_and(|days| !(1..=36_500).contains(&days)) {
        return Err("days must be between 1 and 36500".into());
    }
    Ok(AlertHistoryFilter {
        severity,
        status,
        query: query.map(str::to_string),
        days,
    })
}

pub fn parse_alert_history_query(
    query: &str,
) -> Result<(crate::db::models::AlertHistoryFilter, usize, usize), String> {
    let params = parse_form(query);
    let parse_integer = |key: &str, default: usize| -> Result<usize, String> {
        match params.get(key) {
            Some(value) => value
                .parse::<usize>()
                .map_err(|_| format!("{key} must be a non-negative integer")),
            None => Ok(default),
        }
    };
    let limit = parse_integer("limit", 50)?;
    let offset = parse_integer("offset", 0)?;
    if !(1..=100).contains(&limit) {
        return Err("limit must be between 1 and 100".into());
    }
    let days = match params.get("days").map(String::as_str).unwrap_or("") {
        "" => None,
        value => Some(
            value
                .parse::<u32>()
                .map_err(|_| "days must be a positive integer".to_string())?,
        ),
    };
    let filter = parse_alert_history_filter(
        params.get("severity").map(String::as_str),
        params.get("status").map(String::as_str),
        params.get("q").map(String::as_str),
        days,
    )?;
    Ok((filter, limit, offset))
}

fn api_alert_history(query: &str, repo: &Arc<Mutex<Repository>>) -> (&'static str, String) {
    let (filter, limit, offset) = match parse_alert_history_query(query) {
        Ok(parsed) => parsed,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":error}).to_string(),
            );
        }
    };
    let result = repo
        .lock()
        .map_err(|_| "Repository unavailable".to_string())
        .and_then(|repository| {
            repository
                .get_alert_history_page(&filter, limit, offset)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(page) => match serde_json::to_string(&page) {
            Ok(body) => ("200 OK", body),
            Err(error) => (
                "500 Internal Server Error",
                serde_json::json!({"error":error.to_string()}).to_string(),
            ),
        },
        Err(error) => (
            "500 Internal Server Error",
            serde_json::json!({"error":error}).to_string(),
        ),
    }
}

fn api_acknowledge_alert(id: &str, repo: &Arc<Mutex<Repository>>) -> (&'static str, String) {
    let Ok(id) = id.parse::<i64>() else {
        return (
            "400 Bad Request",
            serde_json::json!({"error":"alert id must be a positive integer"}).to_string(),
        );
    };
    if id <= 0 {
        return (
            "400 Bad Request",
            serde_json::json!({"error":"alert id must be a positive integer"}).to_string(),
        );
    }
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let result = repo
        .lock()
        .map_err(|_| "Repository unavailable".to_string())
        .and_then(|repository| {
            repository
                .acknowledge_alert(id, &now)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(Some(acknowledged_at)) => (
            "200 OK",
            serde_json::json!({"ok":true,"id":id,"acknowledged_at":acknowledged_at}).to_string(),
        ),
        Ok(None) => (
            "404 Not Found",
            serde_json::json!({"error":"alert not found"}).to_string(),
        ),
        Err(error) => (
            "500 Internal Server Error",
            serde_json::json!({"error":error}).to_string(),
        ),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AlertFilterRequest {
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    days: Option<u32>,
}

fn api_acknowledge_all_alerts(body: &str, repo: &Arc<Mutex<Repository>>) -> (&'static str, String) {
    let request = match serde_json::from_str::<AlertFilterRequest>(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":error.to_string()}).to_string(),
            );
        }
    };
    let filter = match parse_alert_history_filter(
        request.severity.as_deref(),
        Some("all"),
        request.q.as_deref(),
        request.days,
    ) {
        Ok(filter) => filter,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":error}).to_string(),
            );
        }
    };
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let result = repo
        .lock()
        .map_err(|_| "Repository unavailable".to_string())
        .and_then(|repository| {
            repository
                .acknowledge_matching_alerts(&filter, &now)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(updated) => (
            "200 OK",
            serde_json::json!({"ok":true,"updated":updated}).to_string(),
        ),
        Err(error) => (
            "500 Internal Server Error",
            serde_json::json!({"error":error}).to_string(),
        ),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearAlertHistoryRequest {
    mode: String,
}

fn api_clear_alert_history(body: &str, repo: &Arc<Mutex<Repository>>) -> (&'static str, String) {
    let request = match serde_json::from_str::<ClearAlertHistoryRequest>(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":error.to_string()}).to_string(),
            );
        }
    };
    let acknowledged_only = match request.mode.as_str() {
        "acknowledged" => true,
        "all" => false,
        _ => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":"mode must be acknowledged or all"}).to_string(),
            );
        }
    };
    let result = repo
        .lock()
        .map_err(|_| "Repository unavailable".to_string())
        .and_then(|repository| {
            repository
                .clear_alert_history(acknowledged_only)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(deleted) => (
            "200 OK",
            serde_json::json!({"ok":true,"deleted":deleted}).to_string(),
        ),
        Err(error) => (
            "500 Internal Server Error",
            serde_json::json!({"error":error}).to_string(),
        ),
    }
}

fn api_interface_alert(
    path: &str,
    body: &str,
    repo: &Arc<Mutex<Repository>>,
) -> (&'static str, String) {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Selection {
        link_down_alert_enabled: bool,
    }
    let segments: Vec<_> = path.split('/').collect();
    let identity = match segments.as_slice() {
        ["", "api", "devices", device, "interfaces", index, "alert"] => {
            device.parse::<i64>().ok().zip(index.parse::<i32>().ok())
        }
        _ => None,
    };
    let Some((device, index)) = identity.filter(|(device, index)| *device > 0 && *index > 0) else {
        return (
            "400 Bad Request",
            serde_json::json!({"error":"invalid interface identity"}).to_string(),
        );
    };
    let selection: Selection = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(error) => {
            return (
                "400 Bad Request",
                serde_json::json!({"error":error.to_string()}).to_string(),
            );
        }
    };
    let result = repo
        .lock()
        .map_err(|error| error.to_string())
        .and_then(|repo| {
            repo.set_interface_alert(device, index, selection.link_down_alert_enabled)
                .map_err(|error| error.to_string())?;
            repo.interface_alert(device, index)
                .map_err(|error| error.to_string())
        });
    match result {
        Ok(state) => ("200 OK", serde_json::json!(state).to_string()),
        Err(error) if error.starts_with("validation error:") => (
            "400 Bad Request",
            serde_json::json!({"error":error}).to_string(),
        ),
        Err(error) => {
            tracing::error!(%error,device_id=device,if_index=index,"Interface alert configuration failed");
            (
                "503 Service Unavailable",
                serde_json::json!({"error":"interface alert storage unavailable"}).to_string(),
            )
        }
    }
}

fn api_device_detail(
    ip: &str,
    repo: &Arc<Mutex<Repository>>,
    cfg: &Arc<Mutex<AppConfig>>,
    active_probes: bool,
) -> String {
    let snmp_config = match cfg.lock() {
        Ok(config) => config.snmp.clone(),
        Err(_) => return r#"{"error":"lock failed"}"#.to_string(),
    };
    let Ok(r) = repo.lock() else {
        return r#"{"error":"lock failed"}"#.to_string();
    };
    // デバイス基本情報
    let device = match r.find_device_by_ip(ip) {
        Ok(Some(d)) => d,
        Ok(None) => return r#"{"error":"device not found"}"#.to_string(),
        Err(e) => return format!(r#"{{"error":"{}"}}"#, escape_json(&e.to_string())),
    };
    let device_id = match device.id {
        Some(id) => id,
        None => return r#"{"error":"device has no id"}"#.to_string(),
    };
    let sys_object_id = match r.device_sys_object_id(device_id) {
        Ok(oid) => oid,
        Err(error) => return serde_json::json!({"error": error.to_string()}).to_string(),
    };
    let snmp_profile = match sys_object_id.as_deref() {
        Some(oid) => match crate::snmp::management::runtime()
            .read()
            .map_err(|_| AppError::Validation("template state lock poisoned".into()))
            .and_then(|state| state.selection(oid))
        {
            Ok(selection) => Some(selection),
            Err(error) => return serde_json::json!({"error": error.to_string()}).to_string(),
        },
        None => None,
    };

    let interface_spikes = r
        .get_recent_interface_spikes(device_id, 30)
        .unwrap_or_default();
    let device_config = DeviceConfig {
        id: device.id,
        name: device.name.clone(),
        ip: device.ip.clone(),
        community: device.community.clone(),
        device_type: device.device_type.clone(),
        status: device.status.clone(),
        last_seen_at: device.last_seen_at.clone(),
    };
    let snmp_config = match r.resolved_snmp_config(ip, &snmp_config, &device.community) {
        Ok(config) => config,
        Err(_) => return r#"{"error":"device SNMP credentials could not be resolved"}"#.into(),
    };
    let client = SnmpClient::with_snmp_config(snmp_config.default_community.clone(), snmp_config);
    let hardware_sensors = if active_probes {
        client
            .query_hardware_sensors(&device_config)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (template_metrics, template_metrics_error) = if active_probes {
        match client.query_template_metrics(&device_config) {
            Ok(metrics) => (metrics, None),
            Err(error) => {
                tracing::warn!(device = %device.ip, %error, "Template metric query failed");
                (Vec::new(), Some(error.to_string()))
            }
        }
    } else {
        (Vec::new(), None)
    };

    // 最新インターフェーススナップショット
    let latest_ifaces = r.get_latest_interfaces(device_id).unwrap_or_default();
    let port_alerts = match latest_ifaces
        .iter()
        .map(|s| r.interface_alert(device_id, s.if_index))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(states) => states,
        Err(error) => return serde_json::json!({"error":error.to_string()}).to_string(),
    };
    let ifaces_json: Vec<String> = latest_ifaces.iter().zip(port_alerts).map(|(s,port_alert)| {
        let recent = r.get_recent_interface_samples(device_id, s.if_index, 3).unwrap_or_default();
        let prev = recent.get(1);
        let in_errors_delta = prev.map(|p| counter32_delta(p.in_errors, s.in_errors)).unwrap_or(0);
        let out_errors_delta = prev.map(|p| counter32_delta(p.out_errors, s.out_errors)).unwrap_or(0);
        let in_discards_delta = prev.map(|p| counter32_delta(p.in_discards, s.in_discards)).unwrap_or(0);
        let out_discards_delta = prev.map(|p| counter32_delta(p.out_discards, s.out_discards)).unwrap_or(0);
        let late_collisions_delta = prev.map(|p| counter32_delta(p.late_collisions, s.late_collisions)).unwrap_or(0);
        // EtherLike-MIB (RFC 3635) 破損パケット内訳の差分
        let fcs_errors_delta = prev.map(|p| counter32_delta(p.fcs_errors, s.fcs_errors)).unwrap_or(0);
        let alignment_errors_delta = prev.map(|p| counter32_delta(p.alignment_errors, s.alignment_errors)).unwrap_or(0);
        let frame_too_longs_delta = prev.map(|p| counter32_delta(p.frame_too_longs, s.frame_too_longs)).unwrap_or(0);
        let internal_mac_receive_errors_delta = prev.map(|p| counter32_delta(p.internal_mac_receive_errors, s.internal_mac_receive_errors)).unwrap_or(0);
        let link_status = effective_interface_link_status(&device.status, &s.link_status);
        let health_status = classify_interface_diagnostic(
            &link_status,
            in_errors_delta,
            out_errors_delta,
            in_discards_delta,
            out_discards_delta,
            late_collisions_delta,
        );
        format!(
            r#"{{"if_index":{},"if_name":"{}","link_status":"{}","health_status":"{}","metrics":{{"in_errors":{},"in_errors_delta":{},"out_errors":{},"out_errors_delta":{},"in_discards":{},"in_discards_delta":{},"out_discards":{},"out_discards_delta":{},"late_collisions":{},"late_collisions_delta":{},"bandwidth_utilization":{:.2}}},"error_breakdown":{{"fcs_errors":{},"fcs_errors_delta":{},"alignment_errors":{},"alignment_errors_delta":{},"frame_too_longs":{},"frame_too_longs_delta":{},"internal_mac_receive_errors":{},"internal_mac_receive_errors_delta":{}}},"sampled_at":"{}","rx_power_dbm":{},"tx_power_dbm":{},"port_alert":{}}}"#,
            s.if_index, escape_json(&s.if_name), escape_json(&link_status), health_status,
            s.in_errors, in_errors_delta,
            s.out_errors, out_errors_delta,
            s.in_discards, in_discards_delta,
            s.out_discards, out_discards_delta,
            s.late_collisions, late_collisions_delta,
            s.bandwidth_utilization,
            s.fcs_errors, fcs_errors_delta,
            s.alignment_errors, alignment_errors_delta,
            s.frame_too_longs, frame_too_longs_delta,
            s.internal_mac_receive_errors, internal_mac_receive_errors_delta,
            escape_json(&s.sampled_at),
            serde_json::json!(s.rx_optical_power_dbm),
            serde_json::json!(s.tx_power_dbm),
            serde_json::json!(port_alert),
        )
    }).collect();

    // インターフェース時系列（直近 48 件 = 約24時間 / 30秒ポーリング → 実際は1440件/24hだが表示は間引き）
    let if_history = r.get_interface_history(device_id, 288).unwrap_or_default();
    // if_index ごとに分けてグラフデータにする
    let mut if_series: std::collections::HashMap<i32, Vec<String>> =
        std::collections::HashMap::new();
    for s in &if_history {
        let entry = if_series.entry(s.if_index).or_default();
        entry.push(format!(
            r#"{{"t":"{}","in_err":{},"out_err":{},"in_dis":{},"out_dis":{},"bw":{:.2}}}"#,
            escape_json(&s.sampled_at),
            s.in_errors,
            s.out_errors,
            s.in_discards,
            s.out_discards,
            s.bandwidth_utilization
        ));
    }
    let mut if_series_json: Vec<(i32, String)> = if_series
        .iter()
        .map(|(idx, pts)| {
            (
                *idx,
                format!(r#"{{"if_index":{},"points":[{}]}}"#, idx, pts.join(",")),
            )
        })
        .collect();
    if_series_json.sort_by_key(|(idx, _)| *idx);

    // CPU履歴（直近 288 件 = 約2.4時間 @ 30s）
    let metrics = r
        .get_device_metrics_history(device_id, 288)
        .unwrap_or_default();
    let metrics_json: Vec<String> = metrics
        .iter()
        .map(|m| {
            let cpu = m
                .cpu_usage
                .filter(|v| *v <= 100)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string());
            let memory = m
                .memory_usage
                .filter(|v| *v <= 100)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string());
            let memory_bytes = m
                .memory_used_bytes
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string());
            format!(
                r#"{{"t":"{}","cpu":{},"memory":{},"memory_bytes":{}}}"#,
                escape_json(&m.sampled_at),
                cpu,
                memory,
                memory_bytes
            )
        })
        .collect();

    let latest_m = metrics.last();
    let cpu_util = latest_m
        .and_then(|m| m.cpu_usage)
        .filter(|v| *v <= 100)
        .map(|v| v as f64);
    let mem_util = latest_m
        .and_then(|m| m.memory_usage)
        .filter(|v| *v <= 100)
        .map(|v| v as f64);
    let mem_status = match mem_util {
        Some(u) if u >= 90.0 => "critical",
        Some(u) if u >= 80.0 => "warning",
        Some(_) => "normal",
        None => "unknown",
    };
    let system_metrics_json = format!(
        r#"{{"cpu_utilization":{},"memory_utilization":{},"memory_status":"{}"}}"#,
        cpu_util
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
        mem_util
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
        mem_status
    );

    // アラート履歴（直近 30 件）
    let alerts = r.get_alert_history(device_id, 30).unwrap_or_default();
    let alerts_json: Vec<String> = alerts
        .iter()
        .map(|a| {
            let interface = extract_interface_from_alert(&a.alert_type, &a.details);
            format!(
                r#"{{"type":"{}","severity":"{}","details":"{}","interface":"{}","at":"{}"}}"#,
                escape_json(&a.alert_type),
                escape_json(&a.severity),
                escape_json(&a.details),
                escape_json(&interface),
                escape_json(a.created_at.as_deref().unwrap_or("")),
            )
        })
        .collect();

    let spikes_json: Vec<String> = interface_spikes.iter().map(|s| {
        let link_status = effective_interface_link_status(&device.status, &s.link_status);
        format!(
            r#"{{"if_index":{},"if_name":"{}","link_status":"{}","in_errors_delta":{},"out_errors_delta":{},"in_discards_delta":{},"out_discards_delta":{},"total_delta":{},"latest_sampled_at":"{}","previous_sampled_at":"{}"}}"#,
            s.if_index,
            escape_json(&s.if_name),
            escape_json(&link_status),
            s.in_errors_delta,
            s.out_errors_delta,
            s.in_discards_delta,
            s.out_discards_delta,
            s.total_delta,
            escape_json(&s.latest_sampled_at),
            escape_json(&s.previous_sampled_at),
        )
    }).collect();

    let sensors_json: Vec<String> = hardware_sensors.iter().map(|s| {
        let value = s.value.map(|v| v.to_string()).unwrap_or_else(|| "null".to_string());
        let unit = s.unit.as_deref().unwrap_or("");
        let status = s.status.map(|v| v.to_string()).unwrap_or_else(|| "null".to_string());
        format!(
            r#"{{"index":{},"name":"{}","sensor_type":"{}","source":"{}","oid":"{}","value":{},"unit":"{}","status":{},"status_text":"{}","is_alarm":{},"status_kind":"{}"}}"#,
            s.index,
            escape_json(&s.name),
            escape_json(&s.sensor_type),
            escape_json(&s.source),
            escape_json(&s.oid),
            value,
            escape_json(unit),
            status,
            escape_json(s.status_text.as_deref().unwrap_or("")),
            s.is_alarm,
            escape_json(s.status_kind.as_deref().unwrap_or("")),
        )
    }).collect();

    format!(
        r#"{{"device_id":"{}","ip":"{}","name":"{}","status":"{}","community":"{}","last_seen":"{}","system_metrics":{},"interfaces":[{}],"if_series":[{}],"metrics":[{}],"alerts":[{}],"spikes":[{}],"hardware_sensors":[{}],"template_metrics":{},"template_metrics_error":{},"id":{},"display_name":{},"tags":{},"sys_object_id":{},"snmp_profile":{}}}"#,
        escape_json(&device.ip),
        escape_json(&device.ip),
        escape_json(&device.name),
        escape_json(&device.status),
        crate::crypto::MASK,
        escape_json(device.last_seen_at.as_deref().unwrap_or("")),
        system_metrics_json,
        ifaces_json.join(","),
        if_series_json
            .into_iter()
            .map(|(_, s)| s)
            .collect::<Vec<_>>()
            .join(","),
        metrics_json.join(","),
        alerts_json.join(","),
        spikes_json.join(","),
        sensors_json.join(","),
        serde_json::to_string(&template_metrics)
            .expect("template metrics contain only JSON numbers"),
        serde_json::to_string(&template_metrics_error).expect("error string is JSON serializable"),
        serde_json::json!(device.id),
        serde_json::json!(device.display_name),
        serde_json::json!(device.tags),
        serde_json::json!(sys_object_id),
        serde_json::json!(snmp_profile),
    )
}

fn api_get_device_snmp_credentials(
    ip: &str,
    repo: &Arc<Mutex<Repository>>,
) -> (&'static str, String) {
    metadata_response((|| {
        let repository = repo
            .lock()
            .map_err(|_| AppError::Validation("repository lock failed".into()))?;
        let device = repository
            .find_device_by_ip(ip)?
            .ok_or_else(|| AppError::Validation("device was not found".into()))?;
        let credentials = repository.device_snmp_credentials(ip)?;
        Ok(serde_json::json!({
            "individual_configured": !device.community.is_empty() || credentials != Default::default(),
            "credentials": {
                "version": credentials.version,
                "v3_username": credentials.v3_username,
                "v3_auth_protocol": credentials.v3_auth_protocol,
                "v3_priv_protocol": credentials.v3_priv_protocol,
            },
            "secret_configured": {
                "community": !device.community.is_empty() || credentials.community.is_some(),
                "v3_auth_password": credentials.v3_auth_password.is_some(),
                "v3_priv_password": credentials.v3_priv_password.is_some(),
            },
        }))
    })())
}

fn api_device_snmp_credentials(
    body: &str,
    repo: &Arc<Mutex<Repository>>,
    cfg: &Arc<Mutex<AppConfig>>,
) -> (&'static str, String) {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        device_ids: Vec<i64>,
        credentials: crate::snmp::credentials::SnmpCredentials,
        #[serde(default)]
        preserve_secrets: bool,
    }
    metadata_response((|| {
        let mut request: Request = serde_json::from_str(body).map_err(|_| {
            AppError::Validation("invalid SNMP credential request (contents redacted)".into())
        })?;
        request.credentials.normalize()?;
        let global = cfg
            .lock()
            .map_err(|_| AppError::Validation("configuration lock failed".into()))?
            .snmp
            .clone();
        let repository = repo
            .lock()
            .map_err(|_| AppError::Validation("repository lock failed".into()))?;
        if request.preserve_secrets {
            if request.device_ids.len() != 1 {
                return Err(AppError::Validation(
                    "preserving secrets requires one device".into(),
                ));
            }
            let devices = repository.list_devices()?;
            let selected =
                crate::device::metadata::selected_devices(&request.device_ids, &devices)?;
            let device = selected[0];
            let stored = repository.device_snmp_credentials(&device.ip)?;
            if request.credentials.community.is_none() {
                request.credentials.community = stored
                    .community
                    .or_else(|| (!device.community.is_empty()).then(|| device.community.clone()));
            }
            if request.credentials.v3_auth_password.is_none() {
                request.credentials.v3_auth_password = stored.v3_auth_password;
            }
            if request.credentials.v3_priv_password.is_none() {
                request.credentials.v3_priv_password = stored.v3_priv_password;
            }
        }
        request
            .credentials
            .resolve(&global, "")
            .validate_resolved()?;
        repository.set_device_snmp_credentials(&request.device_ids, request.credentials)?;
        Ok(serde_json::json!({"updated": request.device_ids.len()}))
    })())
}

fn api_get_settings(cfg: &Arc<Mutex<AppConfig>>) -> String {
    let Ok(c) = cfg.lock() else {
        return r#"{"error":"lock failed"}"#.to_string();
    };
    serde_json::json!({
        "polling": { "interval_seconds": c.polling.interval_seconds },
        "snmp": { "default_community": "", "community_configured": !c.snmp.default_community.is_empty(),
            "version": c.snmp.credentials.version.as_deref().unwrap_or("2c"),
            "v3_configured": c.snmp.credentials.v3_username.is_some() },
        "display": { "timezone": c.display.timezone },
        "alert": c.alert,
        "retention": { "history_days": c.retention.history_days },
    })
    .to_string()
}

fn api_post_settings(
    body: &str,
    cfg: &Arc<Mutex<AppConfig>>,
    cfg_path: &std::path::Path,
) -> String {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(body) else {
        return r#"{"error":"invalid JSON"}"#.into();
    };
    let Ok(mut guard) = cfg.lock() else {
        return r#"{"error":"lock failed"}"#.to_string();
    };
    let mut updated = guard.clone();
    let mut alert_fields = serde_json::Map::new();
    for (key, value) in fields {
        match key.as_str() {
            "snmp_credentials" => {
                let Ok(mut credentials) =
                    serde_json::from_value::<crate::snmp::credentials::SnmpCredentials>(value)
                else {
                    return r#"{"error":"invalid SNMP credentials (contents redacted)"}"#.into();
                };
                if let Err(error) = credentials.normalize() {
                    return serde_json::json!({"error":error.to_string()}).to_string();
                }
                let resolved = credentials.resolve(&updated.snmp, "");
                if let Err(error) = resolved.validate_resolved() {
                    return serde_json::json!({"error":error.to_string()}).to_string();
                }
                if let Some(community) = credentials.community.clone() {
                    updated.snmp.default_community = community;
                }
                updated.snmp.credentials = resolved;
                updated.snmp.credentials.community = None;
            }
            "interval_seconds" => match value.as_u64() {
                Some(interval) if (5..=600).contains(&interval) => {
                    updated.polling.interval_seconds = interval
                }
                _ => return r#"{"error":"interval_seconds must be 5-600"}"#.into(),
            },
            "default_community" => match value.as_str() {
                Some("") => {}
                Some(crate::crypto::MASK) => {
                    return r#"{"error":"masked credentials cannot be saved"}"#.into();
                }
                Some(community) if !community.is_empty() => {
                    updated.snmp.default_community = community.into()
                }
                _ => return r#"{"error":"invalid community"}"#.into(),
            },
            "timezone" => match value.as_str().map(str::to_lowercase) {
                Some(timezone) if timezone == "utc" || timezone == "jst" => {
                    updated.display.timezone = timezone
                }
                _ => return r#"{"error":"timezone must be utc or jst"}"#.into(),
            },
            "history_days" => match value.as_u64() {
                Some(days) if (1..=u32::MAX as u64).contains(&days) => {
                    updated.retention.history_days = days as u32
                }
                _ => return r#"{"error":"history_days must be >= 1"}"#.into(),
            },
            _ => {
                alert_fields.insert(key, value);
            }
        }
    }
    if let Err(error) = update_alert_fields(&mut updated.alert, alert_fields) {
        return serde_json::json!({"error": error}).to_string();
    }
    if let Err(e) = persist_config(&updated, cfg_path) {
        return format!(
            r#"{{"error":"failed to write config: {}"}}"#,
            escape_json(&e)
        );
    }
    *guard = updated;
    r#"{"ok":true}"#.to_string()
}

fn update_alert_fields(
    alert: &mut crate::config::AlertConfig,
    fields: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let legacy_error_rate = if !fields.contains_key("error_rate") {
        fields
            .get("error_rate_threshold")
            .and_then(serde_json::Value::as_f64)
    } else {
        None
    };
    let mut merged = serde_json::to_value(&*alert).map_err(|error| error.to_string())?;
    let object = merged.as_object_mut().ok_or("invalid alert config")?;
    for (key, value) in fields {
        if !object.contains_key(&key) {
            return Err(format!("unsupported field: {key}"));
        }
        if matches!(key.as_str(), "cpu" | "memory" | "bandwidth" | "error_rate") {
            let thresholds: crate::alert::rules::MetricThresholds =
                serde_json::from_value(value.clone())
                    .map_err(|_| format!("invalid {key} thresholds"))?;
            if !thresholds.validate() {
                return Err(format!("{key}: 0 < Warning < Critical <= 100 (%)"));
            }
        }
        object.insert(key, value);
    }
    let mut updated: crate::config::AlertConfig =
        serde_json::from_value(merged).map_err(|error| error.to_string())?;
    if updated.spike_threshold == 0
        || !(0.0..=1.0).contains(&updated.error_rate_threshold)
        || updated.health_warning_threshold > 100
        || updated.health_warning_threshold <= updated.health_critical_threshold
    {
        return Err("invalid spike or display thresholds".into());
    }
    if let Some(rate) = legacy_error_rate {
        updated.error_rate = crate::alert::rules::MetricThresholds {
            warning: rate * 100.0,
            critical: (rate * 200.0).min(100.0),
        };
        if !updated.error_rate.validate() {
            return Err("invalid legacy error rate".into());
        }
    }
    updated.error_rate_threshold = updated.error_rate.warning / 100.0;
    *alert = updated;
    Ok(())
}

fn api_alert_thresholds(cfg: &Arc<Mutex<AppConfig>>) -> String {
    let Ok(config) = cfg.lock() else {
        return r#"{"error":"lock failed"}"#.into();
    };
    serde_json::to_string(&config.alert).unwrap_or_default()
}

fn api_post_alert_thresholds(
    body: &str,
    cfg: &Arc<Mutex<AppConfig>>,
    path: &std::path::Path,
) -> String {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_str::<serde_json::Value>(body)
    else {
        return r#"{"error":"invalid JSON"}"#.into();
    };
    if fields.is_empty() {
        return r#"{"error":"unsupported field"}"#.into();
    }
    let Ok(mut guard) = cfg.lock() else {
        return r#"{"error":"lock failed"}"#.into();
    };
    let mut updated = guard.clone();
    if let Err(error) = update_alert_fields(&mut updated.alert, fields) {
        return serde_json::json!({"error": error}).to_string();
    }
    if let Err(error) = persist_config(&updated, path) {
        return serde_json::json!({"error":error}).to_string();
    }
    *guard = updated;
    r#"{"ok":true}"#.into()
}

fn probe_snmp_config(
    body: &str,
    repo: &Repository,
    global: &crate::config::SnmpConfig,
) -> Result<(String, crate::config::SnmpConfig), AppError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Probe {
        ip: String,
        #[serde(default)]
        community: String,
    }
    let request: Probe = serde_json::from_str(body)
        .map_err(|_| AppError::Validation("invalid SNMP probe request".into()))?;
    let ip = request
        .ip
        .trim()
        .parse::<std::net::IpAddr>()
        .map_err(|_| AppError::Validation("enter a valid IP address".into()))?
        .to_string();
    let config = if request.community.trim().is_empty() {
        let device = repo.find_device_by_ip(&ip)?;
        repo.resolved_snmp_config(
            &ip,
            global,
            device
                .as_ref()
                .map_or("", |device| device.community.as_str()),
        )?
    } else {
        let mut credentials = crate::snmp::credentials::SnmpCredentials {
            version: Some("2c".into()),
            community: Some(request.community),
            ..Default::default()
        };
        credentials.normalize()?;
        let mut config = global.clone();
        config.credentials = credentials.resolve(global, "");
        config.default_community = config.credentials.community.clone().unwrap_or_default();
        config
    };
    Ok((ip, config))
}

fn api_probe_sysobjectid(
    body: &str,
    repo: &Arc<Mutex<Repository>>,
    cfg: &Arc<Mutex<AppConfig>>,
) -> (&'static str, String) {
    let result = (|| {
        let global = cfg
            .lock()
            .map_err(|_| AppError::Config("configuration lock failed".into()))?
            .snmp
            .clone();
        let (ip, config) = {
            let repository = repo
                .lock()
                .map_err(|_| AppError::Database("repository lock failed".into()))?;
            probe_snmp_config(body, &repository, &global)?
        };
        let device = DeviceConfig::new(&ip, "");
        let client = SnmpClient::with_snmp_config(config.default_community.clone(), config);
        let (oid, name) = client.probe_identity(&device)?;
        repo.lock()
            .map_err(|_| AppError::Database("repository lock failed".into()))?
            .save_device_sys_object_id(&ip, &oid)?;
        Ok(serde_json::json!({"sys_object_id": oid, "sys_name": name}))
    })();
    match result {
        Ok(data) => (
            "200 OK",
            serde_json::json!({"ok": true, "data": data}).to_string(),
        ),
        Err(error) => {
            tracing::warn!(%error, "SNMP identity probe failed");
            let status = match error {
                AppError::Validation(_) => "400 Bad Request",
                _ => "500 Internal Server Error",
            };
            (
                status,
                serde_json::json!({"ok": false, "error": error.to_string()}).to_string(),
            )
        }
    }
}

fn definitions_response(result: Result<serde_json::Value, AppError>) -> String {
    match result {
        Ok(value) => serde_json::json!({"ok": true, "data": value}).to_string(),
        Err(error) => {
            tracing::warn!(%error, "SNMP definition operation failed");
            serde_json::json!({"error": error.to_string()}).to_string()
        }
    }
}

fn api_convert_definition(body: &str) -> String {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Conversion {
        toml: Option<String>,
        document: Option<serde_json::Value>,
    }
    let result = (|| {
        use crate::snmp::management::{document, export_document};
        let input: Conversion =
            serde_json::from_str(body).map_err(|error| AppError::Validation(error.to_string()))?;
        match (input.toml, input.document) {
            (Some(text), None) => {
                let template: crate::snmp::VendorOidTemplate = toml::from_str(&text)?;
                Ok(serde_json::json!({"document": document(&template)?}))
            }
            (None, Some(value)) => Ok(serde_json::json!({"toml": export_document(&value)?})),
            _ => Err(AppError::Validation(
                "supply either toml or document".into(),
            )),
        }
    })();
    definitions_response(result)
}

fn persist_config(c: &AppConfig, cfg_path: &std::path::Path) -> Result<(), String> {
    AppConfig::verify_stored_key(cfg_path).map_err(|error| error.to_string())?;
    // [notifier] や [license] など、AppConfig が管理しないセクションを壊さないようマージ保存する。
    let mut root: toml::value::Table = match std::fs::read_to_string(cfg_path) {
        Ok(content) => content
            .parse::<toml::Table>()
            .map_err(|_| "invalid configuration TOML (contents redacted)".to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error.to_string()),
    };
    let encrypted = root
        .get("snmp")
        .and_then(|snmp| snmp.get("default_community"))
        .and_then(toml::Value::as_str)
        .is_some_and(|value| value.starts_with("tpenc:"));
    let parent = cfg_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let key =
        crate::crypto::MasterKey::load(parent, !encrypted).map_err(|error| error.to_string())?;
    if let Some(value) = root
        .get("snmp")
        .and_then(|snmp| snmp.get("default_community"))
        .and_then(toml::Value::as_str)
        && value.starts_with("tpenc:")
    {
        key.decrypt(value, crate::config::CONFIG_SECRET_CONTEXT)
            .map_err(|error| error.to_string())?;
    }
    let envelope = key
        .encrypt(
            c.snmp.default_community.as_bytes(),
            crate::config::CONFIG_SECRET_CONTEXT,
        )
        .map_err(|error| error.to_string())?;

    fn section<'a>(root: &'a mut toml::value::Table, name: &str) -> &'a mut toml::value::Table {
        let entry = root
            .entry(name.to_string())
            .or_insert_with(|| toml::Value::Table(toml::value::Table::new()));
        if !entry.is_table() {
            *entry = toml::Value::Table(toml::value::Table::new());
        }
        entry.as_table_mut().expect("section is a table")
    }

    let polling = section(&mut root, "polling");
    polling.insert(
        "interval_seconds".to_string(),
        toml::Value::Integer(c.polling.interval_seconds as i64),
    );

    let snmp = section(&mut root, "snmp");
    let credentials = zeroize::Zeroizing::new(
        serde_json::to_string(&c.snmp.credentials)
            .map_err(|_| "credential serialization failed".to_string())?,
    );
    snmp.remove("credentials");
    snmp.insert(
        "credentials_encrypted".into(),
        toml::Value::String(
            key.encrypt(
                credentials.as_bytes(),
                b"TracePulse/config/snmp/credentials",
            )
            .map_err(|error| error.to_string())?,
        ),
    );
    snmp.insert(
        "default_community".to_string(),
        toml::Value::String(envelope),
    );
    snmp.insert(
        "cpu_oid_override".to_string(),
        toml::Value::String(c.snmp.cpu_oid_override.clone()),
    );
    snmp.insert(
        "memory_oid_override".to_string(),
        toml::Value::String(c.snmp.memory_oid_override.clone()),
    );
    snmp.insert(
        "hardware_oid_overrides".to_string(),
        toml::Value::Array(
            c.snmp
                .hardware_oid_overrides
                .iter()
                .map(|v| toml::Value::String(v.clone()))
                .collect(),
        ),
    );

    let display = section(&mut root, "display");
    display.insert(
        "timezone".to_string(),
        toml::Value::String(c.display.timezone.clone()),
    );

    let alert = section(&mut root, "alert");
    for (name, thresholds) in [
        ("cpu", &c.alert.cpu),
        ("memory", &c.alert.memory),
        ("bandwidth", &c.alert.bandwidth),
        ("error_rate", &c.alert.error_rate),
    ] {
        alert.insert(
            name.to_string(),
            toml::Value::try_from(thresholds).map_err(|error| error.to_string())?,
        );
    }
    alert.insert(
        "error_rate_threshold".to_string(),
        toml::Value::Float(c.alert.error_rate_threshold),
    );
    alert.insert(
        "spike_threshold".to_string(),
        toml::Value::Integer(c.alert.spike_threshold as i64),
    );
    alert.insert(
        "health_warning_threshold".to_string(),
        toml::Value::Integer(c.alert.health_warning_threshold as i64),
    );
    alert.insert(
        "health_critical_threshold".to_string(),
        toml::Value::Integer(c.alert.health_critical_threshold as i64),
    );

    let retention = section(&mut root, "retention");
    retention.insert(
        "history_days".to_string(),
        toml::Value::Integer(c.retention.history_days as i64),
    );

    let toml_content = toml::to_string_pretty(&root).map_err(|e| e.to_string())?;
    crate::crypto::write_private_atomic(cfg_path, toml_content.as_bytes())
        .map_err(|error| error.to_string())
}

fn extract_interface_from_alert(alert_type: &str, details: &str) -> String {
    if alert_type != "interface_error_spike" {
        return String::new();
    }

    let Some(rest) = details.strip_prefix("Interface ") else {
        return String::new();
    };
    let Some(end) = rest.find(" spiked") else {
        return String::new();
    };
    rest[..end].to_string()
}

/// POST /api/discovery/scan
/// Body: cidr=...&community=...&max_hosts=...
/// Returns immediately with {"job_id":"..."} then caller polls GET /api/discovery/scan/<id>
fn api_scan_start(body: &str, jobs: JobStore, limits: WebLimits) -> String {
    let params = parse_form(body);
    let cidr = params.get("cidr").cloned().unwrap_or_default();
    let community = params
        .get("community")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| "public".to_string());
    // max_hosts is calculated by the client from the requested CIDRs.
    let max_hosts: usize = params
        .get("max_hosts")
        .and_then(|s| s.parse().ok())
        .unwrap_or(65534);

    if cidr.is_empty() {
        return r#"{"error":"cidr is required"}"#.to_string();
    }

    let hosts = match enumerate_discovery_hosts(&cidr, limits) {
        Ok(hosts) => hosts,
        Err(err) => return format!(r#"{{"error":"{}"}}"#, escape_json(&err.to_string())),
    };
    let host_count = hosts.len().min(max_hosts);

    let job_id = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );

    // Register job as Running
    {
        let mut store = jobs.lock().unwrap();
        store.insert(job_id.clone(), ScanJob::new(host_count));
        // Evict old jobs (keep at most 16)
        if store.len() > 16
            && let Some(oldest) = store.keys().min_by_key(|k| store[*k].started_at).cloned()
        {
            store.remove(&oldest);
        }
    }

    // Spawn background scan thread
    let job_id_thread = job_id.clone();
    std::thread::spawn(move || {
        run_scan_job(job_id_thread, cidr, community, max_hosts, jobs, limits);
    });

    format!(r#"{{"job_id":"{job_id}","total":{host_count}}}"#)
}

fn run_scan_job(
    job_id: String,
    cidr: String,
    community: String,
    max_hosts: usize,
    jobs: JobStore,
    limits: WebLimits,
) {
    use crate::snmp::SnmpClient;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CONCURRENCY: usize = 64;

    let hosts = match enumerate_discovery_hosts(&cidr, limits) {
        Ok(h) => h,
        Err(err) => {
            if let Ok(mut store) = jobs.lock()
                && let Some(job) = store.get_mut(&job_id)
            {
                job.state = ScanState::Error(err.to_string());
            }
            return;
        }
    };

    let hosts: Vec<_> = hosts.into_iter().take(max_hosts).collect();
    let total = hosts.len();

    // 進捗カウンターをスレッド間共有
    let scanned_counter = Arc::new(AtomicUsize::new(0));

    // ホストリストをチャンクに分割して並列スレッドで処理
    let chunk_size = (total + CONCURRENCY - 1).max(1) / CONCURRENCY.min(total.max(1));
    let chunks: Vec<Vec<_>> = hosts.chunks(chunk_size).map(|c| c.to_vec()).collect();

    let mut handles = Vec::new();

    for chunk in chunks {
        let job_id2 = job_id.clone();
        let community2 = community.clone();
        let jobs2 = Arc::clone(&jobs);
        let counter2 = Arc::clone(&scanned_counter);

        let handle = std::thread::spawn(move || {
            let client = SnmpClient::new(&community2);
            for ip in chunk {
                let mut device = DeviceConfig::new(ip.to_string(), &community2);
                let probe = client.probe_device(&device).or_else(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    client.probe_device_once(&device, std::time::Duration::from_secs(2))
                });
                if let Ok(sys_name) = probe {
                    device.name = sys_name;
                    device.status = "online".to_string();
                    if let Ok(mut store) = jobs2.lock()
                        && let Some(job) = store.get_mut(&job_id2)
                    {
                        job.found.push(device);
                    }
                }
                let done = counter2.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut store) = jobs2.lock()
                    && let Some(job) = store.get_mut(&job_id2)
                {
                    job.scanned = done;
                }
            }
        });
        handles.push(handle);
    }

    // 全スレッド完了を待つ
    for h in handles {
        let _ = h.join();
    }

    // Mark done
    if let Ok(mut store) = jobs.lock()
        && let Some(job) = store.get_mut(&job_id)
    {
        job.scanned = total;
        job.state = ScanState::Done;
    }
}

fn enumerate_discovery_hosts(
    cidr_input: &str,
    limits: WebLimits,
) -> Result<Vec<std::net::Ipv4Addr>, AppError> {
    let cidrs = cidr_input
        .split(',')
        .map(str::trim)
        .filter(|cidr| !cidr.is_empty())
        .collect::<Vec<_>>();

    if cidrs.is_empty() {
        return Err(AppError::Validation("cidr is required".to_string()));
    }
    if limits
        .max_discovery_cidrs
        .is_some_and(|limit| cidrs.len() > limit)
    {
        return Err(AppError::Validation(
            "too many CIDR ranges requested".to_string(),
        ));
    }

    let mut hosts = Vec::new();
    for cidr in cidrs {
        if limits.max_discovery_cidrs.is_some() {
            crate::device::discovery::validate_community_scan_range(cidr)?;
        }
        hosts.extend(crate::device::discovery::enumerate_cidr_hosts(cidr)?);
    }

    hosts.sort();
    hosts.dedup();
    Ok(hosts)
}

/// GET /api/discovery/scan/<job_id>
fn api_scan_status(job_id: &str, jobs: &JobStore) -> String {
    let store = match jobs.lock() {
        Ok(s) => s,
        Err(_) => return r#"{"error":"internal lock error"}"#.to_string(),
    };

    let Some(job) = store.get(job_id) else {
        return r#"{"error":"job not found"}"#.to_string();
    };

    let elapsed = job.started_at.elapsed().as_secs();

    match &job.state {
        ScanState::Running => {
            format!(
                r#"{{"status":"running","scanned":{},"total":{},"elapsed":{elapsed}}}"#,
                job.scanned, job.total
            )
        }
        ScanState::Done => {
            let items: Vec<String> = job
                .found
                .iter()
                .map(|d| {
                    format!(
                        r#"{{"ip":"{}","name":"{}","status":"{}","community_configured":true}}"#,
                        escape_json(&d.ip),
                        escape_json(&d.name),
                        escape_json(&d.status),
                    )
                })
                .collect();
            format!(
                r#"{{"status":"done","scanned":{},"total":{},"elapsed":{elapsed},"devices":[{}]}}"#,
                job.scanned,
                job.total,
                items.join(",")
            )
        }
        ScanState::Error(msg) => {
            format!(
                r#"{{"status":"error","elapsed":{elapsed},"error":"{}"}}"#,
                escape_json(msg)
            )
        }
    }
}

fn api_discovery_topology(
    body: &str,
    cfg: &Arc<Mutex<AppConfig>>,
    repo: &Arc<Mutex<Repository>>,
    limits: WebLimits,
) -> String {
    let params = parse_form(body);
    let seed_ip = params.get("seed_ip").cloned().unwrap_or_default();
    if seed_ip.trim().is_empty() {
        return r#"{"error":"seed_ip is required"}"#.to_string();
    }

    let default_community = cfg
        .lock()
        .map(|c| c.snmp.default_community.clone())
        .unwrap_or_else(|_| "public".to_string());
    let community = params
        .get("community")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or(default_community);

    match discover_topology_once(&seed_ip, &community) {
        Ok(mut report) => {
            enrich_topology_nodes(&mut report, repo);
            annotate_edge_health(&mut report);
            report.apply_node_limit(limits);
            report.to_json()
        }
        Err(err) => format!(r#"{{"error":"{}"}}"#, escape_json(&err.to_string())),
    }
}

/// LLDP と CDP が同一物理リンクを重複検知した場合、対向ポート名が一致するものを1本へ統合する。
/// 統合しないと同一座標に2本の線・ラベルが重なって描画され、文字が二重に潰れて見える。
fn merge_duplicate_edges(edges: Vec<WebTopologyEdge>) -> Vec<WebTopologyEdge> {
    let mut merged: Vec<WebTopologyEdge> = Vec::new();
    for edge in edges {
        let remote_port = edge.remote_port.as_deref().unwrap_or("").trim().to_string();
        let duplicate = if remote_port.is_empty() {
            None
        } else {
            merged.iter_mut().find(|candidate| {
                candidate.target == edge.target
                    && candidate.remote_port.as_deref().unwrap_or("").trim() == remote_port
            })
        };

        match duplicate {
            Some(candidate) => {
                if !candidate.protocol.split('+').any(|p| p == edge.protocol) {
                    candidate.protocol = format!("{}+{}", candidate.protocol, edge.protocol);
                }
                candidate.local_if_index = candidate.local_if_index.or(edge.local_if_index);
                candidate.local_port = candidate.local_port.clone().or(edge.local_port);
                candidate.remote_ip = candidate.remote_ip.clone().or(edge.remote_ip);
                candidate.remote_hostname =
                    candidate.remote_hostname.clone().or(edge.remote_hostname);
            }
            None => merged.push(edge),
        }
    }
    merged
}

fn discover_topology_once(seed_ip: &str, community: &str) -> Result<WebTopologyReport, AppError> {
    let client = SnmpClient::new(community);
    discover_topology_with_client(seed_ip, community, &client)
}

fn discover_topology_with_client(
    seed_ip: &str,
    community: &str,
    client: &SnmpClient,
) -> Result<WebTopologyReport, AppError> {
    let device = DeviceConfig::new(seed_ip.to_string(), community.to_string());
    let mut warnings = Vec::new();
    let mut edges = Vec::new();

    let options = WalkOptions::default();
    let cancellation = AtomicBool::new(false);
    let mut walk = |oid: &[u32], name: &str| {
        let outcome = client.walk_oid_reliable(&device, oid, &options, &cancellation);
        if outcome.status != ReliableWalkStatus::Complete {
            warnings.push(format!(
                "{name} walk failed: {:?} ({:?})",
                outcome.status, outcome.reason
            ));
        }
        outcome.varbinds
    };
    let mut interfaces = walk(&topology::IF_NAME, "ifName");
    let local_if_names = parse_if_names(&interfaces);
    for (oid, name) in [
        (topology::IF_DESCR.as_slice(), "ifDescr"),
        (topology::IF_ALIAS.as_slice(), "ifAlias"),
        (topology::IF_PHYS_ADDRESS.as_slice(), "ifPhysAddress"),
    ] {
        interfaces.extend(walk(oid, name));
    }
    let local_ports = walk(&topology::LLDP_LOC_PORT_TABLE, "LLDP local port");
    let remote_rows = walk(&topology::LLDP_REM_TABLE, "LLDP");
    let management_addresses = walk(&topology::LLDP_REM_MAN_ADDR, "LLDP management address");
    edges.extend(parse_lldp_edges(
        seed_ip,
        &remote_rows,
        &management_addresses,
        &local_ports,
        &interfaces,
    ));
    let cdp_rows = walk(&topology::CDP_CACHE_TABLE, "CDP");
    edges.extend(parse_cdp_edges(seed_ip, &cdp_rows, &interfaces));

    for (position, edge) in edges.iter_mut().enumerate() {
        edge.id = format!("e{}", position);
        edge.local_port = edge
            .local_if_index
            .and_then(|if_index| local_if_names.get(&if_index).cloned());
        edge.target = remote_node_id(edge, position);
    }
    let edges = merge_duplicate_edges(edges);

    let mut report = WebTopologyReport {
        seed_ip: seed_ip.to_string(),
        nodes: Vec::new(),
        edges,
        warnings,
        total_nodes: 0,
        hidden_nodes: 0,
        node_limit: None,
    };
    report.rebuild_nodes(&local_if_names);
    Ok(report)
}

/// LLDP/CDP で対向 IP が取れない隣接も 1 ノードとして描画できるよう ID を割り当てる。
fn remote_node_id(edge: &WebTopologyEdge, position: usize) -> String {
    if let Some(ip) = edge.remote_ip.as_ref().filter(|ip| !ip.trim().is_empty()) {
        return ip.clone();
    }
    if let Some(hostname) = edge
        .remote_hostname
        .as_ref()
        .filter(|name| !name.trim().is_empty())
    {
        return format!("name:{hostname}");
    }
    format!("unknown:{position}")
}

fn parse_if_names(varbinds: &[crate::snmp::SnmpVarBind]) -> BTreeMap<i64, String> {
    let mut names = BTreeMap::new();
    for varbind in varbinds {
        let Some(suffix) = varbind.index_suffix(&topology::IF_NAME) else {
            continue;
        };
        let Some(if_index) = suffix.first().map(|value| i64::from(*value)) else {
            continue;
        };
        if let Some(name) = varbind.value.as_string() {
            names.insert(if_index, name);
        }
    }
    names
}

/// 登録済みデバイスの状態と最新インターフェース情報をノードへ反映する。
fn enrich_topology_nodes(report: &mut WebTopologyReport, repo: &Arc<Mutex<Repository>>) {
    let Ok(repo) = repo.lock() else {
        return;
    };
    let devices = repo.list_devices().unwrap_or_default();

    for node in report.nodes.iter_mut() {
        if node.ip.trim().is_empty() {
            let Some(hostname) = node.hostname.as_deref() else {
                continue;
            };
            let hostname = hostname.trim().trim_end_matches('.');
            if hostname.is_empty() {
                continue;
            }
            let exact_matches: Vec<_> = devices
                .iter()
                .filter(|device| {
                    device
                        .name
                        .trim()
                        .trim_end_matches('.')
                        .eq_ignore_ascii_case(hostname)
                })
                .collect();
            let candidates = if exact_matches.is_empty() {
                let short_name = hostname.split('.').next().unwrap_or_default();
                if short_name.is_empty() {
                    continue;
                }
                devices
                    .iter()
                    .filter(|device| {
                        device
                            .name
                            .trim()
                            .split('.')
                            .next()
                            .unwrap_or_default()
                            .eq_ignore_ascii_case(short_name)
                    })
                    .collect::<Vec<_>>()
            } else {
                exact_matches
            };
            let [device] = candidates.as_slice() else {
                continue;
            };
            node.ip = device.ip.clone();
        }
        let Ok(Some(device)) = repo.find_device_by_ip(&node.ip) else {
            continue;
        };
        node.status = device.status.clone();
        if node.hostname.is_none() && !device.name.trim().is_empty() {
            node.hostname = Some(device.name.clone());
        }
        if matches!(
            device.device_type.to_ascii_lowercase().as_str(),
            "switch" | "router" | "firewall"
        ) {
            node.kind = "switch";
        }
        if let Some(device_id) = device.id
            && let Ok(samples) = repo.get_latest_interfaces(device_id)
        {
            let deltas = repo
                .get_interface_port_deltas(device_id)
                .unwrap_or_default();
            node.interfaces = samples
                .into_iter()
                .map(|sample| {
                    let delta = deltas.get(&sample.if_index).copied().unwrap_or_default();
                    let (health_status, alerts) = evaluate_port_health(&delta);
                    WebTopologyInterface {
                        if_index: Some(i64::from(sample.if_index)),
                        if_name: sample.if_name,
                        link_status: sample.link_status,
                        metrics: delta,
                        health_status,
                        alerts,
                    }
                })
                .collect();
        }
    }
}

/// エラー種別ごとの障害判定しきい値（CRC エラーはこの件数以上で Critical）。
const PORT_ERROR_CRITICAL_THRESHOLD: u64 = 50;

/// SNMP エラーカウンター差分から3パターンの障害を判定する。
/// 1) L1 物理障害（CRC/フレームエラー） 2) L2 Duplex ミスマッチ（Late Collision） 3) 輻輳（バッファ溢れ）
fn evaluate_port_health(delta: &InterfacePortDelta) -> (String, Vec<String>) {
    let mut alerts = Vec::new();
    let mut critical = false;

    if delta.in_errors_delta > 0 {
        alerts.push("L1 Physical Error (CRC/Frame Error)".to_string());
        if delta.in_errors_delta >= PORT_ERROR_CRITICAL_THRESHOLD {
            critical = true;
        }
    }
    if delta.late_collisions_delta > 0 {
        alerts.push("Duplex Mismatch / Late Collision".to_string());
    }
    if delta.in_discards_delta > 0 || delta.out_discards_delta > 0 {
        alerts.push("Buffer Overflow / Congestion (Packet Discards)".to_string());
    }

    let status = if critical {
        "Critical"
    } else if !alerts.is_empty() {
        "Warning"
    } else {
        "Healthy"
    };

    (status.to_string(), alerts)
}

/// エッジのローカル側ポートの健全性を、対応するソースノードのインターフェース情報から反映する。
fn annotate_edge_health(report: &mut WebTopologyReport) {
    for edge in report.edges.iter_mut() {
        let Some(local_if_index) = edge.local_if_index else {
            continue;
        };
        let Some(source_node) = report.nodes.iter().find(|node| node.id == edge.source) else {
            continue;
        };
        let Some(iface) = source_node
            .interfaces
            .iter()
            .find(|iface| iface.if_index == Some(local_if_index))
        else {
            continue;
        };
        if iface.health_status != "Healthy" {
            edge.health_status = Some(iface.health_status.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebTopologyReport {
    seed_ip: String,
    nodes: Vec<WebTopologyNode>,
    edges: Vec<WebTopologyEdge>,
    warnings: Vec<String>,
    total_nodes: usize,
    hidden_nodes: usize,
    node_limit: Option<usize>,
}

impl WebTopologyReport {
    /// エッジ集合からノード一覧を再構築する。シード機器を先頭に固定する。
    fn rebuild_nodes(&mut self, local_if_names: &BTreeMap<i64, String>) {
        let mut nodes: Vec<WebTopologyNode> = vec![WebTopologyNode {
            id: self.seed_ip.clone(),
            ip: self.seed_ip.clone(),
            hostname: None,
            kind: "switch",
            status: "unknown".to_string(),
            is_seed: true,
            interfaces: local_if_names
                .iter()
                .map(|(if_index, if_name)| WebTopologyInterface {
                    if_index: Some(*if_index),
                    if_name: if_name.clone(),
                    link_status: "unknown".to_string(),
                    metrics: InterfacePortDelta::default(),
                    health_status: "Healthy".to_string(),
                    alerts: Vec::new(),
                })
                .collect(),
        }];

        let mut degrees: HashMap<String, usize> = HashMap::new();
        for edge in &self.edges {
            *degrees.entry(edge.target.clone()).or_insert(0) += 1;
            if !nodes.iter().any(|node| node.id == edge.target) {
                nodes.push(WebTopologyNode {
                    id: edge.target.clone(),
                    ip: edge.remote_ip.clone().unwrap_or_default(),
                    hostname: edge.remote_hostname.clone(),
                    kind: "endpoint",
                    status: "unknown".to_string(),
                    is_seed: false,
                    interfaces: Vec::new(),
                });
            }
        }

        for node in nodes.iter_mut().filter(|node| !node.is_seed) {
            if degrees.get(&node.id).copied().unwrap_or(0) >= 2 {
                node.kind = "switch";
            }
        }

        self.total_nodes = nodes.len();
        self.nodes = nodes;
    }

    fn apply_node_limit(&mut self, limits: WebLimits) {
        let limit = limits.effective_max_devices();
        self.node_limit = Some(limit);
        if self.nodes.len() <= limit {
            self.hidden_nodes = 0;
            return;
        }

        self.hidden_nodes = self.nodes.len() - limit;
        self.nodes.truncate(limit);
        let visible: std::collections::HashSet<String> =
            self.nodes.iter().map(|node| node.id.clone()).collect();
        self.edges
            .retain(|edge| visible.contains(&edge.source) && visible.contains(&edge.target));
    }

    fn to_json(&self) -> String {
        let nodes = self
            .nodes
            .iter()
            .map(WebTopologyNode::to_json)
            .collect::<Vec<_>>()
            .join(",");
        let edges = self
            .edges
            .iter()
            .map(WebTopologyEdge::to_json)
            .collect::<Vec<_>>()
            .join(",");
        let warnings = self
            .warnings
            .iter()
            .map(|warning| format!(r#""{}""#, escape_json(warning)))
            .collect::<Vec<_>>()
            .join(",");

        format!(
            r#"{{"seed_ip":"{}","edition":"{}","node_limit":{},"total_nodes":{},"hidden_nodes":{},"nodes":[{}],"edges":[{}],"warnings":[{}]}}"#,
            escape_json(&self.seed_ip),
            "configured",
            self.node_limit
                .map(|limit| limit.to_string())
                .unwrap_or_else(|| "null".to_string()),
            self.total_nodes,
            self.hidden_nodes,
            nodes,
            edges,
            warnings
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebTopologyInterface {
    if_index: Option<i64>,
    if_name: String,
    link_status: String,
    metrics: InterfacePortDelta,
    health_status: String,
    alerts: Vec<String>,
}

impl WebTopologyInterface {
    fn to_json(&self) -> String {
        let alerts = self
            .alerts
            .iter()
            .map(|alert| format!(r#""{}""#, escape_json(alert)))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"if_index":{},"if_name":"{}","link_status":"{}","metrics":{{"in_errors_delta":{},"out_errors_delta":{},"in_discards_delta":{},"out_discards_delta":{},"late_collisions_delta":{}}},"health_status":"{}","alerts":[{}]}}"#,
            json_opt_i64(self.if_index),
            escape_json(&self.if_name),
            escape_json(&self.link_status),
            self.metrics.in_errors_delta,
            self.metrics.out_errors_delta,
            self.metrics.in_discards_delta,
            self.metrics.out_discards_delta,
            self.metrics.late_collisions_delta,
            escape_json(&self.health_status),
            alerts
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebTopologyNode {
    id: String,
    ip: String,
    hostname: Option<String>,
    kind: &'static str,
    status: String,
    is_seed: bool,
    interfaces: Vec<WebTopologyInterface>,
}

impl WebTopologyNode {
    fn to_json(&self) -> String {
        let interfaces = self
            .interfaces
            .iter()
            .map(WebTopologyInterface::to_json)
            .collect::<Vec<_>>()
            .join(",");

        format!(
            r#"{{"id":"{}","ip":"{}","hostname":"{}","label":"{}","kind":"{}","status":"{}","seed":{},"interfaces":[{}]}}"#,
            escape_json(&self.id),
            escape_json(&self.ip),
            escape_json(self.hostname.as_deref().unwrap_or("")),
            escape_json(self.label()),
            self.kind,
            escape_json(&self.status),
            self.is_seed,
            interfaces
        )
    }

    fn label(&self) -> &str {
        self.hostname
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .or(Some(self.ip.as_str()))
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(self.id.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebTopologyEdge {
    id: String,
    protocol: String,
    source: String,
    target: String,
    local_ip: String,
    local_if_index: Option<i64>,
    local_port: Option<String>,
    remote_ip: Option<String>,
    remote_hostname: Option<String>,
    remote_port: Option<String>,
    health_status: Option<String>,
}

impl WebTopologyEdge {
    fn to_json(&self) -> String {
        format!(
            r#"{{"id":"{}","protocol":"{}","source":"{}","target":"{}","label":"{}","local_ip":"{}","local_if_index":{},"local_port":"{}","remote_ip":"{}","remote_hostname":"{}","remote_port":"{}","health_status":"{}"}}"#,
            escape_json(&self.id),
            escape_json(&self.protocol),
            escape_json(&self.source),
            escape_json(&self.target),
            escape_json(&self.label()),
            escape_json(&self.local_ip),
            json_opt_i64(self.local_if_index),
            escape_json(self.local_port.as_deref().unwrap_or("")),
            escape_json(self.remote_ip.as_deref().unwrap_or("")),
            escape_json(self.remote_hostname.as_deref().unwrap_or("")),
            escape_json(self.remote_port.as_deref().unwrap_or("")),
            escape_json(self.health_status.as_deref().unwrap_or("Healthy")),
        )
    }

    /// 例: `Gi1/0/11 \u{2194} Gi1/0/23`
    fn label(&self) -> String {
        let local = self
            .local_port
            .clone()
            .or_else(|| self.local_if_index.map(|index| format!("if-{index}")))
            .unwrap_or_else(|| "?".to_string());
        let remote = self
            .remote_port
            .clone()
            .filter(|port| !port.trim().is_empty())
            .unwrap_or_else(|| "?".to_string());
        format!("{local} \u{2194} {remote}")
    }
}

fn json_opt_i64(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "null".to_string())
}

fn parse_lldp_edges(
    seed_ip: &str,
    remote_rows: &[crate::snmp::SnmpVarBind],
    management_addresses: &[crate::snmp::SnmpVarBind],
    local_ports: &[crate::snmp::SnmpVarBind],
    interfaces: &[crate::snmp::SnmpVarBind],
) -> Vec<WebTopologyEdge> {
    topology::normalize_lldp_neighbors(remote_rows, management_addresses, local_ports, interfaces)
        .into_iter()
        .map(|neighbor| topology_edge(seed_ip, neighbor))
        .collect()
}

fn parse_cdp_edges(
    seed_ip: &str,
    varbinds: &[crate::snmp::SnmpVarBind],
    interfaces: &[crate::snmp::SnmpVarBind],
) -> Vec<WebTopologyEdge> {
    topology::normalize_cdp_neighbors(varbinds, interfaces)
        .into_iter()
        .map(|neighbor| topology_edge(seed_ip, neighbor))
        .collect()
}

fn topology_edge(seed_ip: &str, neighbor: NormalizedNeighbor) -> WebTopologyEdge {
    WebTopologyEdge {
        id: String::new(),
        protocol: match neighbor.protocol {
            NormalizedTopologyProtocol::Lldp => "LLDP",
            NormalizedTopologyProtocol::Cdp => "CDP",
        }
        .to_string(),
        source: seed_ip.to_string(),
        target: String::new(),
        local_ip: seed_ip.to_string(),
        local_if_index: neighbor.local_port_if_index.map(i64::from),
        local_port: neighbor.local_port_name,
        remote_ip: neighbor.remote_ip.map(|ip| ip.to_string()),
        remote_hostname: neighbor.remote_hostname.or_else(|| {
            neighbor
                .remote_chassis_id
                .as_ref()
                .map(topology::display_binary_identifier)
        }),
        remote_port: neighbor
            .remote_port_id
            .as_deref()
            .map(|bytes| topology::display_port_id(bytes, neighbor.remote_port_subtype)),
        health_status: None,
    }
}

/// POST /api/discovery/register
fn api_register(body: &str, repo: &Arc<Mutex<Repository>>, limits: WebLimits) -> String {
    #[derive(serde::Deserialize)]
    struct CredentialsRegistration {
        ip: String,
        snmp_credentials: Option<crate::snmp::credentials::SnmpCredentials>,
    }
    let mut credentials = std::collections::HashMap::new();
    match serde_json::from_str::<Vec<CredentialsRegistration>>(body) {
        Ok(requests) => {
            for request in requests {
                if let Some(mut profile) = request.snmp_credentials {
                    if let Err(error) = profile.normalize() {
                        return serde_json::json!({"error":error.to_string()}).to_string();
                    }
                    credentials.insert(request.ip, profile);
                }
            }
        }
        Err(_) => {
            return r#"{"error":"invalid device registration JSON (contents redacted)"}"#.into();
        }
    }
    let devices = match parse_register_body(body) {
        Ok(devices) => devices,
        Err(error) => return serde_json::json!({"error":error.to_string()}).to_string(),
    };
    if devices.is_empty() {
        return r#"{"error":"no devices provided"}"#.to_string();
    }

    let Ok(repo) = repo.lock() else {
        return r#"{"error":"repository lock failed"}"#.to_string();
    };

    let current_count = match repo.list_devices() {
        Ok(devices) => devices.len(),
        Err(error) => {
            tracing::error!(%error, "Registration blocked because device credentials could not be read");
            return r#"{"error":"Device credentials could not be read"}"#.to_string();
        }
    };
    let node_limit = limits.effective_max_devices();
    let mut remaining_slots = node_limit.saturating_sub(current_count);

    let mut registered = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for mut device in devices {
        // Discovery で online を確認済みなので登録時に status を反映
        if device.status.is_empty() || device.status == "unknown" {
            device.status = "online".to_string();
        }
        let now = chrono::Utc::now().to_rfc3339();
        if device.last_seen_at.is_none() {
            device.last_seen_at = Some(now);
        }
        match repo.find_device_by_ip(&device.ip) {
            Ok(Some(_)) => skipped.push(device.ip.clone()),
            Ok(None) => {
                if remaining_slots == 0 {
                    errors.push(format!(
                        "{}: Device registration limit reached ({} nodes per instance)",
                        device.ip, node_limit
                    ));
                    continue;
                }
                match repo.register_device_with_credentials(&device, credentials.remove(&device.ip))
                {
                    Ok(_) => {
                        registered.push(device.ip.clone());
                        remaining_slots = remaining_slots.saturating_sub(1);
                    }
                    Err(err) => errors.push(format!("{}: {}", device.ip, err)),
                }
            }
            Err(err) => errors.push(format!("{}: {}", device.ip, err)),
        }
    }

    let reg_json: Vec<String> = registered
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();
    let skip_json: Vec<String> = skipped
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();
    let err_json: Vec<String> = errors
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();

    format!(
        r#"{{"registered":[{}],"skipped":[{}],"errors":[{}]}}"#,
        reg_json.join(","),
        skip_json.join(","),
        err_json.join(","),
    )
}

// ─── Pages ───────────────────────────────────────────────────────────────────

fn page_dashboard(
    repo: &Arc<Mutex<Repository>>,
    cfg: &Arc<Mutex<AppConfig>>,
    extension: Option<&dyn WebExtensionProvider>,
    redact: bool,
) -> String {
    let alert_config = cfg.lock().map(|c| c.alert.clone()).unwrap_or_default();
    let (devices, spikes_count, devices_json, recent_alerts, unacknowledged_alerts) = {
        if let Ok(r) = repo.lock() {
            let devs = match r.list_devices() {
                Ok(devices) => devices,
                Err(error) => {
                    tracing::error!(%error, "Dashboard blocked because device credentials could not be read");
                    return "<!doctype html><html><body><main><p role='alert'>Device credentials could not be read. Check the master key and database.</p></main></body></html>".to_string();
                }
            };
            let dashboard_data = match r.dashboard_device_data(&devs, alert_config.spike_threshold)
            {
                Ok(data) => data,
                Err(error) => {
                    tracing::warn!(%error, "Dashboard device metrics could not be read");
                    HashMap::new()
                }
            };
            let mut sc = 0usize;
            let json: Vec<String> = devs
                .iter()
                .map(|device| {
                    let data = device.id.and_then(|id| dashboard_data.get(&id));
                    let spike = data.is_some_and(|data| data.error_spike);
                    if spike {
                        sc += 1;
                    }
                    dashboard_device_json(device, data, redact, &alert_config)
                })
                .collect();
            let alerts = r.get_recent_alerts(10).unwrap_or_default();
            let unacknowledged = match r.count_unacknowledged_alerts() {
                Ok(count) => count,
                Err(error) => {
                    tracing::warn!(%error, "Dashboard alert count could not be read");
                    0
                }
            };
            (devs, sc, json, alerts, unacknowledged)
        } else {
            (vec![], 0, vec![], vec![], 0)
        }
    };

    let healthy = devices.iter().filter(|d| d.status == "online").count();
    let offline = devices.iter().filter(|d| d.status == "offline").count();
    let warning = devices.iter().filter(|d| d.status == "warning").count();
    let critical = devices.iter().filter(|d| d.status == "critical").count();
    let total = devices.len();

    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head>");
    html.push_str("<meta charset='utf-8'>");
    html.push_str("<meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str("<script src='/static/js/theme.js'></script>");
    html.push_str("<title>TracePulse \u{2013} Dashboard</title>");
    html.push_str(COMMON_CSS);
    html.push_str(DASHBOARD_CSS);
    if let Some(extension) = extension {
        html.push_str(&extension.dashboard_styles());
    }
    html.push_str("</head><body data-title-key='dashboard_title'>");
    html.push_str(&navigation_html(extension));
    html.push_str("<main><header class='dashboard-page-heading'><div><h1 data-i18n='dashboard_title'>Dashboard</h1><p data-i18n='dashboard_intro'>Monitor registered devices and recent alerts.</p></div><div class='dashboard-utilities'><span id='last-refreshed'></span><button id='dashboard-refresh' class='btn' type='button'><span data-i18n='dashboard_manual_refresh'>Refresh devices</span></button></div></header><div id='summary-cards' class='summary-cards'>");
    html.push_str(&format!(
        "<div class='card card-total is-active' data-kpi-status='all' role='button' tabindex='0'><div class='card-num'>{total}</div><div class='card-label' data-i18n='total'>Total</div></div>"
    ));
    html.push_str(&format!(
        "<div class='card card-online {}' data-kpi-status='online' role='button' tabindex='0'><div class='card-num'>{healthy}</div><div class='card-label' data-i18n='online'><span class='card-status-dot online-dot {}' aria-hidden='true'></span>Online</div></div>",
        if healthy > 0 { "is-active" } else { "is-zero" },
        if healthy > 0 { "dot-active" } else { "dot-zero" }
    ));
    html.push_str(&format!(
        "<div class='card card-warning {}' data-kpi-status='warning' role='button' tabindex='0'><div class='card-num'>{warning}</div><div class='card-label' data-i18n='warning'><span class='card-status-dot warning-dot {}' aria-hidden='true'></span>Warning</div></div>",
        if warning > 0 { "is-active" } else { "is-zero" },
        if warning > 0 { "dot-active" } else { "dot-zero" }
    ));
    html.push_str(&format!(
        "<div class='card card-critical {}' data-kpi-status='critical' role='button' tabindex='0'><div class='card-num'>{critical}</div><div class='card-label' data-i18n='dashboard_critical'><span class='card-status-dot critical-dot {}' aria-hidden='true'></span>Critical</div></div>",
        if critical > 0 { "is-active" } else { "is-zero" },
        if critical > 0 { "dot-active" } else { "dot-zero" }
    ));
    html.push_str(&format!(
        "<div class='card card-offline {}' data-kpi-status='offline' role='button' tabindex='0'><div class='card-num'>{offline}</div><div class='card-label' data-i18n='offline'><span class='card-status-dot offline-dot {}' aria-hidden='true'></span>Offline</div></div>",
        if offline > 0 { "is-active" } else { "is-zero" },
        if offline > 0 { "dot-active" } else { "dot-zero" }
    ));
    html.push_str(&format!(
        "<div class='card card-spike {}'><div class='card-num'>{spikes_count}</div><div class='card-label' data-i18n='error_spikes'><span class='card-status-dot spike-dot {}' aria-hidden='true'></span>Error Spikes</div></div>",
        if spikes_count > 0 { "is-active" } else { "is-zero" },
        if spikes_count > 0 { "dot-active" } else { "dot-zero" }
    ));
    html.push_str("</div>");
    if let Some(extension) = extension
        && let Some(markup) = extension.dashboard_html()
    {
        html.push_str(&markup);
    }
    html.push_str("<div class='dashboard-device-management'>");
    html.push_str(
        "<section id='device-attention' class='dashboard-attention' aria-live='polite'></section>",
    );
    html.push_str("<div class='dashboard-table-scroll' role='region' aria-labelledby='dashboard-table-title' tabindex='0'>");
    html.push_str("<h2 id='dashboard-table-title' class='sr-only' data-i18n='registered_devices'>Registered Devices</h2>");
    html.push_str("<table id='dash-table'><thead><tr>");
    html.push_str("<th id='th-ip'><button type='button' onclick='sortBy(\"ip\")'><span data-i18n='ip_address'>IP</span> <span class='sort-icon' id='sort-ip'></span></button></th>");
    html.push_str("<th id='th-display_name'><button type='button' onclick='sortBy(\"display_name\")'><span data-i18n='device_name'>Device Name</span> <span class='sort-icon' id='sort-display_name'></span></button></th>");
    html.push_str("<th id='th-name'><button type='button' onclick='sortBy(\"name\")'><span data-i18n='hostname'>Name</span> <span class='sort-icon' id='sort-name'></span></button></th>");
    html.push_str("<th id='th-tags'><button type='button' onclick='sortBy(\"tags\")'><span data-i18n='device_tags'>Tags</span> <span class='sort-icon' id='sort-tags'></span></button></th>");
    html.push_str("<th id='th-status'><button type='button' onclick='sortBy(\"status\")'><span data-i18n='status'>Status</span> <span class='sort-icon' id='sort-status'></span></button></th>");
    html.push_str("<th id='th-health_score'><button type='button' onclick='sortBy(\"health_score\")'><span data-i18n='health_score'>Health Score</span> <span class='sort-icon' id='sort-health_score'></span></button></th>");
    html.push_str("<th id='th-last_seen'><button type='button' onclick='sortBy(\"last_seen\")'><span data-i18n='time'>Last Seen</span> <span class='sort-icon' id='sort-last_seen'></span></button></th>");
    html.push_str("<th data-i18n='actions'>Actions</th>");
    html.push_str("</tr></thead><tbody id='dash-tbody'></tbody></table></div></div>");
    html.push_str(
        "<section class='detail-section dashboard-recent-alerts' style='margin-top:1.25rem'>",
    );
    html.push_str("<div class='recent-alerts-heading'><h2 data-i18n='recent_alerts_title'>Recent Alerts</h2><a href='/alerts' class='view-all-alerts'><span data-i18n='alerts_view_all'>View all \u{2192}</span>");
    let alert_count = match extension.map(|value| value.dashboard_unacknowledged_alerts()) {
        Some(Ok(Some(count))) => Some(count.to_string()),
        Some(Err(error)) => {
            tracing::error!(%error, "Dashboard alert count could not be read");
            Some("?".to_string())
        }
        _ => Some(unacknowledged_alerts.to_string()),
    };
    if let Some(count) = alert_count.filter(|count| count != "0") {
        html.push_str(&format!("<span class='alert-unacknowledged-badge'><span class='sr-only' data-i18n='alerts_unacknowledged'>Unacknowledged</span>{count}</span>"));
    }
    html.push_str("</a></div>");
    html.push_str("<div class='dashboard-alert-scroll' role='region' tabindex='0' aria-label='Recent alerts'><table id='alert-table'><thead><tr><th data-i18n='time'>Time</th><th data-i18n='hostname'>Device</th><th data-i18n='type'>Type</th><th data-i18n='severity'>Severity</th><th data-i18n='details'>Details</th></tr></thead><tbody>");
    if recent_alerts.is_empty() {
        html.push_str("<tr><td colspan='5' class='empty'>No alerts recorded</td></tr>");
    } else {
        for alert in recent_alerts {
            let cls = match alert.severity.as_str() {
                "critical" => "sev-critical",
                "warning" => "sev-warning",
                _ => "sev-info",
            };
            html.push_str(&format!(
              "<tr><td class='timestamp' data-timestamp='{}'>{}</td><td><a href='/device/{}'>{}</a></td><td>{}</td><td><span class='{}'>{}</span></td><td class='dashboard-alert-details' title=\"{}\">{}</td></tr>",
                escape_html(alert.created_at.as_deref().unwrap_or("")),
              escape_html(alert.created_at.as_deref().unwrap_or("")),
                escape_html(&alert.device_ip),
                escape_html(&alert.device_name),
                escape_html(&alert.alert_type),
                cls,
                escape_html(&alert.severity),
                escape_html(&alert.details),
                escape_html(&alert.details),
            ));
        }
    }
    html.push_str("</tbody></table></div></section>");
    html.push_str("</main>");
    html.push_str("<script>\nvar DEVICES = [");
    html.push_str(
        &devices_json
            .join(",")
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026"),
    );
    html.push_str("];\n");
    html.push_str("</script><script src='/static/js/i18n.js?v=2'></script><script src='/static/js/dashboard.js?v=2'></script>");
    if let Some(extension) = extension {
        html.push_str(&extension.dashboard_scripts());
    }
    html.push_str("</body></html>");
    html
}

fn page_alerts(extension: Option<&dyn WebExtensionProvider>) -> String {
    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head><meta charset='utf-8'><meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str(
        "<script src='/static/js/theme.js'></script><title>TracePulse – Alert History</title>",
    );
    html.push_str(COMMON_CSS);
    html.push_str(ALERTS_CSS);
    if let Some(extension) = extension {
        html.push_str(&extension.alerts_styles());
    }
    html.push_str("</head><body data-title-key='alerts_title'>");
    html.push_str(&navigation_html(extension));
    html.push_str("<main><h1 data-i18n='alerts_title'>Alert History</h1><section id='alerts-page' class='alerts-page' aria-live='polite'><p data-i18n='alerts_loading'>Loading alerts…</p></section></main>");
    html.push_str("<script src='/static/js/i18n.js'></script><script src='/static/js/alerts.js'></script></body></html>");
    html
}

fn page_snmp_definitions(extension: Option<&dyn WebExtensionProvider>) -> String {
    format!(
        "{HTML_DOCTYPE}<html lang='en'><head><meta charset='utf-8'><meta name='viewport' content='width=device-width,initial-scale=1'>{BRAND_HEAD_HTML}<script src='/static/js/theme.js'></script><title>TracePulse – SNMP Settings</title>{COMMON_CSS}{SETTINGS_CSS}</head><body data-title-key='snmp_settings_title'>{}<main><p><a href='/settings' data-i18n='back_to_settings'>Back to Settings</a></p><h1 data-i18n='snmp_settings_title'>SNMP Settings</h1>{SNMP_CONNECTION_HTML}<section class='settings-section' id='snmp-definitions' aria-live='polite'></section></main><script src='/static/js/i18n.js'></script><script src='/static/js/snmp-definitions.js'></script></body></html>",
        navigation_html(extension),
    )
}

fn page_settings(
    cfg: &Arc<Mutex<AppConfig>>,
    extension: Option<&dyn WebExtensionProvider>,
    show_core_settings: bool,
) -> String {
    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head>");
    html.push_str("<meta charset='utf-8'>");
    html.push_str("<meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str("<script src='/static/js/theme.js'></script>");
    html.push_str("<title>TracePulse \u{2013} Settings</title>");
    html.push_str(COMMON_CSS);
    html.push_str(SETTINGS_CSS);
    html.push_str("</head><body data-title-key='settings_title'>");
    html.push_str(&navigation_html(extension));
    if show_core_settings {
        html.push_str(
            SETTINGS_HTML
                .strip_suffix("</main>")
                .unwrap_or(SETTINGS_HTML),
        );
    } else {
        html.push_str("<main><header class='settings-page-heading'><h1 data-i18n='settings_title'>Settings</h1><p data-i18n='settings_intro'>Manage monitoring, thresholds and retention settings.</p></header>");
    }
    html.push_str("<section class='settings-section'><h2 data-i18n='snmp_settings_title'>SNMP Settings</h2><p data-i18n='snmp_settings_help'>Manage connection credentials, monitoring profiles, and TOML import/export.</p><p><a href='/settings/snmp' data-i18n='manage_snmp_settings'>Manage SNMP Settings</a></p></section>");
    if let Some(extension) = extension {
        html.push_str(&extension.settings_html());
        if !show_core_settings {
            html.push_str(&extension.operator_settings_html());
        }
    } else {
        html.push_str(notification_settings_html());
        html.push_str("<section class='settings-section' id='core-maintenance'></section>");
    }
    if show_core_settings {
        html.push_str(SETTINGS_ACTIONS_HTML);
    }
    if let Some(extension) = extension {
        html.push_str(&extension.settings_maintenance_html());
    }
    html.push_str("</main>");
    if show_core_settings {
        html.push_str("<script>\n");
        // 現在値をサーバー側でレンダリングして初期値として埋め込む
        if let Ok(c) = cfg.lock() {
            html.push_str(&format!(
            "var INIT = {{interval:{},community:'{}',error_rate:{},spike:{},warn:{},crit:{},days:{},timezone:'{}',thresholds:{{cpu:{},memory:{},bandwidth:{},error_rate:{}}}}};\n",
            c.polling.interval_seconds,
            "",
            c.alert.error_rate_threshold,
            c.alert.spike_threshold,
            c.alert.health_warning_threshold,
            c.alert.health_critical_threshold,
            c.retention.history_days,
            escape_json(&c.display.timezone),
            serde_json::to_string(&c.alert.cpu).unwrap_or_default(),
            serde_json::to_string(&c.alert.memory).unwrap_or_default(),
            serde_json::to_string(&c.alert.bandwidth).unwrap_or_default(),
            serde_json::to_string(&c.alert.error_rate).unwrap_or_default(),
        ));
        } else {
            html.push_str("var INIT = {interval:30,community:'',error_rate:0.05,spike:10,warn:80,crit:60,days:7,timezone:'utc'};\n");
        }
        html.push_str("</script><script src='/static/js/i18n.js'></script><script src='/static/js/settings.js'></script>");
    } else {
        html.push_str("<script src='/static/js/i18n.js'></script>");
    }
    if let Some(extension) = extension {
        html.push_str(&extension.settings_scripts());
    } else {
        html.push_str("<script src='/static/js/notifications.js'></script><script src='/static/js/maintenance.js'></script>");
    }
    html.push_str("</body></html>");
    html
}

fn page_device_detail(
    ip: &str,
    repo: &Arc<Mutex<Repository>>,
    extension: Option<&dyn WebExtensionProvider>,
) -> String {
    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head>");
    html.push_str("<meta charset='utf-8'>");
    html.push_str("<meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str("<script src='/static/js/theme.js'></script>");
    html.push_str(&format!(
        "<title>TracePulse \u{2013} {}</title>",
        escape_html(ip)
    ));
    html.push_str(COMMON_CSS);
    html.push_str(DEVICE_DETAIL_CSS);
    html.push_str("</head><body data-title-key='device_title_prefix'>");
    html.push_str(&navigation_html(extension));

    // 404 check
    let exists = repo
        .lock()
        .ok()
        .and_then(|r| r.find_device_by_ip(ip).ok())
        .flatten()
        .is_some();

    if !exists {
        html.push_str(
            "<main><p style='color:#f87171;margin-top:2rem'>Device not found.</p></main>",
        );
        html.push_str("</body></html>");
        return html;
    }

    html.push_str("<main><div style='display:flex;align-items:center;gap:1rem;margin-bottom:1rem;flex-wrap:wrap'>\
         <a href='/' class='device-back-link' data-i18n='nav_dashboard'>&#8592; Dashboard</a>\
         <h1 id='dev-title' style='margin:0'>Loading...</h1>\
         <span id='dev-status' class='status-unknown'>unknown</span>\
         <span id='device-refresh' style='font-size:.8rem;color:#64748b;margin-left:auto'>Device data auto-refresh: 30s • Updated: --:--:--</span>\
         </div><div id='device-identity'></div><section id='device-snmp-profile' aria-label='SNMP profile' aria-live='polite'></section>");
    let marker = "<button class='btn btn-secondary' onclick=\"openActiveDiagnostic(DEVICE_IP,'ping')\">Ping</button><button class='btn btn-secondary' onclick=\"openActiveDiagnostic(DEVICE_IP,'traceroute')\">Traceroute</button><button class='btn btn-secondary' onclick=\"openActiveDiagnosticWithPortPrompt(DEVICE_IP,'port',80)\">Port Check</button>";
    let extra_buttons = extension.map_or_else(String::new, |provider| {
        provider.device_diagnostics_buttons()
    });
    html = html.replace(
        "<span id='dev-status' class='status-unknown'>unknown</span>",
        &format!(
            "<span id='dev-status' class='status-unknown'>unknown</span>{marker}{extra_buttons}"
        ),
    );

    // セクション: インターフェース一覧
    html.push_str("<section class='detail-section'>");
    html.push_str(
        "<h2 id='interface-status-heading' data-i18n='interface_status'>Interface Status</h2>",
    );
    html.push_str("<div class='table-scroll interface-table-scroll' role='region' aria-labelledby='interface-status-heading' tabindex='0'><table id='if-table'><thead><tr>\
        <th>#</th><th data-i18n='interface'>Interface</th><th data-i18n='status'>Link</th>\
        <th data-i18n='diagnostic_status'>Diagnostic Status</th>\
        <th data-i18n='in_errors'>In Errors</th><th data-i18n='out_errors'>Out Errors</th>\
        <th data-i18n='in_discards'>In Discards</th><th data-i18n='out_discards'>Out Discards</th>\
        <th data-i18n='late_collisions'>Late Collisions</th>\
        <th><span data-i18n='bandwidth_line1'>Bandwidth</span><br><span data-i18n='bandwidth_line2'>Utilization (%)</span></th>\
        <th>Tx Power</th><th>Rx Power</th><th data-i18n='time'>Sampled At</th><th data-port-alert-heading>Important port alerts</th>\
        </tr></thead><tbody id='if-tbody'><tr aria-hidden='true'><td colspan=14><span class='loading-skeleton table-skeleton'></span></td></tr></tbody></table></div><p id='port-alert-error' role='alert'></p>");
    html.push_str("</section>");

    // セクション: 破損パケット内訳（EtherLike-MIB Error Breakdown）
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='error_breakdown_title'>Error Breakdown</h2>");
    html.push_str("<div id='error-breakdown' class='error-breakdown'></div>");
    html.push_str("</section>");

    html.push_str(
        "<section class='detail-section' id='traffic-protocols-section' style='display:none'>",
    );
    html.push_str("<h2 data-i18n='traffic_protocols_title'>Traffic &amp; Protocols</h2>");
    html.push_str("<p class='traffic-note' data-i18n='traffic_protocols_note'>Values are estimates based on received flows; device-side sampling is not corrected.</p>");
    html.push_str("<div id='traffic-protocols' class='traffic-protocols'></div>");
    html.push_str("</section>");

    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='interface_filter_title'>Interface Selection</h2>");
    html.push_str("<div class='iface-filter-actions'>");
    html.push_str("<button class='btn btn-secondary' type='button' onclick='selectAllInterfaces(true)' data-i18n='select_all_interfaces'>Select All</button>");
    html.push_str("<button class='btn btn-secondary' type='button' onclick='selectAllInterfaces(false)' data-i18n='clear_all_interfaces'>Clear All</button>");
    html.push_str("<span class='iface-filter-note' id='iface-filter-note'></span>");
    html.push_str("</div>");
    html.push_str("<div id='iface-filter' class='iface-filter'></div>");
    html.push_str("</section>");

    // セクション: 帯域利用率グラフ（SVG インライン）
    html.push_str("<section class='detail-section' id='monitoring-history-section'><div id='monitoring-history-controls'></div><div id='monitoring-history-progress'></div><p id='monitoring-history-error' role='alert'></p><p id='monitoring-history-period' class='chart-history-period'></p></section>");
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2><span data-i18n='bandwidth_title'>Bandwidth Utilization (%)</span> <span class='chart-legend' id='bw-legend'></span></h2>");
    html.push_str("<div class='chart-wrap is-loading'><svg id='bw-chart' class='chart-svg' viewBox='0 0 800 160' preserveAspectRatio='none'></svg></div>");
    html.push_str("</section>");

    // セクション: エラーカウンタグラフ
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2><span data-i18n='error_discard_title'>Error &amp; Discard Counters</span> <span class='chart-legend' id='err-legend'></span></h2>");
    html.push_str("<div class='chart-wrap is-loading'><svg id='err-chart' class='chart-svg' viewBox='0 0 800 160' preserveAspectRatio='none'></svg></div>");
    html.push_str("</section>");

    // セクション: CPUグラフ
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='cpu_usage_title'>CPU Usage (%)</h2>");
    html.push_str("<div class='chart-wrap is-loading'><svg id='cpu-chart' class='chart-svg' viewBox='0 0 800 160' preserveAspectRatio='none'></svg></div>");
    html.push_str("</section>");

    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='memory_usage_title'>Memory Usage (%)</h2>");
    html.push_str("<div class='chart-wrap is-loading'><svg id='memory-chart' class='chart-svg' viewBox='0 0 800 160' preserveAspectRatio='none'></svg></div>");
    html.push_str("</section>");

    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='hardware_status_title'>Hardware Status</h2>");
    html.push_str("<div id='hardware-status' class='hardware-status'>Loading...</div>");
    html.push_str("<h3 data-i18n='template_metrics_title'>Template Metrics</h3><div id='template-metrics' class='hardware-status'>Loading...</div>");
    html.push_str("</section>");

    // セクション: インターフェース別スパイク
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='recent_spikes_title'>Recent Interface Spikes</h2>");
    html.push_str("<table id='spike-table'><thead><tr><th data-i18n='time'>Time</th><th data-i18n='interface'>Interface</th><th data-i18n='status'>Link</th><th data-i18n='in_errors'>In Errors</th><th data-i18n='out_errors'>Out Errors</th><th data-i18n='in_discards'>In Discards</th><th data-i18n='out_discards'>Out Discards</th><th>Total Delta</th></tr></thead>");
    html.push_str("<tbody id='spike-tbody'><tr><td colspan=8>Loading...</td></tr></tbody></table>");
    html.push_str("</section>");

    // セクション: アラート履歴
    html.push_str("<section class='detail-section'>");
    html.push_str("<h2 data-i18n='alert_history'>Alert History</h2>");
    html.push_str("<table id='alert-table'><thead><tr><th data-i18n='time'>Time</th><th data-i18n='interface'>Interface</th><th data-i18n='type'>Type</th><th data-i18n='severity'>Severity</th><th data-i18n='details'>Details</th></tr></thead>");
    html.push_str("<tbody id='alert-tbody'><tr><td colspan=5>Loading...</td></tr></tbody></table>");
    html.push_str("</section>");

    html.push_str("</main>");
    let encoded_device_ip = serde_json::to_string(ip)
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    html.push_str(&format!("<script>\nvar DEVICE_IP = {encoded_device_ip};\n"));
    html.push_str("</script><script src='/static/js/i18n.js'></script>");
    html.push_str("<script src='/static/js/diagnostics.js'></script>");
    if let Some(provider) = extension {
        html.push_str(&provider.device_diagnostics_scripts());
    }
    html.push_str("<script src='/static/js/device-detail.js'></script></body></html>");
    html
}

fn page_discovery(
    repo: &Arc<Mutex<Repository>>,
    limits: WebLimits,
    extension: Option<&dyn WebExtensionProvider>,
) -> String {
    let existing_ips: Vec<String> = repo
        .lock()
        .ok()
        .and_then(|r| r.list_devices().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.ip)
        .collect();

    let existing_json: Vec<String> = existing_ips
        .iter()
        .map(|ip| format!("\"{}\"", escape_json(ip)))
        .collect();

    let existing_set = format!("[{}]", existing_json.join(","));

    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head>");
    html.push_str("<meta charset='utf-8'>");
    html.push_str("<meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str("<script src='/static/js/theme.js'></script>");
    html.push_str("<title>TracePulse \u{2013} Discovery</title>");
    html.push_str(COMMON_CSS);
    html.push_str(DISCOVERY_CSS);
    html.push_str("</head><body data-title-key='discovery_title'>");
    html.push_str(&navigation_html(extension));
    html.push_str(DISCOVERY_HTML);
    html.push_str("<script>\nconst EXISTING = new Set(");
    html.push_str(&existing_set);
    html.push_str(");\nwindow.DISCOVERY_EXISTING = new Set(");
    html.push_str(&existing_set);
    html.push_str(");\n");
    html.push_str(&format!(
        "window.TRACEPULSE_DISCOVERY_LIMITS = {{maxCidrs:{},nodeLimit:{}}};\n",
        limits
            .max_discovery_cidrs
            .map(|limit| limit.to_string())
            .unwrap_or_else(|| "null".to_string()),
        limits.effective_max_devices()
    ));
    if let Some(path) = extension.and_then(|provider| provider.saved_topology_path()) {
        html.push_str(&format!(
            "window.TRACEPULSE_DISCOVERY_LIMITS.savedTopologyPath = \"{}\";\n",
            escape_json(path)
        ));
    }
    html.push_str("</script><script src='/static/js/i18n.js'></script><script src='/static/js/topology.js'></script><script src='/static/js/discovery.js'></script></body></html>");
    html
}

fn page_diagnostics(
    path: &str,
    cfg: &Arc<Mutex<AppConfig>>,
    extension: Option<&dyn WebExtensionProvider>,
) -> String {
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut params = parse_form(query);
    params.remove("community");
    page_diagnostics_from_params(params, cfg, extension, false)
}

fn page_diagnostics_from_params(
    params: HashMap<String, String>,
    cfg: &Arc<Mutex<AppConfig>>,
    extension: Option<&dyn WebExtensionProvider>,
    run_diagnostics: bool,
) -> String {
    use crate::snmp::SnmpClient;
    let default_community = cfg
        .lock()
        .map(|c| c.snmp.default_community.clone())
        .unwrap_or_else(|_| "public".to_string());
    let ip = params.get("ip").cloned().unwrap_or_default();
    let community = params
        .get("community")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| default_community.clone());

    fn fmt_opt(value: Option<u32>) -> String {
        value
            .map(|v| v.to_string())
            .unwrap_or_else(|| "N/A".to_string())
    }

    fn fmt_bytes_opt(value: Option<u64>) -> String {
        value.map(format_bytes).unwrap_or_else(|| "N/A".to_string())
    }

    fn render_probe_rows(probes: &[crate::snmp::SnmpOidProbe]) -> String {
        probes.iter().map(|probe| {
            let class = if probe.selected { " class='selected'" } else { "" };
            let status_class = match probe.status.as_str() {
                "ok" => "ok",
                "n/a" => "na",
                _ => "err",
            };
            format!(
                "<tr{class}><td>{}</td><td><code>{}</code></td><td>{}</td><td><span class='diag-pill {}'>{}</span></td></tr>",
                escape_html(&probe.label),
                escape_html(&probe.oid),
                fmt_opt(probe.value),
                status_class,
                escape_html(&probe.status),
            )
        }).collect()
    }

    fn render_memory_probe_rows(probes: &[crate::snmp::SnmpMemoryProbe]) -> String {
        if probes.is_empty() {
            return "<tr><td colspan='4' class='diag-empty'>No memory candidates</td></tr>"
                .to_string();
        }
        probes.iter().map(|probe| {
            let class = if probe.selected { " class='selected'" } else { "" };
            let status_class = match probe.status.as_str() {
                "ok" => "ok",
                "n/a" => "na",
                _ => "err",
            };
            format!(
                "<tr{class}><td>{}</td><td><code>{}</code></td><td>{}</td><td><span class='diag-pill {}'>{}</span></td></tr>",
                escape_html(&probe.label),
                escape_html(&probe.oid),
                fmt_bytes_opt(probe.value),
                status_class,
                escape_html(&probe.status),
            )
        }).collect()
    }

    fn render_hardware_sensors(sensors: &[crate::snmp::SnmpHardwareSensor]) -> String {
        if sensors.is_empty() {
            return "<tr><td colspan='6' class='diag-empty'>No Sensors Detected</td></tr>"
                .to_string();
        }
        sensors.iter().map(|sensor| {
            let status = sensor.status.map(|v| v.to_string()).unwrap_or_else(|| "N/A".to_string());
            let value = sensor.value.map(|v| v.to_string()).unwrap_or_else(|| "N/A".to_string());
            let alarm = if sensor.is_alarm { "diag-pill err" } else if sensor.status.is_none() { "diag-pill na" } else { "diag-pill ok" };
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td><td>{}</td><td><span class='{}'>{}</span></td></tr>",
                escape_html(&sensor.sensor_type),
                escape_html(&sensor.source),
                escape_html(&sensor.name),
                escape_html(&sensor.oid),
                escape_html(&value),
                alarm,
                escape_html(&status),
            )
        }).collect()
    }

    fn render_hardware_probes(probes: &[crate::snmp::SnmpOidProbe]) -> String {
        if probes.is_empty() {
            return "<tr><td colspan='4' class='diag-empty'>No hardware candidates</td></tr>"
                .to_string();
        }
        probes.iter().map(|probe| {
            let class = if probe.selected { " class='selected'" } else { "" };
            let status_class = match probe.status.as_str() {
                "ok" => "ok",
                "n/a" => "na",
                _ => "err",
            };
            let value = probe.value.map(|v| v.to_string()).unwrap_or_else(|| "N/A".to_string());
            format!(
                "<tr{class}><td>{}</td><td><code>{}</code></td><td>{}</td><td><span class='diag-pill {}'>{}</span></td></tr>",
                escape_html(&probe.label),
                escape_html(&probe.oid),
                escape_html(&value),
                status_class,
                escape_html(&probe.status),
            )
        }).collect()
    }

    let mut result_html = String::new();
    if run_diagnostics && !ip.trim().is_empty() {
        let client = {
            let overrides = cfg.lock().ok().map(|c| c.snmp.clone()).unwrap_or_default();
            SnmpClient::with_snmp_config(community.clone(), overrides)
        };
        let device = DeviceConfig::new(ip.clone(), community.clone());
        match client.diagnose_device(&device) {
            Ok(report) => {
                let cpu_value = fmt_opt(report.cpu_usage);
                let memory_bytes_value = fmt_bytes_opt(report.memory_used_bytes);
                let vendor = report
                    .vendor_name
                    .clone()
                    .unwrap_or_else(|| "Unknown".to_string());
                let enterprise = report
                    .enterprise_id
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "N/A".to_string());
                let sys_object_id = report
                    .sys_object_id
                    .clone()
                    .unwrap_or_else(|| "N/A".to_string());

                result_html.push_str("<section class='settings-section'>");
                result_html.push_str("<h2 data-i18n='diagnostics_title'>SNMP Diagnostics</h2>");
                result_html.push_str("<div class='diag-grid'>");
                result_html.push_str("<div class='diag-card'>");
                result_html.push_str("<h3 data-i18n='target_device'>Target Device</h3>");
                result_html.push_str("<dl class='diag-kv'>");
                result_html.push_str(&format!(
                    "<dt data-i18n='ip_address'>IP</dt><dd>{}</dd>",
                    escape_html(&ip)
                ));
                result_html.push_str(&format!(
                    "<dt data-i18n='hostname'>sysName</dt><dd>{}</dd>",
                    escape_html(&report.sys_name)
                ));
                result_html.push_str(&format!(
                    "<dt>sysDescr</dt><dd>{}</dd>",
                    escape_html(&report.sys_descr)
                ));
                result_html.push_str(&format!(
                    "<dt data-i18n='sys_object_id'>sysObjectID</dt><dd><code>{}</code></dd>",
                    escape_html(&sys_object_id)
                ));
                if let Some(oid) = report.sys_object_id.as_deref() {
                    let selection = crate::snmp::management::runtime()
                        .read()
                        .map_err(|_| AppError::Validation("template state lock poisoned".into()))
                        .and_then(|state| state.selection(oid));
                    match selection {
                        Ok(selection) => {
                            let (source_key, source_text) = match selection.source.as_str() {
                                "database" => ("snmp_profile_override", "User override"),
                                "byo" => ("snmp_profile_byo", "External TOML"),
                                _ => ("snmp_profile_builtin", "Built-in preset"),
                            };
                            result_html.push_str(&format!(
                                "<dt data-i18n='snmp_profile_selected'>Automatically selected profile</dt><dd>{} ({})</dd><dt data-i18n='snmp_profile_source'>Definition source</dt><dd data-i18n='{}'>{}</dd>",
                                escape_html(&selection.name), escape_html(&selection.id), source_key, source_text
                            ));
                        }
                        Err(error) => {
                            tracing::warn!(%error, "Cannot determine diagnostic profile");
                            result_html.push_str(&format!("<dt data-i18n='snmp_profile_unavailable'>Profile selection unavailable</dt><dd>{}</dd>", escape_html(&error.to_string())));
                        }
                    }
                } else {
                    result_html.push_str("<dt data-i18n='snmp_profile_unavailable'>Profile selection unavailable</dt><dd>N/A</dd>");
                }
                result_html.push_str(&format!(
                    "<dt data-i18n='enterprise_id'>Enterprise ID</dt><dd>{}</dd>",
                    escape_html(&enterprise)
                ));
                result_html.push_str(&format!(
                    "<dt data-i18n='vendor'>Vendor</dt><dd>{}</dd>",
                    escape_html(&vendor)
                ));
                result_html.push_str("</dl>");
                if let Some(oid) = report
                    .sys_object_id
                    .as_deref()
                    .filter(|oid| crate::snmp::template::is_valid_oid(oid))
                {
                    result_html.push_str(&format!("<p><a href='/settings/snmp?sys_object_id={}' data-i18n='snmp_profile_review'>Review and customize SNMP definitions</a></p>", escape_html(oid)));
                    result_html.push_str("<p data-i18n='snmp_profile_scope'>Editing this profile affects all devices selected by its sysObjectID prefix, not just this device.</p>");
                }
                result_html.push_str("</div>");
                result_html.push_str("<div class='diag-card'>");
                result_html.push_str("<h3>Summary</h3>");
                result_html.push_str("<dl class='diag-kv'>");
                result_html.push_str(&format!(
                    "<dt data-i18n='cpu_usage_title'>CPU Usage (%)</dt><dd>{}</dd>",
                    cpu_value
                ));
                result_html.push_str(&format!(
                    "<dt data-i18n='memory_used_title'>Memory Used</dt><dd>{}</dd>",
                    memory_bytes_value
                ));
                result_html.push_str(&format!(
                    "<dt data-i18n='if_index_list'>ifIndex Count</dt><dd>{}</dd>",
                    report.interfaces.len()
                ));
                result_html.push_str("</dl>");
                result_html.push_str("</div>");
                result_html.push_str("</div>");

                result_html.push_str("<div class='diag-card' style='margin-top:1rem'>");
                result_html.push_str(
                    "<h3 id='diag-cpu-heading' data-i18n='cpu_candidates'>CPU Candidates</h3>",
                );
                result_html.push_str("<div class='diag-table-scroll' role='region' tabindex='0' aria-labelledby='diag-cpu-heading'><table class='probe-table'><thead><tr><th data-i18n='probe'>Probe</th><th>OID</th><th data-i18n='value'>Value</th><th data-i18n='status'>Status</th></tr></thead><tbody>");
                result_html.push_str(&render_probe_rows(&report.cpu_probes));
                result_html.push_str("</tbody></table></div>");
                result_html.push_str("</div>");

                result_html.push_str("<div class='diag-card' style='margin-top:1rem'>");
                result_html.push_str("<h3 id='diag-memory-heading' data-i18n='memory_candidates'>Memory Candidates</h3>");
                result_html.push_str("<div class='diag-table-scroll' role='region' tabindex='0' aria-labelledby='diag-memory-heading'><table class='probe-table'><thead><tr><th data-i18n='probe'>Probe</th><th>OID</th><th data-i18n='value'>Value</th><th data-i18n='status'>Status</th></tr></thead><tbody>");
                result_html.push_str(&render_memory_probe_rows(&report.memory_byte_probes));
                result_html.push_str("</tbody></table></div>");
                result_html.push_str("</div>");

                result_html.push_str("<div class='diag-card' style='margin-top:1rem'>");
                result_html
                    .push_str("<h3 id='diag-hardware-heading' data-i18n='hardware_candidates'>Hardware Candidates</h3>");
                result_html.push_str("<div class='diag-table-scroll' role='region' tabindex='0' aria-labelledby='diag-hardware-heading'><table class='probe-table'><thead><tr><th>Probe</th><th>OID</th><th>Value</th><th>Status</th></tr></thead><tbody>");
                result_html.push_str(&render_hardware_probes(&report.hardware_probes));
                result_html.push_str("</tbody></table></div>");
                result_html.push_str("</div>");

                result_html.push_str("<div class='diag-card' style='margin-top:1rem'>");
                result_html.push_str("<h3 id='diag-sensors-heading' data-i18n='hardware_sensors'>Hardware Sensors</h3>");
                result_html.push_str("<div class='diag-table-scroll' role='region' tabindex='0' aria-labelledby='diag-sensors-heading'><table class='probe-table'><thead><tr><th>Type</th><th>Source</th><th>Name</th><th>OID</th><th>Value</th><th>Status</th></tr></thead><tbody>");
                result_html.push_str(&render_hardware_sensors(&report.hardware_sensors));
                result_html.push_str("</tbody></table></div>");
                result_html.push_str("</div>");
                result_html.push_str("</section>");
            }
            Err(err) => {
                result_html.push_str("<section class='settings-section'>");
                result_html.push_str("<p class='diag-error'>");
                result_html.push_str(&escape_html(&err.to_string()));
                result_html.push_str("</p></section>");
            }
        }
    }

    let mut html = String::new();
    html.push_str(HTML_DOCTYPE);
    html.push_str("<html lang='en'><head>");
    html.push_str("<meta charset='utf-8'>");
    html.push_str("<meta name='viewport' content='width=device-width,initial-scale=1'>");
    html.push_str(BRAND_HEAD_HTML);
    html.push_str("<script src='/static/js/theme.js'></script>");
    html.push_str("<title>TracePulse \u{2013} Diagnostics</title>");
    html.push_str(COMMON_CSS);
    html.push_str(SETTINGS_CSS);
    html.push_str(DIAGNOSTICS_CSS);
    html.push_str("</head><body data-title-key='diagnostics_title'>");
    html.push_str(&navigation_html(extension));
    html.push_str("<main>");
    html.push_str("<h1 data-i18n='diagnostics_title'>SNMP Diagnostics</h1>");
    html.push_str("<p class='diag-note diag-page-description' data-i18n='diagnostics_help'>Check sysObjectID, vendor presets, CPU / memory candidates, interfaces, and hardware sensors.</p>");
    html.push_str("<div class='settings-section'>");
    html.push_str("<h2 data-i18n='target_device'>Target Device</h2>");
    html.push_str(&format!(
        "<form method='POST' action='/diagnostics' onsubmit='return startDiagnostics(event)'{}>",
        if !run_diagnostics && !ip.trim().is_empty() {
            " data-diagnostics-autostart"
        } else {
            ""
        }
    ));
    html.push_str("<div class='field-row'>");
    html.push_str("<div class='field-group'>");
    html.push_str("<label for='diag-ip' data-i18n='ip_address'>IP Address</label>");
    html.push_str(&format!(
        "<input type='text' id='diag-ip' name='ip' value='{}' placeholder='192.168.1.1' required>",
        escape_html(&ip)
    ));
    html.push_str("</div>");
    html.push_str("<div class='field-group'>");
    html.push_str("<label for='diag-community' data-i18n='community'>Community</label>");
    html.push_str(&format!(
        "<input type='password' id='diag-community' name='community' value='{}' autocomplete='new-password' placeholder='Leave blank to use configured community' data-i18n-placeholder='diagnostics_community_hint'>",
        ""
    ));
    html.push_str("</div>");
    html.push_str("</div>");
    html.push_str("<div class='actions'>");
    html.push_str("<button class='btn btn-primary' id='diag-run-btn' type='submit' data-i18n='run_diagnostics'>Run Diagnostics</button>");
    html.push_str("<span id='diag-progress' class='diag-progress' aria-live='polite'></span>");
    html.push_str("</div>");
    html.push_str("</form>");
    html.push_str("</div>");
    html.push_str(&result_html);
    html.push_str("</main>");
    html.push_str("<script>\n");
    html.push_str("</script><script src='/static/js/i18n.js'></script><script src='/static/js/diagnostics.js'></script></body></html>");
    html
}

// ─── Shared HTML components ───────────────────────────────────────────────────

const HTML_DOCTYPE: &str = "<!doctype html>";
const COMMON_CSS: &str = "<style>
  *, *::before, *::after { box-sizing: border-box; margin: 0; padding: 0; }
  :root { color-scheme: dark; }
  html[data-theme='light'] { color-scheme: light; }
  body { font-family: system-ui, sans-serif; background: #0f172a; color: #f1f5f9; min-height: 100vh; }
  html[data-theme='light'] body { background: #f8fafc; color: #0f172a; }
    nav { background: #1e293b; border-bottom: 1px solid #334155; padding: .75rem 1.5rem; display: grid; grid-template-columns: auto minmax(0,1fr) auto; align-items: center; gap: .6rem 1rem; }
    nav .nav-links { display:flex; align-items:center; gap:1rem; min-width:0; overflow-x:auto; scrollbar-width:thin; padding:.25rem 0; }
    nav .nav-links a { flex:none; white-space:nowrap; }
    nav .nav-controls { display:flex; align-items:center; gap:.5rem; min-width:0; }
  html[data-theme='light'] nav { background: #ffffff; border-bottom-color: #cbd5e1; }
    nav .brand { display:flex; align-items:center; gap:.625rem; flex:none; font-size:1.1875rem; font-weight:700; text-decoration:none; }
    nav .brand-logo { display:block; width:40px; height:30px; object-fit:contain; }
    nav .brand-logo-light { display:none; }
    html[data-theme='light'] nav .brand-logo-dark { display:none; }
    html[data-theme='light'] nav .brand-logo-light { display:block; }
        nav .brand-name { display:flex; flex-direction:column; align-items:flex-start; line-height:1.05; }
        nav .brand-name-main { display:block; white-space:nowrap; }
        nav .brand-name-trace { color:#00D2FF; }
        nav .brand-name-pulse { color:#10B981; }
        html[data-theme='light'] nav .brand-name-trace { color:#1E293B; }
        html[data-theme='light'] nav .brand-name-pulse { color:#00B894; }
  nav a { color: #94a3b8; text-decoration: none; font-size: .9rem; }
  html[data-theme='light'] nav a { color: #475569; }
  nav a:hover { color: #f1f5f9; }
  html[data-theme='light'] nav a:hover { color: #0f172a; }
  nav .lang-wrap { display:flex; align-items:center; gap:.5rem; color:#94a3b8; font-size:.85rem; }
  html[data-theme='light'] nav .lang-wrap { color:#475569; }
  nav .theme-wrap { display:flex; align-items:center; gap:.5rem; color:#94a3b8; font-size:.85rem; }
  html[data-theme='light'] nav .theme-wrap { color:#475569; }
  nav .lang-select, nav .theme-select { background:#0f172a; color:#f1f5f9; border:1px solid #334155; border-radius:.375rem; padding:.35rem .5rem; font-size:.85rem; }
  html[data-theme='light'] nav .lang-select, html[data-theme='light'] nav .theme-select { background:#fff; color:#0f172a; border-color:#cbd5e1; }
  nav .lang-select:focus, nav .theme-select:focus { outline:none; border-color:#3b82f6; }
    nav .account-menu { position:relative; flex:none; }
    nav .account-trigger { display:grid; place-items:center; width:2.25rem; height:2.25rem; border:1px solid #475569; border-radius:50%; background:#0f172a; color:#e2e8f0; cursor:pointer; }
    nav .account-trigger:hover, nav .account-trigger:focus-visible { border-color:#38bdf8; outline:none; }
    nav .account-panel { position:absolute; top:calc(100% + .5rem); right:0; z-index:100; min-width:11rem; padding:.35rem; border:1px solid #475569; border-radius:4px; background:#1e293b; box-shadow:0 8px 24px rgba(0,0,0,.3); }
    nav .account-panel[hidden] { display:none; }
    nav .account-panel a, nav .account-panel button { display:block; width:100%; padding:.55rem .7rem; border:0; border-radius:4px; background:transparent; color:#e2e8f0; text-align:left; font:inherit; font-size:.9rem; cursor:pointer; }
    nav .account-panel a:hover, nav .account-panel button:hover, nav .account-panel a:focus-visible, nav .account-panel button:focus-visible { background:#334155; }
    html[data-theme='light'] nav .account-trigger, html[data-theme='light'] nav .account-panel { background:#fff; color:#0f172a; border-color:#cbd5e1; }
    html[data-theme='light'] nav .account-panel a, html[data-theme='light'] nav .account-panel button { color:#0f172a; }
    html[data-theme='light'] nav .account-panel a:hover, html[data-theme='light'] nav .account-panel button:hover { background:#e2e8f0; }
        @media(max-width:1400px) { nav .theme-wrap > span, nav .lang-wrap > span { position:absolute; width:1px; height:1px; padding:0; overflow:hidden; clip-path:inset(50%); white-space:nowrap; } }
        @media(max-width:760px) { body nav { grid-template-columns:minmax(0,1fr) auto; column-gap:.5rem; } nav .nav-controls { grid-column:2; grid-row:1; } nav .nav-links { grid-column:1 / -1; grid-row:2; } }
        @media(max-width:480px) { nav .brand-name { display:none; } nav .brand-logo { width:35px; height:26px; } nav .theme-select { width:4.5rem; } nav .lang-select { width:5.5rem; } }
  main { max-width: 1100px; margin: 2rem auto; padding: 0 1.5rem; }
  h1 { font-size: 1.5rem; margin-bottom: 1.5rem; color: #e2e8f0; }
  html[data-theme='light'] h1 { color:#0f172a; }
  h2 { font-size: 1.15rem; color: #cbd5e1; }
  html[data-theme='light'] h2 { color:#0f172a; }
  h3 { font-size: 1rem; color: #cbd5e1; }
  html[data-theme='light'] h3 { color:#0f172a; }
  .summary-cards { display: flex; gap: 1rem; margin-bottom: 1.5rem; flex-wrap: wrap; }
  .card { background: #1e293b; border: 1px solid #334155; border-radius: .5rem; padding: 1rem 1.5rem; min-width: 120px; text-align: center; }
  html[data-theme='light'] .card { background:#fff; border-color:#cbd5e1; }
  .card-num { font-size: 2rem; font-weight: 700; }
  .card-label { font-size: .8rem; color: #94a3b8; margin-top: .25rem; }
  html[data-theme='light'] .card-label { color:#64748b; }
  .card-online .card-num { color: #4ade80; }
  .card-warning .card-num { color: #fbbf24; }
  .card-offline .card-num { color: #f87171; }
  table { width: 100%; border-collapse: collapse; background: #1e293b; border: 1px solid #334155; border-radius: .5rem; overflow: hidden; }
  html[data-theme='light'] table { background:#fff; border-color:#cbd5e1; }
  th, td { padding: .7rem 1rem; text-align: left; font-size: .9rem; }
  th { background: #0f172a; color: #94a3b8; font-weight: 600; font-size: .8rem; text-transform: uppercase; letter-spacing: .05em; border-bottom: 1px solid #334155; }
  html[data-theme='light'] th { background:#e2e8f0; color:#334155; border-bottom-color:#cbd5e1; }
  tr:not(:last-child) td { border-bottom: 1px solid #1e293b; }
  html[data-theme='light'] tr:not(:last-child) td { border-bottom-color:#e2e8f0; }
  tr:hover td { background: #263044; }
  html[data-theme='light'] tr:hover td { background:#f1f5f9; }
  .empty { text-align: center; color: #64748b; padding: 2rem; }
  .empty a { color: #38bdf8; }
  html[data-theme='light'] .empty { color:#64748b; }
  .status-online { color: #4ade80; }
  .status-offline { color: #f87171; }
  .status-warning { color: #fbbf24; }
  .status-critical { color: #f87171; font-weight: 700; }
  .status-unknown { color: #94a3b8; }
    html[data-theme='light'] .status-online, html[data-theme='light'] .link-up { color:#15803d; }
    html[data-theme='light'] .status-offline, html[data-theme='light'] .status-critical, html[data-theme='light'] .link-down { color:#b91c1c; }
    html[data-theme='light'] .status-warning { color:#b45309; }
    html[data-theme='light'] .status-unknown { color:#64748b; }
  .btn { background: #3b82f6; color: #fff; border: none; padding: .55rem 1.1rem; border-radius: .375rem; font-size: .9rem; font-weight: 600; cursor: pointer; white-space: nowrap; }
  html[data-theme='light'] .btn { background:#2563eb; }
  .btn:hover:not(:disabled) { background: #2563eb; }
  .btn:disabled { opacity: .6; cursor: not-allowed; }
  .btn-secondary { background: #334155; }
  html[data-theme='light'] .btn-secondary { background:#e2e8f0; color:#0f172a; }
  .btn-secondary:hover:not(:disabled) { background: #475569; }
  html[data-theme='light'] .btn-secondary:hover:not(:disabled) { background:#cbd5e1; }
  a { color: #38bdf8; }
  html[data-theme='light'] a { color:#0284c7; }
  html[data-theme='light'] .detail-section,
  html[data-theme='light'] .settings-section,
  html[data-theme='light'] .manual-box,
  html[data-theme='light'] #scan-progress,
  html[data-theme='light'] #register-result {
    background:#fff;
    border-color:#cbd5e1;
    color:#0f172a;
  }
  html[data-theme='light'] .detail-section h2,
  html[data-theme='light'] .settings-section h2 {
    color:#0f172a;
    border-bottom-color:#e2e8f0;
  }
  html[data-theme='light'] .field-group input,
  html[data-theme='light'] .field-group select {
    background:#fff;
    border-color:#cbd5e1;
    color:#0f172a;
  }
  html[data-theme='light'] .chart-svg { background:#fff; border:1px solid #cbd5e1; }
  html[data-theme='light'] .chart-svg.chart-empty { opacity:.55; }
  html[data-theme='light'] .chart-legend { color:#64748b; }
  html[data-theme='light'] .progress-label,
  html[data-theme='light'] .progress-elapsed,
  html[data-theme='light'] .host-hint,
  html[data-theme='light'] .field-hint,
  html[data-theme='light'] .card-label { color:#64748b; }
  html[data-theme='light'] .spike-row { background:rgba(245,158,11,.12); }
  html[data-theme='light'] .row-warn td { background: rgba(245, 158, 11, .10); }
  html[data-theme='light'] .row-crit td { background: rgba(248, 113, 113, .12); }
  html[data-theme='light'] .counter-total { color:#0f172a; }
  html[data-theme='light'] .counter-delta.none { color:#64748b; }
  html[data-theme='light'] .counter-delta.warn { color:#b45309; }
  html[data-theme='light'] .counter-delta.crit { color:#b91c1c; }
  html[data-theme='light'] .counter-delta.duplex { color:#6d28d9; }
    :root { --tp-page:#0b1220; --tp-surface:#152337; --tp-raised:#1a2b40; --tp-border:#2b4057; --tp-text:#eef5fb; --tp-muted:#a6b4c6; --tp-accent:#38c5b2; --tp-accent-ink:#09211f;
      --tp-control-border:#94a3b8; --tp-ok-text:#86efac; --tp-ok-bg:#14532d; --tp-warn-text:#fde68a; --tp-warn-bg:#78350f; --tp-danger-text:#fecaca; --tp-danger-bg:#7f1d1d;
      --tp-space-1:4px; --tp-space-2:8px; --tp-space-3:12px; --tp-space-4:16px; --tp-space-6:24px; --tp-space-8:32px;
      --tp-text-xs:12px; --tp-text-sm:14px; --tp-text-base:16px; --tp-text-lg:20px; --tp-text-xl:24px; }
    html[data-theme='light'] { --tp-page:#f3f7fa; --tp-surface:#ffffff; --tp-raised:#f7fafc; --tp-border:#d5e0e8; --tp-text:#152337; --tp-muted:#5d7084; --tp-accent:#0f766e; --tp-accent-ink:#ffffff;
      --tp-control-border:#64748b; --tp-ok-text:#166534; --tp-ok-bg:#dcfce7; --tp-warn-text:#92400e; --tp-warn-bg:#fef3c7; --tp-danger-text:#991b1b; --tp-danger-bg:#fef2f2; }
    body { background:radial-gradient(ellipse at 50% 0%,rgba(24,52,71,.42),transparent 54%),var(--tp-page); color:var(--tp-text); font-family:'Segoe UI',system-ui,sans-serif; line-height:1.5; }
    html[data-theme='light'] body { background:radial-gradient(ellipse at 50% 0%,#e4f4f2,transparent 58%),var(--tp-page); color:var(--tp-text); }
    body nav { background:rgba(21,35,55,.96); border-bottom-color:var(--tp-border); padding:.75rem 1.25rem; gap:.6rem 1rem; }
    html[data-theme='light'] body nav { background:rgba(255,255,255,.96); border-bottom-color:var(--tp-border); }
    body nav :is(.lang-select,.theme-select) { border-color:var(--tp-control-border); border-radius:5px; background:#0c1727; color:var(--tp-text); }
    html[data-theme='light'] body nav :is(.lang-select,.theme-select) { border-color:var(--tp-control-border); background:#fff; color:var(--tp-text); }
    body nav .brand, html[data-theme='light'] body nav .brand { color:var(--tp-accent); }
    body main { max-width:1200px; margin:1.75rem auto 3rem; padding:0 clamp(1rem,3vw,2rem); }
    body main h1 { margin:0 0 1.25rem; color:var(--tp-text); font-size:1.7rem; line-height:1.25; font-weight:650; }
    body main h2, body main h3 { color:var(--tp-text); }
    body main :is(.card,.settings-section,.detail-section,.diag-card,.manual-box,#scan-progress,.dashboard-table-scroll,.destination-card,.fx-filter-bar,.fx-zone-card,.fx-timeline,.fx-detail-scroll,.fx-axis-chart) { border-color:var(--tp-border); border-radius:8px; }
    body main .card { background:var(--tp-surface); }
    body main :is(.settings-section,.detail-section,.diag-card,.manual-box,#scan-progress,.dashboard-table-scroll,.destination-card,.fx-filter-bar,.fx-zone-card,.fx-timeline,.fx-detail-scroll,.fx-axis-chart) { background-color:var(--tp-surface); color:var(--tp-text); }
    body main .discovery-workflow { background:var(--tp-surface); border-color:var(--tp-border); }
    body main .settings-section h2, body main .detail-section h2, body main .diag-card h3 { color:var(--tp-accent); }
    body main :is(input:not([type='checkbox']):not([type='radio']):not([type='hidden']),select,textarea) { border-color:var(--tp-control-border); border-radius:5px; background:#0c1727; color:var(--tp-text); font:inherit; }
    html[data-theme='light'] body main :is(input:not([type='checkbox']):not([type='radio']):not([type='hidden']),select,textarea) { border-color:var(--tp-control-border); background:#fff; color:var(--tp-text); }
    body main :is(input:not([type='checkbox']):not([type='radio']):not([type='hidden']),select,textarea):focus { border-color:var(--tp-accent); outline:none; box-shadow:0 0 0 3px rgba(56,197,178,.16); }
    body main .btn:not(.btn-row-danger):not(.btn-secondary), body main .btn-primary { border:1px solid transparent; border-radius:5px; background:var(--tp-accent); color:var(--tp-accent-ink); transition:transform .15s ease; }
    body main .btn:not(.btn-row-danger):not(.btn-secondary):hover:not(:disabled), body main .btn-primary:hover:not(:disabled) { background:#59d8c7; }
    html[data-theme='light'] body main .btn:not(.btn-row-danger):not(.btn-secondary):hover:not(:disabled), html[data-theme='light'] body main .btn-primary:hover:not(:disabled) { background:#0b625c; }
    body main .btn:focus-visible { outline:2px solid var(--tp-accent); outline-offset:2px; }
    body main .btn:not(.btn-row-danger):not(.btn-secondary):active:not(:disabled), body main .btn-primary:active:not(:disabled) { transform:translateY(1px); }
    body main .btn-secondary { border-color:var(--tp-border); background:var(--tp-raised); color:var(--tp-text); }
    body main .btn-register { background:#2ca98e; color:#071e1b; }
    body main .actions { flex-wrap:wrap; }
    body main table { border-color:var(--tp-border); background:var(--tp-surface); }
    body main th { background:#0c1727; color:var(--tp-muted); border-bottom-color:var(--tp-border); }
    html[data-theme='light'] body main th { background:#edf3f6; color:#42576b; border-bottom-color:var(--tp-border); }
    body main td { color:var(--tp-text); }
    body main tr:not(:last-child) td { border-bottom-color:var(--tp-border); }
    body main tr:hover td { background:rgba(56,197,178,.06); }
    html[data-theme='light'] body main tr:hover td { background:#eff8f7; }
    body main a { color:var(--tp-accent); }
    body main a.device-back-link { color:var(--tp-muted); font-size:.85rem; font-weight:500; text-decoration:none; }
    body main a.device-back-link:hover { color:var(--tp-accent); text-decoration:underline; }
    html[data-theme='light'] body main a.device-back-link { color:#475569; }
    body main :is(.field-hint,.host-hint,.diag-note,.fx-hint,.fx-summary) { color:var(--tp-muted); }
    @media(max-width:760px) { body main { margin:1.25rem auto 2rem; } body main h1 { font-size:1.45rem; } body main .field-row, body main .hardware-oid-fields, body main .diag-grid { grid-template-columns:1fr; } body main .actions { align-items:stretch; } }
</style>";

fn navigation_html(extension: Option<&dyn WebExtensionProvider>) -> String {
    let mut navigation = NAV_HTML.to_string();
    if let Some(extension) = extension {
        navigation = navigation.replacen(
            "<a href='/discovery' data-i18n='nav_discovery'>Discovery</a>",
            &format!(
                "{}<a href='/discovery' data-i18n='nav_discovery'>Discovery</a>",
                extension.navigation_html()
            ),
            1,
        );
        navigation = navigation.replacen(
            "<a href='/settings' data-i18n='nav_settings'>Settings</a>",
            &format!(
                "{}<a href='/settings' data-i18n='nav_settings'>Settings</a>",
                extension.settings_navigation_html()
            ),
            1,
        );
        navigation = navigation.replacen(
            "  </div>\n</nav>",
            &format!("{}  </div>\n</nav>", extension.account_menu_html()),
            1,
        );
    }
    navigation
}

pub fn shared_page_styles() -> &'static str {
    COMMON_CSS
}

pub fn shared_brand_head_html() -> &'static str {
    BRAND_HEAD_HTML
}

pub fn shared_navigation_html(extension: &dyn WebExtensionProvider) -> String {
    navigation_html(Some(extension))
}

const NAV_HTML: &str = "<nav>
    <a class='brand' href='/' aria-label='TracePulse'><img class='brand-logo brand-logo-dark' src='/static/brand/tracepulse-logo.svg?v=4' alt=''><img class='brand-logo brand-logo-light' src='/static/brand/tracepulse-logo-light.svg?v=4' alt=''><span class='brand-name'><span class='brand-name-main'><span class='brand-name-trace'>Trace</span><span class='brand-name-pulse'>Pulse</span></span></span></a>
    <div class='nav-links'>
    <a href='/' data-i18n='nav_dashboard'>Dashboard</a>
    <a href='/discovery' data-i18n='nav_discovery'>Discovery</a>
  <a href='/diagnostics' data-i18n='nav_diagnostics'>Diagnostics</a>
  <a href='/alerts' data-i18n='nav_alerts'>Alerts</a>
  <a href='/settings' data-i18n='nav_settings'>Settings</a>
    </div>
    <div class='nav-controls'>
    <label class='theme-wrap' for='theme-select'>
    <span data-i18n='theme_label'>Theme</span>
    <select id='theme-select' class='theme-select' onchange='setTheme(this.value)'>
      <option value='dark' data-i18n='theme_dark'>Dark</option>
      <option value='light' data-i18n='theme_light'>Light</option>
    </select>
    </label>
    <label class='lang-wrap' for='lang-select'>
    <span data-i18n='language_label'>Language</span>
    <select id='lang-select' class='lang-select' onchange='setLanguage(this.value)'>
      <option value='en' data-i18n='english'>English</option>
      <option value='ja' data-i18n='japanese'>日本語</option>
    </select>
    </label>
    </div>
</nav>";

const SETTINGS_CSS: &str = "<style>
  .settings-page-heading { margin-bottom:1.25rem; }
  .settings-page-heading { display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:.75rem; }
  .settings-page-heading h1 { margin:0; }
  .settings-page-heading p { margin:.3rem 0 0; color:var(--tp-muted); font-size:.75rem; }
  .settings-page-utilities { display:flex; flex-wrap:wrap; align-items:center; gap:.75rem; }
  #settings-last-refreshed { color:var(--tp-muted); font:.75rem monospace; font-variant-numeric:tabular-nums; }
  #settings-refresh { display:inline-flex; align-items:center; height:2rem; padding:0 .75rem; font-size:.75rem; }
  @media print { .settings-page-utilities button { display:none; } }
  .settings-section { background:#1e293b; border:1px solid #334155; border-radius:.5rem; padding:1.5rem; margin-bottom:1.5rem; }
  .settings-section h2 { margin-bottom:1rem; font-size:1rem; color:#38bdf8; border-bottom:1px solid #334155; padding-bottom:.5rem; }
  body main .settings-section h2 { color:var(--tp-text); }
  .field-row { display:grid; grid-template-columns:1fr 1fr; gap:1rem; margin-bottom:1rem; }
  .hardware-oid-fields { display:grid; grid-template-columns:1fr 1fr 1fr; gap:1rem; margin-top:.75rem; margin-bottom:1rem; }
  .field-group { display:flex; flex-direction:column; gap:.3rem; }
  .field-group label { font-size:.82rem; color:#94a3b8; }
  .field-group input, .field-group select { box-sizing:border-box; min-height:2.25rem; background:#0f172a; border:1px solid #334155; color:#f1f5f9; padding:.45rem .7rem; border-radius:.375rem; font-size:.95rem; }
  .field-group input:focus, .field-group select:focus { outline:none; border-color:#3b82f6; }
  .field-hint { font-size:.75rem; color:#64748b; margin-top:.15rem; }
    .metric-thresholds { width:100%; border-collapse:collapse; margin-bottom:1rem; table-layout:fixed; }
    .metric-thresholds th, .metric-thresholds td { padding:.6rem .4rem; text-align:left; border-bottom:1px solid #334155; }
    .metric-thresholds td { vertical-align:top; }
    .metric-thresholds input { width:100%; min-width:0; box-sizing:border-box; background:#0f172a; border:1px solid #334155; color:#f1f5f9; padding:.45rem; border-radius:.375rem; }
    .metric-thresholds th { font-size:.6875rem; letter-spacing:.05em; text-transform:uppercase; color:#94a3b8; }
    @media(max-width:600px) { .field-row { grid-template-columns:1fr; } .settings-section { padding:1rem; } }
    html[data-theme='light'] .metric-thresholds input { background:#fff; color:#0f172a; border-color:#cbd5e1; }
    body main .metric-thresholds input[aria-invalid='true'] { border-color:#ef4444 !important; box-shadow:0 0 0 1px #ef4444 !important; }
    .settings-field-error { margin:.4rem 0 0; color:#f87171; font-size:.78rem; line-height:1.5; overflow-wrap:anywhere; }
    .settings-field-error[hidden] { display:none; }
    html[data-theme='light'] .settings-field-error { color:#b91c1c; }
      #core-maintenance .maintenance-header { display:flex; align-items:flex-start; justify-content:space-between; gap:1rem; padding-bottom:1rem; border-bottom:1px solid var(--tp-border); }
      #core-maintenance .maintenance-header h2 { margin:0; padding:0; border:0; color:var(--tp-accent); }
      #core-maintenance .maintenance-state { display:grid; justify-items:end; gap:.3rem; max-width:55%; text-align:right; }
      #core-maintenance .maintenance-status-badge { display:inline-flex; align-items:center; min-height:1.75rem; padding:.15rem .65rem; border:1px solid var(--tp-border); border-radius:999px; background:var(--tp-raised); color:var(--tp-muted); font-size:.8rem; font-weight:650; line-height:1.35; }
      #core-maintenance .maintenance-status-badge.is-muted { border-color:#b45309; background:rgba(245,158,11,.16); color:#fcd34d; }
      html[data-theme='light'] #core-maintenance .maintenance-status-badge.is-muted { border-color:#f59e0b; background:#fffbeb; color:#92400e; }
      #core-maintenance .maintenance-status-details { display:grid; gap:.1rem; color:var(--tp-muted); font-size:.76rem; line-height:1.45; overflow-wrap:anywhere; }
      #core-maintenance .maintenance-form-grid { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:var(--tp-space-4); margin-top:var(--tp-space-4); }
      #core-maintenance .maintenance-field { display:flex; min-width:0; flex-direction:column; gap:var(--tp-space-1); }
      #core-maintenance .maintenance-field-full { grid-column:1 / -1; }
      #core-maintenance .maintenance-field label { color:var(--tp-muted); font-size:.84rem; font-weight:600; }
      #core-maintenance .maintenance-field input,
      #core-maintenance .maintenance-field select { box-sizing:border-box; width:100%; min-width:0; min-height:2.65rem; padding:.55rem .7rem; border:1px solid var(--tp-border); border-radius:5px; background:var(--tp-raised); color:var(--tp-text); font:inherit; }
      #core-maintenance .maintenance-actions { display:flex; flex-wrap:wrap; gap:var(--tp-space-3); margin-top:var(--tp-space-4); padding-top:var(--tp-space-4); border-top:1px solid var(--tp-border); }
      #core-maintenance .maintenance-actions .btn { min-width:7rem; }
      #core-maintenance [role='alert'] { margin:.75rem 0 0; color:#f87171; overflow-wrap:anywhere; }
      html[data-theme='light'] #core-maintenance [role='alert'] { color:#b91c1c; }
      @media(max-width:600px) {
        #core-maintenance .maintenance-header { flex-direction:column; }
        #core-maintenance .maintenance-state { justify-items:start; max-width:100%; text-align:left; }
        #core-maintenance .maintenance-form-grid { grid-template-columns:1fr; }
        #core-maintenance .maintenance-field-full { grid-column:auto; }
        #core-maintenance .maintenance-actions .btn { flex:1 1 7rem; }
      }
  .score-bar { display:flex; align-items:center; gap:.75rem; margin-top:.5rem; }
  .score-bar span { font-size:.82rem; color:#94a3b8; min-width:6rem; }
    .score-legend { display:grid; gap:.3rem; margin-top:.5rem; font-size:.82rem; color:#94a3b8; }
    .score-legend[hidden] { display:none; }
  .threshold-visual { flex:1; height:.5rem; border-radius:.25rem; background:linear-gradient(to right, #ef4444 0%, #ef4444 var(--crit), #f59e0b var(--crit), #f59e0b var(--warn), #4ade80 var(--warn), #4ade80 100%); }
  .actions { display:flex; align-items:center; gap:1rem; margin-top:1rem; }
    .settings-toasts { position:fixed; top:1rem; right:1rem; width:min(26rem,calc(100% - 2rem)); z-index:1000; pointer-events:none; }
    .settings-toasts .toast { box-sizing:border-box; width:100%; pointer-events:auto; box-shadow:0 4px 16px rgb(0 0 0 / .2); }
    .toast { padding:.75rem 1rem; border-radius:.375rem; font-size:.9rem; line-height:1.5; overflow-wrap:anywhere; display:none; }
  .toast-ok { background:#14532d; color:#4ade80; border:1px solid #166534; }
  .toast-err { background:#450a0a; color:#f87171; border:1px solid #7f1d1d; }
  .settings-tabbar { display:inline-flex; align-items:center; gap:.15rem; margin:.75rem 0 1rem; padding:.25rem; border:1px solid var(--tp-border); border-radius:.55rem; background:rgba(15,23,42,.80); }
  html[data-theme='light'] .settings-tabbar { background:#f8fafc; }
  .settings-tab { position:relative; min-height:2rem; padding:.35rem .7rem; border:0; border-radius:.38rem; background:transparent; color:var(--tp-muted); font-size:.78rem; cursor:pointer; }
  .settings-tab.is-active { background:var(--tp-raised); color:var(--tp-text); box-shadow:0 1px 2px rgba(0,0,0,.12); font-weight:650; }
  .settings-tab-dirty { position:absolute; top:.25rem; right:.25rem; width:.38rem; height:.38rem; border-radius:50%; background:#f59e0b; }
  .settings-tab-dirty[hidden] { display:none; }
  .settings-tab-panel { min-width:0; }
  .settings-tab-panel[hidden] { display:none; }
  .settings-tab-panel .settings-section { margin-bottom:1rem; }
  .settings-tab-panel input:not([type='checkbox']):not([type='radio']),.settings-tab-panel select,.settings-tab-panel textarea { border:1px solid var(--tp-border); border-radius:.38rem; background:var(--tp-raised); color:var(--tp-text); }
  .settings-tab-panel input:focus,.settings-tab-panel select:focus,.settings-tab-panel textarea:focus { outline:none; border-color:#06b6d4; box-shadow:0 0 0 2px rgba(6,182,212,.18); }
  .settings-sticky-save { position:sticky; bottom:.75rem; z-index:20; display:flex; align-items:center; justify-content:space-between; gap:.75rem; margin:1rem 0 .25rem; padding:.55rem .65rem; border:1px solid #0891b2; border-radius:.55rem; background:rgba(15,23,42,.96); box-shadow:0 10px 30px rgba(0,0,0,.28); }
  .settings-sticky-save[hidden] { display:none; }
  .settings-sticky-message { color:#fbbf24; font-size:.78rem; }
  .settings-sticky-actions { display:flex; gap:.5rem; }
  .settings-sticky-actions .btn { height:2rem; padding:.25rem .75rem; font-size:.78rem; }
  html[data-theme='light'] .settings-sticky-save { background:rgba(255,255,255,.97); box-shadow:0 10px 30px rgba(15,23,42,.16); }
  .settings-maintenance-banner { display:flex; align-items:center; gap:.65rem; flex-wrap:wrap; margin:.25rem 0 .75rem; padding:.55rem .75rem; border:1px solid rgba(245,158,11,.35); border-radius:.5rem; background:rgba(245,158,11,.10); color:#fcd34d; font-size:.78rem; }
  .settings-maintenance-banner[hidden] { display:none; }
  .settings-banner-action { min-height:1.8rem; padding:.25rem .55rem; border:1px solid rgba(245,158,11,.35); border-radius:.35rem; background:transparent; color:inherit; font-size:.75rem; text-decoration:none; cursor:pointer; }
  html[data-theme='light'] .settings-maintenance-banner { color:#92400e; background:#fffbeb; }
  #settings-setup-guide { height:2rem; display:inline-flex; align-items:center; }
  .destination-card-header { display:flex; align-items:center; justify-content:space-between; gap:.75rem; min-height:1.75rem; margin-bottom:.25rem; }
  .destination-card-header h3 { padding:0 !important; border:0 !important; }
  .destination-enable-row { display:flex; align-items:center; min-height:1.75rem; }
  .destination-card:not(.is-enabled) > :not(.destination-card-header):not(.destination-enable-row) { display:none; }
  .destination-card .destination-state { display:inline-flex; align-items:center; min-height:1.35rem; padding:.12rem .45rem; border:1px solid rgba(100,116,139,.30); border-radius:999px; color:var(--tp-muted); font-size:.72rem; white-space:nowrap; }
  .destination-card .destination-state.is-enabled { border-color:rgba(16,185,129,.35); background:rgba(16,185,129,.10); color:#34d399; }
  .destination-card .destination-state.is-enabled { color:#34d399; }
  @media(max-width:900px) { .settings-tabbar { display:flex; width:100%; overflow-x:auto; } .settings-tab { white-space:nowrap; } .settings-score-layout { grid-template-columns:1fr; } }
  @media(max-width:600px) { .settings-sticky-save { align-items:stretch; flex-direction:column; } .settings-sticky-actions { justify-content:flex-end; } }
  @media print { .settings-tabbar,.settings-sticky-save,.settings-maintenance-banner,.settings-page-utilities button,#settings-setup-guide { display:none !important; } .settings-tab-panel[hidden] { display:block !important; } }
</style>";

const SNMP_CONNECTION_HTML: &str = "<section class='settings-section'>
  <h2 data-i18n='snmp_connection_title'>Connection and Authentication</h2>
  <p class='field-hint' data-i18n='snmp_template_disclaimer'>TracePulse uses RFC-compliant baseline monitoring and automatically selects bundled vendor templates for recognized devices. When using proprietary vendor OIDs or third-party templates, please ensure compliance with your respective hardware vendor's EULA and support agreements. TraceWorks assumes no liability for unauthorized access to proprietary vendor metrics.</p>
  <form id='snmp-connection-form'>
    <div class='field-row'><div class='field-group'>
      <label for='community' data-i18n='default_community'>Default Community String</label>
      <input type='password' id='community' autocomplete='new-password' placeholder='Leave blank to keep existing' data-i18n-placeholder='secret_keep_existing'>
      <div class='field-hint' data-i18n='default_community_hint'>Used when no community is specified per device</div>
    </div></div>
    <button class='btn btn-primary' id='save-snmp-connection' type='submit' data-i18n='save_snmp_connection'>Save Connection Settings</button>
    <p id='snmp-connection-status' role='status' aria-live='polite'></p>
    <p id='snmp-connection-error' role='alert'></p>
  </form>
</section>";

const SETTINGS_HTML: &str = "<main>
<header class='settings-page-heading'><div><h1 data-i18n='settings_title'>Settings</h1><p data-i18n='settings_intro'>Manage monitoring, thresholds and retention settings.</p></div><div class='settings-page-utilities'><span id='settings-last-refreshed'></span><button id='settings-refresh' type='button' class='btn'><span data-i18n='settings_refresh_core'>Reload monitoring settings</span></button><button id='settings-setup-guide' type='button' class='btn btn-secondary setup-launch' data-i18n='setup_guide'>Setup Guide</button></div></header>

<div class='settings-section'>
  <h2 data-i18n='polling'>Polling</h2>
  <div class='field-row'>
    <div class='field-group'>
      <label data-i18n='polling_interval_label'>Polling Interval (seconds)</label>
      <input type='number' id='interval' min='5' max='600' step='5'>
      <div class='field-hint' data-i18n='polling_interval_hint'>Range: 5 – 600 seconds (default: 30)</div>
    </div>
  </div>
</div>

<div class='settings-section'>
  <h2 data-i18n='display'>Display</h2>
  <div class='field-row'>
  <div class='field-group'>
    <label data-i18n='time_zone'>Time Zone</label>
    <select id='timezone'>
      <option value='utc' data-i18n='timezone_utc'>UTC</option>
      <option value='jst' data-i18n='timezone_jst'>JST</option>
    </select>
    <div class='field-hint' data-i18n='time_zone_hint'>Controls how timestamps are shown in the web UI</div>
  </div>
  </div>
</div>

<div class='settings-section'>
  <h2 data-i18n='alert_thresholds'>Alert Thresholds</h2>
    <table class='metric-thresholds'>
        <thead><tr><th data-i18n='metric'>Metric</th><th>Warning (%)</th><th>Critical (%)</th></tr></thead>
        <tbody>
            <tr><th><label for='cpu_warning'>CPU</label></th><td><input type='number' id='cpu_warning' aria-label='CPU Warning (%)' min='0.01' max='100' step='0.01'></td><td><input type='number' id='cpu_critical' aria-label='CPU Critical (%)' min='0.01' max='100' step='0.01'></td></tr>
            <tr><th data-i18n='metric_memory'>Memory</th><td><input type='number' id='memory_warning' aria-label='Memory Warning (%)' min='0.01' max='100' step='0.01'></td><td><input type='number' id='memory_critical' aria-label='Memory Critical (%)' min='0.01' max='100' step='0.01'></td></tr>
            <tr><th data-i18n='metric_bandwidth'>Bandwidth Utilization</th><td><input type='number' id='bandwidth_warning' aria-label='Bandwidth Warning (%)' min='0.01' max='100' step='0.01'></td><td><input type='number' id='bandwidth_critical' aria-label='Bandwidth Critical (%)' min='0.01' max='100' step='0.01'></td></tr>
            <tr><th data-i18n='metric_error_rate'>Error Rate</th><td><input type='number' id='error_rate_warning' aria-label='Error Rate Warning (%)' min='0.01' max='100' step='0.01'></td><td><input type='number' id='error_rate_critical' aria-label='Error Rate Critical (%)' min='0.01' max='100' step='0.01'></td></tr>
        </tbody>
    </table>
  <div class='field-row'>
    <div class='field-group'>
      <label data-i18n='spike_threshold'>Spike Threshold (error count delta)</label>
      <input type='number' id='spike' min='1' step='1'>
      <div class='field-hint' data-i18n='spike_threshold_hint'>Alert when error count jumps by this amount between polls</div>
    </div>
  </div>
</div>
<div class='settings-section'>
    <h2 data-i18n='health_display'>Health Score (Display Only)</h2>
  <div class='field-row'>
    <div class='field-group'>
    <label for='warn_t' data-i18n='warning_threshold'>Warning Boundary (Healthy / Warning)</label>
      <input type='number' id='warn_t' min='1' max='100' step='1' oninput='updateBar()'>
    <div class='field-hint' data-i18n='warning_threshold_hint'>Score below this value turns the indicator yellow (Warning)</div>
    </div>
    <div class='field-group'>
    <label for='crit_t' data-i18n='critical_threshold'>Critical Boundary (Warning / Critical)</label>
      <input type='number' id='crit_t' min='0' max='99' step='1' oninput='updateBar()'>
    <div class='field-hint' data-i18n='critical_threshold_hint'>Score below this value turns the indicator red (Critical)</div>
    </div>
  </div>
  <div class='score-bar'>
    <span data-i18n='score_preview'>Score preview</span>
    <div class='threshold-visual' id='tbar' style='--warn:80%;--crit:60%'></div>
  </div>
  <div class='field-hint' style='margin-top:.5rem'>
    <span data-i18n='score_formula'>Health score (0–100) = 100 − error_rate×1.5 − bandwidth×0.3 − cpu/3 − memory/3</span><br>
        <span data-i18n='score_formula_units'>error_rate, bandwidth, cpu and memory are percentages (0–100); 1% is calculated as 1, not 0.01.</span>
    </div>
    <div id='bar-label' class='score-legend' aria-live='polite'>
        <div><span style='color:#4ade80' aria-hidden='true'>■</span> <span id='legend-healthy'></span></div>
        <div><span style='color:#f59e0b' aria-hidden='true'>■</span> <span id='legend-warning'></span></div>
        <div><span style='color:#ef4444' aria-hidden='true'>■</span> <span id='legend-critical'></span></div>
  </div>
</div>

<div class='settings-section'>
  <h2 data-i18n='data_retention'>Data Retention</h2>
  <div class='field-row'>
    <div class='field-group'>
      <label data-i18n='history_retention'>History Retention (days)</label>
      <input type='number' id='days' min='1' step='1'>
      <div class='field-hint' data-i18n='history_retention_hint'>Polling history older than this is purged automatically</div>
    </div>
  </div>
</div>

</main>";

const SETTINGS_ACTIONS_HTML: &str = "<div class='actions'>
    <button id='settings-save' class='btn btn-primary' onclick='saveSettings()' data-i18n='save_settings'>Save Settings</button>
    <button class='btn' onclick='resetDefaults()' data-i18n='reset_defaults'>Reset to Defaults</button>
</div>
<div class='settings-toasts'>
    <div class='toast toast-ok' id='toast-ok' role='status' aria-atomic='true' data-i18n='settings_saved'>Settings saved</div>
    <div class='toast toast-err' id='toast-err' role='alert' aria-atomic='true'></div>
</div>";

const DIAGNOSTICS_CSS: &str = "<style>
  .diag-grid { display:grid; grid-template-columns:1fr 1fr; gap:1rem; }
  .diag-card { background:#0f172a; border:1px solid #334155; border-radius:.5rem; padding:1rem; }
  .diag-card h3 { margin-bottom:.5rem; font-size:.9rem; color:#38bdf8; }
  .diag-kv { display:grid; grid-template-columns: 10rem 1fr; gap:.35rem .75rem; font-size:.9rem; }
  .diag-kv dt { color:#94a3b8; }
  .diag-kv dd { color:#f1f5f9; word-break:break-word; }
  .diag-table-scroll { width:100%; overflow-x:auto; }
  .diag-table-scroll:focus-visible { outline:2px solid var(--tp-accent); outline-offset:2px; }
  .probe-table { width:100%; border-collapse:collapse; margin-top:.75rem; }
  .probe-table th, .probe-table td { padding:.4rem .65rem; border-bottom:1px solid #334155; font-size:.8rem; white-space:nowrap; }
  .probe-table th { text-align:left; color:#94a3b8; background:#0f172a; font-size:.6875rem; font-weight:600; letter-spacing:.06em; text-transform:uppercase; }
  .probe-table td code, .probe-table td:nth-last-child(2) { font-family:ui-monospace,Consolas,monospace; font-variant-numeric:tabular-nums; }
  .probe-table tr.selected td { background:rgba(74,222,128,.08); }
  .diag-pill { display:inline-flex; align-items:center; padding:.15rem .45rem; border-radius:999px; font-size:.75rem; font-weight:700; }
  .diag-pill.ok { padding:0; background:transparent; color:#4ade80; }
  .diag-pill.na { padding:0; background:transparent; color:#94a3b8; font-weight:400; }
  .diag-pill.err { background:rgba(248,113,113,.12); border:1px solid rgba(248,113,113,.35); color:#f87171; }
  .diag-note { color:#94a3b8; font-size:.9rem; line-height:1.5; }
  .diag-page-description { margin:.25rem 0 1rem; font-size:.75rem; }
  .diag-progress { display:inline-flex; align-items:center; gap:.4rem; flex-wrap:wrap; min-width:0; color:#38bdf8; font-size:.9rem; font-weight:600; }
  .diag-error { color:#f87171; font-weight:600; }
  .diag-empty { color:#64748b; font-style:italic; }
  html[data-theme='light'] .diag-card { background:#fff; border-color:#cbd5e1; }
  html[data-theme='light'] .diag-kv dt { color:#64748b; }
  html[data-theme='light'] .diag-kv dd { color:#0f172a; }
  html[data-theme='light'] .probe-table th, html[data-theme='light'] .probe-table td { border-bottom-color:#e2e8f0; }
  html[data-theme='light'] .probe-table th { background:#fff; color:#64748b; }
  html[data-theme='light'] .probe-table tr.selected td { background:rgba(74,222,128,.12); }
  html[data-theme='light'] .diag-pill.ok { color:#15803d; }
  html[data-theme='light'] .diag-pill.na { color:#64748b; }
  html[data-theme='light'] .diag-pill.err { color:#b91c1c; }
  html[data-theme='light'] .diag-page-description { color:#536779; }
  @media print { .diag-table-scroll { overflow:visible; } .probe-table th, .probe-table td { white-space:normal; overflow-wrap:anywhere; } }
</style>";

const DEVICE_DETAIL_CSS: &str = "<style>
  /* このページはテーブル・グラフの情報量が多いため、共通レイアウトより幅広く画面幅に追従させる */
  body[data-title-key='device_title_prefix'] main { max-width: min(1800px, 96vw); width: 100%; }
  #device-identity { min-height:96px; }
  #device-identity-meta { display:flex; flex-wrap:wrap; gap:var(--tp-space-2); }
  .device-meta-item { box-sizing:border-box; display:flex; flex:1 1 9rem; min-width:0; flex-direction:column; gap:0; padding:var(--tp-space-1) var(--tp-space-2); border:1px solid var(--tp-border); border-radius:.5rem; background:var(--tp-raised); }
  .device-meta-label { color:var(--tp-muted); font-size:.78rem; }
  .device-meta-value { color:var(--tp-text); font-weight:600; overflow-wrap:anywhere; }
  .device-meta-value.is-unset { color:var(--tp-muted); }
  .device-meta-ip { flex:0 1 auto; max-width:100%; }
  .device-meta-ip-scroll { max-width:100%; overflow-x:auto; }
  .device-meta-ip-value { display:inline-block; flex-shrink:0; white-space:nowrap; font-family:Consolas,monospace; letter-spacing:normal; font-weight:600; color:var(--tp-text); }
  .device-identity-actions { display:flex; flex-wrap:wrap; align-items:center; gap:var(--tp-space-2); margin-top:var(--tp-space-1); }
  .device-identity-actions .device-tags { margin-top:0; }
  .device-identity-actions .device-tags:empty { display:none; }
  @media(max-width:600px) { #device-identity { min-height:160px; } }
  #device-snmp-profile { min-height:34px; margin:var(--tp-space-2) 0 var(--tp-space-4); font-size:var(--tp-text-sm); }
  .snmp-profile-bar, .snmp-profile-info, .snmp-profile-actions { display:flex; align-items:center; flex-wrap:wrap; gap:var(--tp-space-1) var(--tp-space-2); min-width:0; }
  .snmp-profile-bar { padding:var(--tp-space-1) var(--tp-space-2); border:1px solid var(--tp-border); border-radius:4px; background:var(--tp-raised); color:var(--tp-text); }
  .snmp-profile-info { flex:1 1 auto; overflow-wrap:anywhere; }
  .snmp-profile-label { color:var(--tp-muted); font-weight:600; }
  .snmp-profile-source { padding:0 var(--tp-space-1); border:1px solid var(--tp-border); border-radius:4px; color:var(--tp-text); }
  .snmp-profile-oid code, .snmp-profile-scope code { font-family:Consolas,monospace; letter-spacing:normal; overflow-wrap:anywhere; }
  .snmp-profile-actions { margin-left:auto; }
  .snmp-profile-actions a, .snmp-profile-actions button, .snmp-profile-actions summary { color:var(--tp-text); font:inherit; text-decoration:underline; text-underline-offset:2px; cursor:pointer; }
  #device-snmp-profile .snmp-profile-actions a { color:var(--tp-text); }
  .snmp-profile-actions button { padding:0; border:0; background:none; }
  .snmp-profile-actions button:disabled { opacity:.6; cursor:wait; }
  .snmp-profile-actions :is(a,button,summary):focus-visible { outline:2px solid var(--tp-accent); outline-offset:2px; }
  .snmp-profile-scope { max-width:100%; }
  .snmp-profile-scope-content { max-width:28rem; padding-top:var(--tp-space-1); color:var(--tp-text); overflow-wrap:anywhere; }
  .snmp-profile-scope-content p + p { margin-top:var(--tp-space-1); }
  #device-snmp-probe-error { flex-basis:100%; color:var(--tp-text); overflow-wrap:anywhere; }
  @media(max-width:600px) { #device-snmp-profile { min-height:108px; } }
  .loading-skeleton { display:block; height:.85rem; border-radius:.3rem; background:var(--tp-border,#334155); animation:skeleton-pulse 1.6s ease-in-out infinite; }
  .table-skeleton { width:80%; }
  .chart-wrap.is-loading { position:relative; }
  .chart-wrap.is-loading::after { content:''; position:absolute; left:10%; right:10%; top:45%; height:.85rem; border-radius:.3rem; background:var(--tp-border,#334155); animation:skeleton-pulse 1.6s ease-in-out infinite; pointer-events:none; }
  @keyframes skeleton-pulse { 50% { opacity:.45; } }
  @media(prefers-reduced-motion:reduce) { .loading-skeleton,.chart-wrap.is-loading::after { animation:none; } }
  .detail-section { background:#1e293b; border:1px solid #334155; border-radius:.5rem; padding:1.25rem 1.5rem; margin-bottom:1.5rem; }
  .detail-section h2 { font-size:.95rem; color:#38bdf8; margin-bottom:.85rem; border-bottom:1px solid #334155; padding-bottom:.4rem; }
  .hardware-status { display:flex; flex-wrap:wrap; gap:.75rem; }
  .hardware-card { min-width:190px; background:#0f172a; border:1px solid #334155; border-radius:.5rem; padding:.75rem; }
  .hardware-card.warn { border-color:#d97706; }
  .hardware-card.crit { border-color:#dc2626; }
  .hardware-card .label { font-size:.78rem; color:#94a3b8; margin-bottom:.25rem; }
  .hardware-card .value { font-size:.95rem; color:#f8fafc; }
  .hardware-card .state { font-size:.78rem; margin-top:.35rem; color:#cbd5e1; }
    .hardware-card .value.status-online { color:#4ade80; }
    .hardware-card .value.status-critical { color:#f87171; }
    .hardware-card .value.status-warning { color:#fbbf24; }
    .hardware-card .value.status-unknown { color:#94a3b8; }
    html[data-theme='light'] .hardware-card { background:#f8fafc; border-color:#cbd5e1; }
    html[data-theme='light'] .hardware-card .label { color:#64748b; }
    html[data-theme='light'] .hardware-card .value, html[data-theme='light'] .hardware-card .state { color:#0f172a; }
    html[data-theme='light'] .hardware-card.warn { background:#fff7ed; border-color:#fdba74; }
    html[data-theme='light'] .hardware-card.crit { background:#fef2f2; border-color:#fca5a5; }
    html[data-theme='light'] .hardware-card .value.status-online { color:#15803d; }
    html[data-theme='light'] .hardware-card .value.status-critical { color:#b91c1c; }
    html[data-theme='light'] .hardware-card .value.status-warning { color:#b45309; }
    html[data-theme='light'] .hardware-card .value.status-unknown { color:#64748b; }
  .chart-wrap { width:100%; overflow-x:auto; }
    .chart-history-controls, .chart-history-custom { display:flex; flex-wrap:wrap; gap:.75rem; align-items:end; }
    .chart-history-controls label { display:grid; gap:.25rem; font-size:.85rem; min-width:0; }
    .chart-history-controls input, .chart-history-controls select { box-sizing:border-box; max-width:100%; padding:.45rem; }
    .chart-history-custom[hidden] { display:none; }
    .chart-history-period { font-size:.8rem; color:var(--tp-muted,#94a3b8); overflow-wrap:anywhere; }
    #monitoring-history-error { color:#f87171; overflow-wrap:anywhere; }
    html[data-theme='light'] #monitoring-history-error { color:#b91c1c; }
    @media(max-width:600px) { .chart-history-controls, .chart-history-custom { align-items:stretch; flex-direction:column; } .chart-history-controls label { width:100%; } }
  .table-scroll { width:100%; overflow-x:auto; }
    .interface-table-scroll { max-height:clamp(380px,52vh,620px); overflow-y:auto; overflow-x:auto; }
    body main #if-table thead th { position:sticky; top:0; z-index:2; background:#0f172a; }
    html[data-theme='light'] body main #if-table thead th { background:#f1f5f9; }
  .chart-svg { width:100%; height:160px; background:#0f172a; border-radius:.375rem; display:block; }
  .chart-svg.chart-empty { opacity:.5; }
  .chart-legend { font-size:.75rem; font-weight:400; color:#64748b; margin-left:.5rem; }
  .iface-filter { display:flex; flex-wrap:wrap; gap:.45rem .85rem; margin:0 0 1rem; padding:.75rem .85rem; border:1px solid #334155; border-radius:.45rem; background:#0f172a; }
  .iface-filter-item { display:inline-flex; align-items:center; gap:.35rem; font-size:.84rem; color:#cbd5e1; white-space:nowrap; }
  .iface-filter-item input { accent-color:#38bdf8; }
    html[data-theme='light'] .iface-filter { border-color:#cbd5e1; background:#f8fafc; }
    html[data-theme='light'] .iface-filter-item { color:#334155; }
    html[data-theme='light'] .iface-filter-item input { accent-color:#148f83; }
  .iface-filter-actions { display:flex; gap:.5rem; align-items:center; margin:0 0 1rem; flex-wrap:wrap; }
  .iface-filter-note { font-size:.78rem; color:#64748b; }
  #if-table th, #alert-table th { cursor:default; white-space:nowrap; }
  #if-table { min-width:980px; table-layout:auto; overflow:visible; }
  #if-table th { min-width:6rem; white-space:nowrap; word-break:normal; line-height:1.15; font-size:.78rem; }
  #if-table th:first-child { min-width:2rem; }
  #if-table th:nth-child(2) { min-width:9rem; }
  #if-table td { vertical-align:top; white-space:normal; word-break:break-word; padding:.3rem .75rem; }
  .counter-cell { font-variant-numeric: tabular-nums; }
  .counter-total { color:#f1f5f9; }
  .counter-delta { margin-left:.35rem; font-size:.82rem; font-weight:700; }
  .counter-delta.none { color:#64748b; }
  .counter-delta.warn { color:#fbbf24; }
  .counter-delta.crit { color:#f87171; }
  .counter-delta.duplex { color:#a78bfa; }
  .diagnostic-badge { display:inline-block; padding:.2rem .55rem; border-radius:9999px; font-size:.76rem; font-weight:700; white-space:nowrap; }
  .diagnostic-badge.healthy { background:rgba(16,185,129,.15); color:#10b981; }
  .diagnostic-badge.l1_error { background:rgba(239,68,68,.15); color:#ef4444; }
  .diagnostic-badge.duplex_mismatch { background:rgba(139,92,246,.18); color:#8b5cf6; }
  .diagnostic-badge.congestion { background:rgba(245,158,11,.15); color:#f59e0b; }
  .diagnostic-badge.down { background:rgba(107,114,128,.2); color:#9ca3af; }
  .row-warn td { background: rgba(245, 158, 11, .08); }
  .row-crit td { background: rgba(248, 113, 113, .10); }
  .pred-badge { display:inline-block; margin-left:.3rem; padding:.12rem .4rem; border-radius:999px; background:rgba(251,191,36,.16); color:#fbbf24; font-size:.72rem; font-weight:700; }
  .dom-meter { display:inline-flex; align-items:center; gap:.35rem; min-width:7rem; }
  .dom-meter-track { width:4rem; height:.42rem; border-radius:999px; background:#334155; overflow:hidden; }
  .dom-meter-fill { height:100%; background:#fbbf24; }
  .dom-meter-fill.ok { background:#4ade80; }
  .link-up { color:#4ade80; font-weight:600; }
  .link-down { color:#f87171; font-weight:600; }
  .sev-warning { color:#f59e0b; }
  .sev-critical { color:#f87171; }
  .sev-info { color:#64748b; }
  .no-data { color:#475569; font-style:italic; padding:.5rem 0; }
  #dev-title { font-size:1.4rem; width:min(24rem,70vw); overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  #dev-status { min-width:4.5rem; }
  #device-refresh { box-sizing:border-box; width:26rem; }
  @media(max-width:600px) { #device-refresh { width:100%; min-height:3em; } }
  #spike-table th { white-space:nowrap; }
  /* 破損パケット内訳（EtherLike-MIB Error Breakdown）: ホバーポップオーバー */
  .err-cell { position:relative; cursor:help; border-bottom:1px dotted #64748b; }
    .err-pop { display:none; position:fixed; inset:auto; margin:0; box-sizing:border-box; width:min(20rem,calc(100vw - 16px)); min-width:0; max-height:calc(100dvh - 16px); overflow:auto; overscroll-behavior:contain; z-index:1000; background:#0f172a; border:1px solid #334155; border-radius:.4rem; padding:.55rem .7rem; font-size:.78rem; color:#cbd5e1; box-shadow:0 8px 20px rgba(0,0,0,.35); white-space:normal; }
    .err-pop.is-open { display:block; }
  .err-pop-title { font-weight:700; color:#f1f5f9; margin-bottom:.3rem; }
  .err-pop-row { display:flex; justify-content:space-between; gap:.75rem; padding:.1rem 0; }
  .err-pop-row .n { color:#94a3b8; }
    .err-pop-row .n { min-width:0; overflow-wrap:anywhere; }
    .err-pop-row .v { flex-shrink:0; font-variant-numeric:tabular-nums; }
    .err-pop-divider { border-top:1px solid #334155; margin:.35rem 0; }
  /* 破損パケット内訳カード: セレクタ + Stacked Bar + 数値テーブル */
  .error-breakdown { display:flex; flex-direction:column; gap:.85rem; }
  .error-breakdown-select { display:flex; align-items:center; gap:.6rem; flex-wrap:wrap; }
  .error-breakdown-select select { background:#0f172a; border:1px solid #334155; color:#f1f5f9; padding:.4rem .6rem; border-radius:.375rem; font-size:.88rem; }
  .breakdown-bar { display:flex; width:100%; height:1.6rem; border-radius:.375rem; overflow:hidden; background:#0f172a; border:1px solid #334155; }
  .breakdown-bar-seg { height:100%; }
  .breakdown-bar-seg.fcs { background:#f87171; }
  .breakdown-bar-seg.alignment { background:#fbbf24; }
  .breakdown-bar-seg.frametoolong { background:#a78bfa; }
  .breakdown-bar-seg.macreceive { background:#38bdf8; }
  .breakdown-legend { display:flex; flex-wrap:wrap; gap:.9rem; font-size:.8rem; color:#cbd5e1; }
  .breakdown-legend .swatch { display:inline-block; width:.7rem; height:.7rem; border-radius:.2rem; margin-right:.35rem; vertical-align:middle; }
  .breakdown-table { width:100%; border-collapse:collapse; }
  .breakdown-table th, .breakdown-table td { padding:.5rem .65rem; border-bottom:1px solid #334155; font-size:.85rem; text-align:left; }
  .breakdown-table th { color:#94a3b8; font-weight:600; }
    html[data-theme='light'] .err-pop { background:#fff; border-color:#cbd5e1; color:#334155; box-shadow:0 8px 20px rgba(15,23,42,.16); }
    html[data-theme='light'] .err-pop-title { color:#152337; }
    html[data-theme='light'] .err-pop-row .n { color:#64748b; }
    html[data-theme='light'] .err-pop-divider { border-top-color:#cbd5e1; }
    html[data-theme='light'] .error-breakdown-select select { background:#fff; border-color:#cbd5e1; color:#0f172a; }
    html[data-theme='light'] .breakdown-bar { background:#f1f5f9; border-color:#cbd5e1; }
    html[data-theme='light'] .breakdown-legend { color:#334155; }
    html[data-theme='light'] .breakdown-table th, html[data-theme='light'] .breakdown-table td { border-bottom-color:#e2e8f0; }
    html[data-theme='light'] .breakdown-table th { color:#64748b; }
    .traffic-protocols { display:grid; grid-template-columns:repeat(12,minmax(0,1fr)); gap:1rem; align-items:stretch; }
    .traffic-card { min-width:0; background:rgba(15,23,42,.6); border:1px solid #334155; border-radius:.5rem; padding:1rem; }
    .traffic-card h3 { margin:0 0 .75rem; color:#e2e8f0; font-size:.95rem; }
    .traffic-summary-card, .traffic-talkers-card { grid-column:span 12; }
    .traffic-timeseries-card { grid-column:span 8; }
    .traffic-protocol-card { grid-column:span 4; }
    .traffic-applications-card, .traffic-endpoints-card { grid-column:span 4; }
    .traffic-controls { display:flex; align-items:center; flex-wrap:wrap; gap:.35rem; margin-bottom:.8rem; }
    .traffic-card-label { color:#94a3b8; font-size:.72rem; font-weight:600; text-transform:uppercase; letter-spacing:.04em; margin-right:.2rem; }
    .traffic-refresh-select { background:#334155; color:#cbd5e1; border:1px solid #475569; border-radius:.3rem; padding:.3rem .45rem; font-size:.75rem; }
    .traffic-controls button { background:#334155; color:#cbd5e1; border:1px solid #475569; border-radius:.3rem; padding:.3rem .55rem; font-size:.75rem; cursor:pointer; }
    .traffic-controls button:hover { background:#475569; color:#fff; }
    .traffic-controls button[aria-pressed='true'] { font-weight:700; text-decoration:underline; }
    .traffic-kpi-row { display:grid; grid-template-columns:repeat(4,minmax(0,1fr)); gap:.75rem; }
    .traffic-kpi-row div { display:grid; gap:.2rem; padding:.65rem .75rem; background:rgba(30,41,59,.62); border-radius:.35rem; }
    .traffic-kpi-row span { color:#94a3b8; font-size:.72rem; }
    .traffic-kpi-row strong { color:#f8fafc; font-size:1.05rem; font-weight:600; }
  .traffic-donut-wrap { display:flex; align-items:center; gap:1rem; min-height:180px; }
  .traffic-donut { width:150px; height:150px; border-radius:50%; background:conic-gradient(#38bdf8 0 100%); position:relative; flex:0 0 auto; }
  .traffic-donut::after { content:''; position:absolute; inset:32px; border-radius:50%; background:#1e293b; }
  .traffic-legend { display:grid; gap:.35rem; font-size:.8rem; color:#cbd5e1; }
    .traffic-legend-item { display:flex; justify-content:space-between; gap:.75rem; align-items:center; }
  .traffic-legend-swatch { width:.7rem; height:.7rem; border-radius:.15rem; }
    .traffic-scroll-panel { max-height:260px; overflow-y:auto; padding-right:.25rem; }
    .traffic-share-list { display:grid; gap:.7rem; }
    .traffic-share-item { display:grid; gap:.3rem; }
    .traffic-share-label { display:flex; justify-content:space-between; gap:.6rem; color:#cbd5e1; font-size:.78rem; }
    .traffic-share-label span:last-child { color:#94a3b8; white-space:nowrap; }
    .traffic-share-track { height:.35rem; overflow:hidden; border-radius:999px; background:#1e293b; }
    .traffic-share-track span { display:block; height:100%; border-radius:inherit; background:#38bdf8; }
    .traffic-table-scroll { overflow-x:auto; }
    .traffic-timeseries-scroll { max-height:260px; overflow:auto; }
  .talker-table { width:100%; border-collapse:collapse; }
  .talker-table th, .talker-table td { padding:.45rem .55rem; border-bottom:1px solid #334155; text-align:left; font-size:.8rem; }
  .talker-table th { color:#94a3b8; }
    .traffic-talkers-table { min-width:980px; }
  .traffic-empty { color:#64748b; font-style:italic; padding:.75rem 0; }
  .traffic-error { color:#fca5a5; overflow-wrap:anywhere; }
  html[data-theme='light'] .traffic-error { color:#b91c1c; }
  .traffic-note { margin:-.35rem 0 .85rem; color:#94a3b8; font-size:.82rem; }
    html[data-theme='light'] .traffic-card { background:#fff; border-color:#d5e0e8; }
    html[data-theme='light'] .traffic-card h3 { color:#152337; }
    html[data-theme='light'] .traffic-card-label { color:#5d7084; }
    html[data-theme='light'] .traffic-refresh-select { background:#fff; border-color:#cbd8e2; color:#152337; }
    html[data-theme='light'] .traffic-controls button { background:#edf3f6; border-color:#cbd8e2; color:#33495e; }
    html[data-theme='light'] .traffic-controls button:hover { background:#dfe9ee; color:#152337; }
    html[data-theme='light'] .traffic-kpi-row div { background:#f1f5f9; }
    html[data-theme='light'] .traffic-kpi-row span, html[data-theme='light'] .traffic-share-label span:last-child { color:#5d7084; }
    html[data-theme='light'] .traffic-kpi-row strong { color:#152337; }
    html[data-theme='light'] .traffic-legend, html[data-theme='light'] .traffic-share-label { color:#33495e; }
    html[data-theme='light'] .traffic-share-track { background:#e2e8f0; }
    html[data-theme='light'] .traffic-donut::after { background:#fff; }
    html[data-theme='light'] .talker-table th { color:#42576b; }
    html[data-theme='light'] .traffic-note { color:#5d7084; }
    @media (max-width:900px) { .traffic-timeseries-card, .traffic-protocol-card { grid-column:span 12; } }
    @media (max-width:760px) { .traffic-protocols { grid-template-columns:1fr; } .traffic-summary-card, .traffic-timeseries-card, .traffic-protocol-card, .traffic-applications-card, .traffic-endpoints-card, .traffic-talkers-card { grid-column:span 1; } .traffic-kpi-row { grid-template-columns:repeat(2,minmax(0,1fr)); } .traffic-donut-wrap { justify-content:center; flex-wrap:wrap; } }
</style>";

const ALERTS_CSS: &str = "<style>
    .alerts-page-header { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:.6rem; margin-bottom:.75rem; }
    .alerts-page-header h1 { margin:0; }
    .alerts-refresh-bar { display:flex; align-items:center; justify-content:flex-end; gap:.6rem; }
    .alerts-last-refreshed { color:var(--tp-muted); font: .75rem ui-monospace,Consolas,monospace; font-variant-numeric:tabular-nums; }
    #alerts-page { display:grid; min-width:0; gap:var(--tp-space-4); }
    #alerts-page .alerts-overview { display:flex; align-items:center; justify-content:space-between; gap:var(--tp-space-4); flex-wrap:wrap; padding:var(--tp-space-4); border:1px solid var(--tp-border); border-radius:8px; background:var(--tp-surface); }
    #alerts-page .alerts-stats, #alerts-page .alerts-toolbar { display:flex; align-items:center; gap:var(--tp-space-3); flex-wrap:wrap; }
    #alerts-page .alerts-stat { display:grid; min-width:8rem; gap:var(--tp-space-1); padding:var(--tp-space-2) var(--tp-space-3); border:1px solid var(--tp-border); border-radius:6px; background:var(--tp-raised); }
    #alerts-page .alerts-stat span { color:var(--tp-muted); font-size:.78rem; }
    #alerts-page .alerts-stat strong { color:var(--tp-text); font-size:1.2rem; }
    #alerts-page .alerts-filter-form { display:grid; grid-template-columns:minmax(12rem,2fr) repeat(3,minmax(8rem,1fr)) auto; align-items:end; gap:var(--tp-space-3); padding:var(--tp-space-4); border:1px solid var(--tp-border); border-radius:8px; background:var(--tp-surface); }
    #alerts-page .alerts-filter-field { display:flex; min-width:0; flex-direction:column; gap:var(--tp-space-1); }
    #alerts-page .alerts-filter-field label { color:var(--tp-muted); font-size:.8rem; font-weight:600; }
    #alerts-page .alerts-filter-caption { color:var(--tp-muted); font-size:.8rem; font-weight:600; }
    #alerts-page .alerts-status-filters { display:flex; flex-wrap:wrap; gap:2px; padding:3px; border:1px solid var(--tp-border); border-radius:8px; background:var(--tp-surface); }
    #alerts-page .alerts-status-filters button { flex:1; padding:.4rem .55rem; border:0; border-radius:6px; background:transparent; color:var(--tp-muted); font:inherit; font-size:.75rem; white-space:nowrap; cursor:pointer; }
    #alerts-page .alerts-status-filters button[aria-pressed=true] { background:var(--tp-raised); color:var(--tp-text); }
    #alerts-page .alerts-status-filters button:hover { color:var(--tp-text); }
    #alerts-page .alerts-filter-field :is(input,select) { box-sizing:border-box; width:100%; min-width:0; min-height:2.55rem; padding:.5rem .65rem; }
    #alerts-page .alerts-search { display:flex; align-items:center; gap:6px; padding:0 8px; border:1px solid var(--tp-border); border-radius:5px; background:var(--tp-surface); }
    #alerts-page .alerts-search:focus-within { outline:2px solid var(--tp-accent); outline-offset:1px; }
    #alerts-page .alerts-search svg { width:16px; height:16px; flex:none; color:var(--tp-muted); }
    #alerts-page .alerts-search input { flex:1; min-width:0; border:0; outline:0; background:transparent; }
    #alerts-page .alerts-search input::-webkit-search-cancel-button { display:none; }
    #alerts-page .alerts-search-clear { border:0; background:transparent; color:var(--tp-muted); font:inherit; cursor:pointer; }
    #alerts-page .alerts-search-clear[hidden] { display:none; }
    #alerts-page .alerts-table-scroll { width:100%; min-width:0; max-width:100%; overflow-x:auto; overflow-y:hidden; border:1px solid var(--tp-border); border-radius:8px; background:var(--tp-surface); }
    #alerts-page .alerts-table { width:100%; min-width:1100px; table-layout:fixed; margin:0; border:0; border-radius:0; }
    #alerts-page .alerts-table th, #alerts-page .alerts-table td { padding:var(--tp-space-2); vertical-align:top; overflow-wrap:anywhere; }
    #alerts-page .alerts-table th { text-transform:uppercase; letter-spacing:.035em; font-size:.72rem; }
    #alerts-page .alerts-table th:nth-child(1) { width:12%; }
    #alerts-page .alerts-table th:nth-child(2) { width:13%; }
    #alerts-page .alerts-table th:nth-child(3) { width:11%; }
    #alerts-page .alerts-table th:nth-child(4) { width:14%; }
    #alerts-page .alerts-table th:nth-child(5) { width:9%; }
    #alerts-page .alerts-table th:nth-child(6) { width:16%; }
    #alerts-page .alerts-table th:nth-child(7) { width:13%; }
    #alerts-page .alerts-table th:nth-child(8) { width:12%; }
    #alerts-page :is(.alerts-stat strong,.alerts-time-cell,.alerts-ip-cell,.alerts-acknowledged-at-cell,.alerts-pagination) { font-variant-numeric:tabular-nums; }
    #alerts-page .alerts-ip-cell { font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; font-size:.78rem; }
    #alerts-page .alerts-status-cell, #alerts-page .alerts-acknowledged-at-cell { text-align:center; }
    #alerts-page .alerts-ack-button { display:inline-flex; align-items:center; justify-content:center; gap:var(--tp-space-1); max-width:100%; min-height:2rem; padding:var(--tp-space-1); border:0; background:transparent; color:#7dd3fc; font-weight:600; text-decoration:underline; white-space:normal; overflow-wrap:anywhere; cursor:pointer; }
    #alerts-page .alerts-ack-button:hover:not(:disabled) { background:var(--tp-raised); }
    #alerts-page .alerts-ack-button:disabled { cursor:not-allowed; opacity:.65; }
    #alerts-page .alerts-ack-button:not(:disabled) { opacity:0; }
    #alerts-page tr:hover .alerts-ack-button:not(:disabled), #alerts-page tr:focus-within .alerts-ack-button:not(:disabled) { opacity:1; }
    @media (hover:none) { #alerts-page .alerts-ack-button:not(:disabled) { opacity:1; } }
    #alerts-page .alerts-ack-icon { line-height:1; }
    html[data-theme='light'] #alerts-page .alerts-ack-button { color:#0f766e; }
    #alerts-page .alerts-table tr.alert-unacknowledged td:first-child { border-left:3px solid #f59e0b; }
    #alerts-page .alert-severity, #alerts-page .alert-acknowledged { display:inline-block; box-sizing:border-box; max-width:100%; padding:var(--tp-space-1) var(--tp-space-2); border:1px solid var(--tp-border); border-radius:12px; background:var(--tp-raised); color:var(--tp-text); font-size:.75rem; font-weight:650; overflow-wrap:anywhere; }
    #alerts-page .alert-severity.sev-critical { border-color:#ef4444; background:#3a202a; color:#fca5a5; }
    #alerts-page .alert-severity.sev-warning { border-color:#f59e0b; background:#4b3213; color:#fcd34d; }
    #alerts-page .alert-pending { display:inline-block; padding:2px 6px; border:1px solid #b7791f; border-radius:999px; background:#4b3213; color:#fcd34d; font-size:.72rem; }
    #alerts-page .alert-severity.sev-info { border-color:#38bdf8; background:#123448; color:#7dd3fc; }
    #alerts-page .alert-acknowledged { border-color:#10b981; background:#123c35; color:#6ee7b7; }
    html[data-theme='light'] #alerts-page .alert-severity.sev-critical { background:#fef2f2; color:#b91c1c; }
    html[data-theme='light'] #alerts-page .alert-severity.sev-warning { background:#fffbeb; color:#92400e; }
    html[data-theme='light'] #alerts-page .alert-pending { background:#fffbeb; color:#92400e; }
    html[data-theme='light'] #alerts-page .alert-severity.sev-info { background:#eff6ff; color:#1d4ed8; }
    html[data-theme='light'] #alerts-page .alert-acknowledged { background:#ecfdf5; color:#047857; }
    #alerts-page .alerts-table td { vertical-align:middle; white-space:nowrap; height:36px; box-sizing:border-box; }
    #alerts-page .alerts-table { table-layout:auto; }
    #alerts-page .alerts-device-cell, #alerts-page .alerts-details-cell { max-width:14rem; overflow:hidden; text-overflow:ellipsis; }
    #alerts-page .alerts-table tbody tr:hover { background:var(--tp-raised); }
    #alerts-page .alert-acknowledged, #alerts-page .alert-severity.sev-info { border:0; background:transparent; color:var(--tp-muted); padding:0; }
    html[data-theme='light'] #alerts-page .alert-acknowledged, html[data-theme='light'] #alerts-page .alert-severity.sev-info { background:transparent; color:#047857; }
    #alerts-page .alert-acknowledged-row .alert-severity { border:0; background:transparent; color:var(--tp-muted); padding:0; }
    html[data-theme='light'] #alerts-page .alert-acknowledged-row .alert-severity { background:transparent; color:var(--tp-muted); }
    #alerts-page .alerts-empty .btn { display:inline-block; margin-left:var(--tp-space-3); }
    #alerts-page .alerts-pagination { display:flex; align-items:center; justify-content:space-between; gap:.75rem; flex-wrap:wrap; }
    #alerts-page .alerts-page-controls { display:flex; align-items:center; gap:.6rem; }
    #alerts-page .alerts-page-controls label { display:flex; align-items:center; gap:.4rem; color:var(--tp-muted); font-size:.82rem; }
    #alerts-page .alerts-page-controls select { padding:.35rem .5rem; border:1px solid var(--tp-border); border-radius:5px; background:var(--tp-raised); color:var(--tp-text); }
    #alerts-page .alerts-danger-zone { margin-top:var(--tp-space-4); padding-top:var(--tp-space-4); border-top:1px solid var(--tp-border); }
    #alerts-page .btn-row-danger { border:1px solid var(--tp-danger-text); background:var(--tp-danger-bg); color:var(--tp-danger-text); }
    #alerts-page .btn-row-danger:hover:not(:disabled) { text-decoration:underline; }
    #alerts-page .alerts-error { margin:0; color:#f87171; overflow-wrap:anywhere; }
    html[data-theme='light'] #alerts-page .alerts-error { color:#b91c1c; }
    #alerts-page .alerts-dialog { width:min(30rem,calc(100% - 2rem)); padding:1.25rem; border:1px solid var(--tp-border); border-radius:10px; background:var(--tp-surface); color:var(--tp-text); box-shadow:0 16px 48px rgb(0 0 0 / .35); }
    #alerts-page .alerts-dialog::backdrop { background:rgb(2 6 23 / .65); }
    #alerts-page .alerts-dialog h2 { margin:0 0 .5rem; }
    #alerts-page .alerts-dialog p { color:var(--tp-muted); }
    #alerts-page .alerts-dialog-actions { display:flex; justify-content:flex-end; gap:.6rem; flex-wrap:wrap; margin-top:1rem; }
    @media(max-width:900px) { #alerts-page .alerts-filter-form { grid-template-columns:repeat(2,minmax(0,1fr)); } }
    @media(max-width:600px) {
      #alerts-page .alerts-overview { align-items:stretch; }
      #alerts-page .alerts-toolbar { display:grid; grid-template-columns:1fr; }
      #alerts-page .alerts-filter-form { grid-template-columns:1fr; }
      #alerts-page .alerts-pagination { align-items:flex-start; flex-direction:column; }
      #alerts-page .alerts-page-controls { width:100%; justify-content:space-between; }
    }
</style>";

const DEVICE_DETAIL_BUNDLE_JS: &str = include_str!("../../frontend/dist/device-detail.js");
const DASHBOARD_BUNDLE_JS: &str = include_str!("../../frontend/dist/dashboard.js");
const ALERTS_BUNDLE_JS: &str = include_str!("../../frontend/dist/alerts.js");
pub const fn notification_settings_html() -> &'static str {
    include_str!("../../frontend/fragments/notifications.html")
}
const SETTINGS_BUNDLE_JS: &str = include_str!("../../frontend/dist/settings.js");
const NOTIFICATIONS_BUNDLE_JS: &str = include_str!("../../frontend/dist/notifications.js");
const MAINTENANCE_BUNDLE_JS: &str = include_str!("../../frontend/dist/maintenance.js");
const DIAGNOSTICS_BUNDLE_JS: &str = include_str!("../../frontend/dist/diagnostics.js");
const SNMP_DEFINITIONS_BUNDLE_JS: &str = include_str!("../../frontend/dist/snmp-definitions.js");
const DISCOVERY_BUNDLE_JS: &str = include_str!("../../frontend/dist/discovery.js");
const TOPOLOGY_BUNDLE_JS: &str = include_str!("../../frontend/dist/topology.js");
const THEME_BUNDLE_JS: &str = include_str!("../../frontend/dist/theme.js");
const I18N_BUNDLE_JS: &str = include_str!("../../frontend/dist/i18n.js");
const TRACEPULSE_LOGO_SVG: &str = include_str!("../../frontend/assets/TracePulse-logo-dark.svg");
const TRACEPULSE_LOGO_LIGHT_SVG: &str =
    include_str!("../../frontend/assets/TracePulse-logo-light.svg");
const FAVICON_SVG: &str = include_str!("../../frontend/assets/favicon.svg");
const FAVICON_ICO: &[u8] = include_bytes!("../../frontend/assets/favicon.ico");
const FAVICON_DARK_ICO: &[u8] = include_bytes!("../../frontend/assets/favicon-dark.ico");
const APPLE_TOUCH_ICON_PNG: &[u8] = include_bytes!("../../frontend/assets/apple-touch-icon.png");
const BRAND_HEAD_HTML: &str = "<link rel='icon' href='/favicon.svg?v=3' type='image/svg+xml'><link rel='icon' href='/favicon.ico?v=3' type='image/x-icon' media='(prefers-color-scheme: light)'><link rel='icon' href='/favicon-dark.ico?v=3' type='image/x-icon' media='(prefers-color-scheme: dark)'><link rel='apple-touch-icon' href='/apple-touch-icon.png?v=3'>";

const DASHBOARD_CSS: &str = "<style>
    .dashboard-page-heading { display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:.75rem; }
    .dashboard-page-heading h1 { margin:0; }
    .dashboard-page-heading p { margin:.3rem 0 0; color:var(--tp-muted); font-size:.75rem; }
    .dashboard-utilities { display:flex; flex-wrap:wrap; align-items:center; gap:.75rem; }
    .dashboard-utilities #last-refreshed { color:var(--tp-muted); font: .75rem monospace; font-variant-numeric:tabular-nums; }
    .dashboard-utilities button { height:2rem; padding:0 .75rem; display:inline-flex; align-items:center; gap:.4rem; }
    .dashboard-device-management .dashboard-search { position:relative; flex:1 1 20rem; max-width:32rem; min-width:0; }
    .dashboard-device-management .device-toolbar .dashboard-search input { height:2.25rem; padding:0 2.2rem; }
    .dashboard-search-icon { position:absolute; top:50%; left:.7rem; width:1rem; height:1rem; transform:translateY(-50%); color:var(--tp-muted); pointer-events:none; }
    .dashboard-device-management .device-toolbar .dashboard-search-clear { position:absolute; right:.3rem; top:50%; transform:translateY(-50%); padding:0 .35rem; border:0; background:transparent; color:var(--tp-muted); cursor:pointer; font-size:1.15rem; }
    .dashboard-status-filter { display:inline-flex; flex-wrap:wrap; gap:.15rem; padding:.2rem; border:1px solid var(--tp-border); border-radius:.5rem; background:var(--tp-surface); }
    .dashboard-device-management .device-toolbar .dashboard-status-filter button { min-height:2rem; padding:.2rem .55rem; border:0; border-radius:.3rem; background:transparent; color:var(--tp-muted); font-size:.75rem; }
    .dashboard-device-management .device-toolbar .dashboard-status-filter button[aria-pressed='true'] { background:var(--tp-raised); color:var(--tp-text); font-weight:600; }
    #dashboard-selection { display:flex; flex-wrap:wrap; align-items:center; gap:.6rem; padding:.5rem .75rem; margin-bottom:.5rem; border:1px solid var(--tp-border); border-radius:.5rem; }
    #dashboard-selection[hidden],.dashboard-search-clear[hidden] { display:none; }
    .summary-cards { gap:var(--tp-space-2); margin-bottom:var(--tp-space-4); }
    body main .summary-cards .card { min-width:110px; padding:var(--tp-space-2) var(--tp-space-4); text-align:left; }
    body main .summary-cards .card-num { color:var(--tp-text); font-family:ui-monospace,SFMono-Regular,Consolas,\"Liberation Mono\",monospace; font-size:var(--tp-text-lg); font-weight:700; font-variant-numeric:tabular-nums; }
    .summary-cards .card-label { color:var(--tp-muted); font-size:var(--tp-text-sm); margin-top:var(--tp-space-1); }
    body main .summary-cards .card { position:relative; cursor:pointer; transition:border-color .15s ease,background-color .15s ease,box-shadow .15s ease; }
    body main .summary-cards .card.card-spike { cursor:default; }
    body main .summary-cards .card.is-selected { box-shadow:0 0 0 1px var(--tp-accent); }
    body main .summary-cards .card.is-zero .card-num { color:#64748b !important; }
    body main .summary-cards .card-total .card-num { color:var(--tp-text); }
    body main .summary-cards .card-online.is-active { border-color:rgba(16,185,129,.25); }
    body main .summary-cards .card-online.is-active .card-num { color:#34d399; }
    body main .summary-cards .card-warning.is-active { border-color:rgba(245,158,11,.40); background:rgba(245,158,11,.10); }
    body main .summary-cards .card-warning.is-active .card-num { color:#fbbf24; }
    body main .summary-cards .card-critical.is-active { border-color:rgba(244,63,94,.40); background:rgba(244,63,94,.10); }
    body main .summary-cards .card-critical.is-active .card-num { color:#fb7185; }
    body main .summary-cards .card-offline.is-active { border-color:rgba(239,68,68,.40); background:rgba(239,68,68,.10); }
    body main .summary-cards .card-offline.is-active .card-num { color:#f87171; }
    body main .summary-cards .card-spike.is-active { border-color:rgba(249,115,22,.40); background:rgba(249,115,22,.10); }
    body main .summary-cards .card-spike.is-active .card-num { color:#fb923c; }
    .summary-cards .card-status-dot { display:inline-block; width:.5rem; height:.5rem; margin-right:.35rem; border-radius:999px; vertical-align:.05em; }
    .summary-cards .online-dot.dot-active { background:#34d399; }
    .summary-cards .online-dot.dot-zero { background:rgba(52,211,153,.40); }
    .summary-cards .warning-dot.dot-active { background:#fbbf24; }
    .summary-cards .warning-dot.dot-zero { background:rgba(251,191,36,.40); }
    .summary-cards .critical-dot.dot-active { background:#f43f5e; }
    .summary-cards .critical-dot.dot-zero { background:rgba(244,63,94,.40); }
    .summary-cards .offline-dot.dot-active { background:#ef4444; }
    .summary-cards .offline-dot.dot-zero { background:rgba(239,68,68,.40); }
    .summary-cards .spike-dot.dot-active { background:#fb923c; }
    .summary-cards .spike-dot.dot-zero { background:rgba(251,146,60,.40); }
    html[data-theme='light'] body main .summary-cards .card-online.is-active .card-num { color:#059669; }
    html[data-theme='light'] body main .summary-cards .card-warning.is-active .card-num { color:#d97706; }
    html[data-theme='light'] body main .summary-cards .card-critical.is-active .card-num { color:#e11d48; }
    html[data-theme='light'] body main .summary-cards .card-offline.is-active .card-num { color:#dc2626; }
    html[data-theme='light'] body main .summary-cards .card-spike.is-active .card-num { color:#ea580c; }
    html[data-theme='light'] body main .summary-cards .card-total .card-num { color:#0f172a; }
    .dashboard-device-management { margin-top:var(--tp-space-4); }
    .dashboard-device-management .device-toolbar { gap:var(--tp-space-2); margin:var(--tp-space-3) 0; }
    .dashboard-device-management .device-toolbar [role=alert] { color:var(--tp-danger-text); }
    .dashboard-table-scroll #dash-table { font-variant-numeric:tabular-nums; }
    .dashboard-table-scroll #dash-table thead th { font-size:.6875rem; letter-spacing:.05em; text-transform:uppercase; }
    .dashboard-table-scroll #dash-table td { padding:.34rem .6rem; white-space:nowrap; }
    .dashboard-table-scroll #dash-table td:nth-child(7),.dashboard-table-scroll #dash-table td:nth-child(8) { font-family:ui-monospace,Consolas,monospace; }
    .dashboard-table-scroll #dash-table .device-tags { flex-wrap:nowrap; margin-top:0; }
    .dashboard-table-scroll #dash-table td:nth-child(6) .status-online { padding:0; border:0; background:transparent; color:var(--tp-ok-text); }
    .dashboard-table-scroll #dash-table td:nth-child(6) .status-online::before { content:''; display:inline-block; width:7px; height:7px; margin-right:.4rem; border-radius:50%; background:currentColor; vertical-align:middle; }
    .dashboard-table-scroll #dash-table td:nth-child(6) :is(.status-warning,.status-critical,.status-offline) { display:inline-block; padding:.12rem .45rem; border:1px solid; border-radius:999px; font-size:.75rem; }
    .dashboard-table-scroll #dash-table td:nth-child(6) .status-warning { color:#fcd34d; border-color:#92400e; background:rgba(245,158,11,.12); }
    .dashboard-table-scroll #dash-table td:nth-child(6) :is(.status-critical,.status-offline) { color:#fca5a5; border-color:#991b1b; background:rgba(239,68,68,.12); }
    html[data-theme='light'] .dashboard-table-scroll #dash-table td:nth-child(6) .status-warning { color:#92400e; }
    html[data-theme='light'] .dashboard-table-scroll #dash-table td:nth-child(6) :is(.status-critical,.status-offline) { color:#991b1b; }
    .dashboard-table-scroll #dash-table .device-action-button { padding:.25rem .5rem; }
    @media (hover:hover) { .dashboard-table-scroll #dash-table .device-action-button { opacity:0; } .dashboard-table-scroll #dash-table tr:hover .device-action-button,.dashboard-table-scroll #dash-table tr:focus-within .device-action-button { opacity:1; } }
    .dashboard-table-scroll #dash-table .dashboard-ip { font-family:monospace; }
    .dashboard-table-scroll #dash-table .dashboard-ip a { color:var(--tp-accent); text-decoration:underline; }
    .dashboard-table-scroll .empty, .dashboard-alert-scroll .empty { color:var(--tp-muted); }
    .dashboard-table-scroll .empty .btn { margin-left:var(--tp-space-2); }
    .dashboard-recent-alerts table { font-variant-numeric:tabular-nums; }
    .dashboard-recent-alerts th { font-size:.6875rem; letter-spacing:.05em; text-transform:uppercase; }
    .dashboard-recent-alerts td { padding:.4rem .6rem; white-space:nowrap; }
    .dashboard-recent-alerts .timestamp { font-family:monospace; }
    .dashboard-recent-alerts .dashboard-alert-details { max-width:32rem; overflow:hidden; text-overflow:ellipsis; }
    .dashboard-recent-alerts :is(.sev-warning,.sev-critical) { display:inline-block; padding:.12rem .45rem; border:1px solid; border-radius:999px; font-size:.75rem; }
    .dashboard-recent-alerts .sev-warning { color:#fcd34d; border-color:#92400e; background:rgba(245,158,11,.12); }
    .dashboard-recent-alerts .sev-critical { color:#fca5a5; border-color:#991b1b; background:rgba(239,68,68,.12); }
    html[data-theme='light'] .dashboard-recent-alerts .sev-warning { color:#92400e; }
    html[data-theme='light'] .dashboard-recent-alerts .sev-critical { color:#991b1b; }
    .health-meter { display:inline-block; width:4rem; height:.5rem; margin-left:.5rem; vertical-align:middle; overflow:hidden; background:#334155; border-radius:4px; }
    .health-meter-fill { display:block; height:100%; background:currentColor; }
    html[data-theme='light'] .health-meter { background:#e2e8f0; }
    .dashboard-recent-alerts .recent-alerts-heading { display:flex; align-items:center; justify-content:space-between; gap:var(--tp-space-2); }
    .dashboard-recent-alerts .recent-alerts-heading h2 { flex:1; margin:0; padding:var(--tp-space-3) var(--tp-space-4); }
    .dashboard-recent-alerts .view-all-alerts { display:inline-flex; align-items:center; gap:var(--tp-space-2); margin-right:var(--tp-space-4); color:var(--tp-accent); font-size:var(--tp-text-sm); font-weight:600; text-decoration:none; white-space:nowrap; }
    .dashboard-recent-alerts .view-all-alerts:hover { text-decoration:underline; }
    .dashboard-recent-alerts .alert-unacknowledged-badge { display:inline-flex; min-width:1.35rem; height:1.35rem; align-items:center; justify-content:center; padding:0 .25rem; border:1px solid #b45309; border-radius:999px; background:rgba(245,158,11,.16); color:#fcd34d; font-size:.72rem; }
    html[data-theme='light'] .dashboard-recent-alerts .alert-unacknowledged-badge { border-color:#f59e0b; background:#fffbeb; color:#92400e; }
    .dashboard-alert-scroll { max-width:100%; overflow-x:auto; }
    .dashboard-table-scroll { max-height:min(60vh, 560px); overflow:auto; border:1px solid #334155; border-radius:.5rem; background:#1e293b; }
    html[data-theme='light'] .dashboard-table-scroll { border-color:#cbd5e1; background:#fff; }
    .dashboard-table-scroll #dash-table { min-width:760px; border:0; border-radius:0; }
    .dashboard-table-scroll #dash-table thead th { position:sticky; top:0; z-index:2; }
    .dashboard-attention { display:none; margin:0 0 var(--tp-space-4); padding:var(--tp-space-3) var(--tp-space-4); border:1px solid #1e293b; border-radius:.75rem; background:rgba(15,23,42,.70); }
    .dashboard-attention.has-items { display:block; }
    .dashboard-attention h2 { margin:0; color:var(--tp-text); font-size:var(--tp-text-base); }
    html[data-theme='light'] .dashboard-attention { background:#fff; border-color:#cbd5e1; }
    .dashboard-attention .attention-heading { display:flex; align-items:center; justify-content:space-between; gap:.75rem; margin-bottom:.75rem; }
    .attention-summary-list { display:flex; gap:.35rem; flex-wrap:wrap; }
    .attention-summary { border-radius:999px; padding:.2rem .55rem; font-size:.72rem; font-weight:700; cursor:pointer; }
    .attention-summary-critical { color:#fecdd3; border:1px solid rgba(244,63,94,.45); background:rgba(244,63,94,.16); }
    .attention-summary-offline { color:#fecaca; border:1px solid rgba(239,68,68,.45); background:rgba(239,68,68,.16); }
    .attention-summary-warning { color:#fde68a; border:1px solid rgba(245,158,11,.35); background:rgba(245,158,11,.12); }
    html[data-theme='light'] .attention-summary-critical { color:#be123c; }
    html[data-theme='light'] .attention-summary-offline { color:#b91c1c; }
    html[data-theme='light'] .attention-summary-warning { color:#92400e; }
    .attention-list { display:flex; flex-wrap:wrap; gap:.45rem; margin:0; padding:0; list-style:none; }
    .attention-item { display:inline-flex; align-items:center; gap:.45rem; max-width:100%; padding:.35rem .55rem; border-radius:.45rem; font-size:.78rem; }
    .attention-item a { color:inherit; font-weight:600; text-decoration:none; }
    .attention-dot { width:.5rem; height:.5rem; flex:none; border-radius:999px; }
    .attention-critical { color:#fff; border:1px solid rgba(244,63,94,.45); background:rgba(244,63,94,.15); }
    .attention-critical:hover { background:rgba(244,63,94,.25); }
    .attention-critical .attention-dot { background:#f43f5e; }
    .attention-critical .attention-reason { color:#fda4af; background:rgba(244,63,94,.20); }
    .attention-offline { color:#fecaca; border:1px solid rgba(239,68,68,.45); background:rgba(239,68,68,.14); }
    .attention-offline .attention-dot { background:#ef4444; }
    .attention-warning { color:#cbd5e1; border:1px solid rgba(245,158,11,.30); background:rgba(245,158,11,.10); }
    .attention-warning:hover { background:rgba(245,158,11,.20); }
    .attention-warning .attention-dot { background:#fbbf24; }
    .attention-warning .attention-reason { color:#fcd34d; }
    .attention-reason { margin-left:.1rem; padding:.12rem .35rem; border-radius:.25rem; font-size:.68rem; font-weight:700; white-space:nowrap; }
    html[data-theme='light'] .attention-critical { color:#881337; }
    html[data-theme='light'] .attention-critical .attention-reason { color:#9f1239; }
    html[data-theme='light'] .attention-offline { color:#991b1b; }
    html[data-theme='light'] .attention-warning { color:#334155; }
    html[data-theme='light'] .attention-warning .attention-reason { color:#92400e; }
    .attention-toggle { margin-top:.65rem; padding:.25rem .55rem; border:1px solid var(--tp-border); border-radius:.4rem; background:transparent; color:var(--tp-muted); font-size:.72rem; cursor:pointer; }
    .dashboard-utilities #dashboard-refresh { height:2rem; padding:.2rem .75rem; border:1px solid #334155; border-radius:.5rem; background:rgba(15,23,42,.60); color:#e2e8f0; font-size:.75rem; font-weight:600; }
    .dashboard-utilities #dashboard-refresh:hover { border-color:#475569; background:#1e293b; }
    html[data-theme='light'] .dashboard-utilities #dashboard-refresh { border-color:#cbd5e1; background:#fff; color:#334155; }
    html[data-theme='light'] .dashboard-utilities #dashboard-refresh:hover { border-color:#94a3b8; background:#f1f5f9; }
    .sr-only { position:absolute; width:1px; height:1px; padding:0; margin:-1px; overflow:hidden; clip:rect(0,0,0,0); white-space:nowrap; border:0; }
  #dash-table th { user-select:none; white-space:nowrap; }
  #dash-table th button { display:block; width:100%; padding:0; border:0; background:transparent; color:inherit; font:inherit; text-align:left; letter-spacing:inherit; text-transform:inherit; cursor:pointer; }
  #dash-table th button:focus-visible { outline:2px solid var(--tp-accent); outline-offset:3px; }
  #dash-table th:hover { color:#e2e8f0; }
  html[data-theme='light'] #dash-table th:hover:not(.sort-asc):not(.sort-desc) { color:#0f172a; }
  #dash-table th.sort-asc, #dash-table th.sort-desc { color:#38bdf8; }
  html[data-theme='light'] #dash-table th.sort-asc, html[data-theme='light'] #dash-table th.sort-desc { color:#0f766e; }
  .sort-icon { font-size:.7rem; margin-left:.25rem; color:#38bdf8; opacity:0; }
  html[data-theme='light'] .sort-icon { color:#0f766e; }
  th.sort-asc .sort-icon, th.sort-desc .sort-icon { opacity:1; }
  .spike-row { background:rgba(239,68,68,.08); outline:1px solid rgba(239,68,68,.4); }
  .spike-badge { display:inline-flex; align-items:center; gap:var(--tp-space-1); background:#450a0a; color:#f87171; border:1px solid #7f1d1d; border-radius:.375rem; padding:var(--tp-space-1) var(--tp-space-2); font-size:var(--tp-text-sm); font-weight:600; margin-left:var(--tp-space-3); }
  .card-spike { border-color:#7f1d1d !important; }
  .card-spike .card-num { color:#f87171; }
  .row-actions { display:flex; gap:var(--tp-space-2); align-items:center; }
  .btn-row-danger { background:#7f1d1d; color:#fecaca; border:1px solid #991b1b; padding:.3rem .55rem; border-radius:.35rem; font-size:.78rem; cursor:pointer; }
  .btn-row-danger:hover:not(:disabled) { background:#991b1b; }
  .btn-row-danger:disabled { opacity:.55; cursor:not-allowed; }
  @media print {
    body.enterprise-layout nav.enterprise-sidebar,body.enterprise-layout .enterprise-header,body.enterprise-layout .enterprise-sidebar-overlay,body.enterprise-layout #maintenance-area,
    .dashboard-utilities button,.dashboard-device-management .device-toolbar,#device-filters,#dashboard-selection { display:none !important; }
    body.enterprise-layout main { width:100% !important; margin:0 !important; padding:0 !important; }
    .dashboard-table-scroll,.dashboard-alert-scroll { max-height:none; overflow:visible; border:0; }
    .dashboard-table-scroll #dash-table { min-width:0; width:100%; font-size:9px; }
    .dashboard-table-scroll #dash-table thead th,.dashboard-table-scroll #dash-table td { position:static; padding:2px; white-space:normal; overflow-wrap:anywhere; }
    .dashboard-table-scroll #dash-table th:first-child,.dashboard-table-scroll #dash-table td:first-child:not(.empty),.dashboard-table-scroll #dash-table th:last-child,.dashboard-table-scroll #dash-table td:last-child:not(.empty) { display:none; }
    .dashboard-table-scroll #dash-table .dashboard-ip { white-space:nowrap; }
    .dashboard-recent-alerts table { width:100%; table-layout:fixed; font-size:9px; }
    .dashboard-recent-alerts td { white-space:normal; overflow-wrap:anywhere; }
    .dashboard-recent-alerts .dashboard-alert-details { max-width:none; overflow:visible; }
  }
</style>";

const DISCOVERY_CSS: &str = "<style>
    .scan-form { margin-bottom:1.5rem; }
    .discovery-community { max-width:260px; margin-bottom:1rem; }
    .discovery-workflows { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:1rem; }
    .discovery-workflow { display:grid; grid-template-columns:minmax(0,1fr) auto; align-items:end; align-content:start; gap:.75rem; padding:.9rem 1rem; border:1px solid #334155; border-radius:.5rem; background:#0f172a; }
    .discovery-workflow .form-group { min-width:0; }
    .discovery-workflow .host-hint { grid-column:1 / -1; }
    .discovery-workflow .host-hint:empty { display:none; }
  .form-group { display:flex; flex-direction:column; gap:.25rem; }
  .form-group label { font-size:.85rem; color:#94a3b8; }
  .form-group input { background:#1e293b; border:1px solid #334155; color:#f1f5f9; padding:.5rem .75rem; border-radius:.375rem; font-size:.95rem; width:100%; box-sizing:border-box; }
  .form-group input:focus { outline:none; border-color:#3b82f6; }
    .discovery-actions { display:flex; justify-content:flex-end; align-items:center; gap:.75rem; margin-top:.75rem; }
    .manual-link { font-size:.85rem; }
    .manual-box .scan-form { display:flex; flex-wrap:wrap; gap:.75rem; align-items:flex-start; }
    .manual-box .scan-form .btn { margin-top:1.45rem; }
    @media (max-width:760px) { .discovery-workflows { grid-template-columns:1fr; } }
    @media (max-width:480px) { .discovery-workflow { grid-template-columns:minmax(0,1fr); align-items:stretch; } .discovery-workflow .btn { width:100%; } }
  #scan-progress { display:none; background:#1e293b; border:1px solid #334155; border-radius:.5rem; padding:1rem 1.25rem; margin-bottom:1.25rem; }
  .progress-header { display:flex; justify-content:space-between; align-items:center; margin-bottom:.6rem; font-size:.9rem; }
  .progress-label { color:#94a3b8; }
  .progress-stats { color:#cbd5e1; font-variant-numeric: tabular-nums; }
  .progress-bar-track { background:#0f172a; border-radius:9999px; height:8px; overflow:hidden; }
  .progress-bar-fill { background:#3b82f6; height:100%; border-radius:9999px; width:0%; transition:width .4s ease; }
  .progress-elapsed { font-size:.8rem; color:#64748b; margin-top:.5rem; }
  #results-section { display:none; }
  #scan-error { display:none; background:#450a0a; border:1px solid #7f1d1d; color:#fca5a5; padding:.75rem 1rem; border-radius:.375rem; margin-bottom:1rem; }
  .btn-register { background:#16a34a; font-size:1rem; padding:.65rem 1.5rem; }
  .btn-register:hover:not(:disabled) { background:#15803d; }
  #register-result { display:none; margin-top:1rem; padding:.75rem 1rem; border-radius:.375rem; }
  .reg-success { background:#052e16; border:1px solid #166534; color:#86efac; }
  .reg-error { background:#450a0a; border:1px solid #7f1d1d; color:#fca5a5; }
  table input[type='checkbox']:disabled { opacity:.4; cursor:not-allowed; }
  .badge-registered { font-size:.75rem; background:#1e3a5f; color:#93c5fd; padding:.15rem .5rem; border-radius:9999px; }
    .registration-cell { min-width:8rem; max-width:18rem; white-space:normal; overflow-wrap:anywhere; }
    .discovery-results-scroll { width:100%; overflow-x:auto; }
    #results-table { min-width:620px; }
    .registration-cell .register-device { min-height:36px; }
    .registration-row-progress { display:block; width:100%; max-width:9rem; height:6px; margin-top:.4rem; accent-color:var(--tp-accent,#38c5b2); }
    .registration-error { display:block; margin-top:.4rem; font-size:.8rem; color:#f87171; }
    html[data-theme='light'] .registration-error { color:#b91c1c; }
  .manual-box { background:#1e293b; border:1px solid #334155; border-radius:.5rem; padding:1rem; margin-bottom:1.5rem; }
  .host-hint { font-size:.78rem; color:#64748b; margin-top:.25rem; line-height:1.5; }
    .host-hint:empty { display:none; }
  .host-hint.warn { color:#fbbf24; }
    html[data-theme='light'] .progress-stats { color:#334155; }
    html[data-theme='light'] .progress-bar-track { background:#e2e8f0; }
    html[data-theme='light'] #scan-error, html[data-theme='light'] body main #register-result.reg-error { background:#fef2f2; border-color:#fca5a5; color:#991b1b; }
    html[data-theme='light'] body main #register-result.reg-success { background:#f0fdf4; border-color:#86efac; color:#166534; }
    html[data-theme='light'] .badge-registered { background:#dbeafe; color:#1d4ed8; }
    html[data-theme='light'] .host-hint.warn { color:#b45309; }
    .discovery-description { margin:.25rem 0 1rem; color:var(--tp-muted); font-size:.75rem; }
    .discovery-results-toolbar { display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:.75rem; margin-bottom:.75rem; }
    .discovery-results-toolbar h2 { margin:0; }
    .discovery-search { display:flex; align-items:center; gap:.5rem; width:min(24rem,100%); height:36px; padding:0 .6rem; border:1px solid var(--tp-border); border-radius:6px; background:var(--tp-surface); }
    .discovery-search:focus-within { outline:2px solid var(--tp-accent); outline-offset:2px; }
    .discovery-search svg { flex:none; width:16px; height:16px; color:var(--tp-muted); }
    .discovery-search input { flex:1; min-width:0; border:0; outline:0; background:transparent; color:var(--tp-text); font:inherit; font-size:.8rem; }
    .discovery-search input::-webkit-search-cancel-button { display:none; }
    .discovery-search button { border:0; background:transparent; color:var(--tp-muted); font-size:1.15rem; cursor:pointer; }
    .discovery-search button[hidden] { display:none; }
    #results-table th { padding:.55rem .65rem; font-size:.6875rem; letter-spacing:.06em; white-space:nowrap; }
    #results-table td { padding:.3rem .65rem; height:40px; }
    #results-table .register-device { min-height:30px; padding:.2rem .55rem; }
    #results-table tr[hidden] { display:none; }
    #results-table .discovery-ip { font-family:ui-monospace,Consolas,monospace; font-variant-numeric:tabular-nums; white-space:nowrap; }
    .discovery-device-name { display:block; max-width:18rem; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
    #results-table .status-online::before { content:''; display:inline-block; width:7px; height:7px; margin-right:.4rem; border-radius:50%; background:currentColor; vertical-align:middle; }
    #results-table .status-offline, #results-table .status-critical { padding:.15rem .5rem; border:1px solid rgba(248,113,113,.35); border-radius:999px; background:rgba(248,113,113,.1); }
    .badge-registered { padding:0; background:transparent; color:#4ade80; }
    .badge-registered::before { content:'\\2713 '; }
    html[data-theme='light'] .badge-registered { background:transparent; color:#15803d; }
    #register-action { padding:.5rem .75rem; border:1px solid var(--tp-border); border-radius:.5rem; background:var(--tp-raised); }
    #register-action .btn-register { min-height:32px; padding:.3rem .75rem; font-size:.8rem; }
    #discovery-no-matches { padding:.75rem 0; color:var(--tp-muted); font-size:.8rem; }
    @media (hover:hover) and (pointer:fine) { #results-table .register-device { opacity:0; } #results-table tr:hover .register-device, #results-table tr:focus-within .register-device { opacity:1; } }
    @media print { .discovery-results-scroll { overflow:visible; } #results-table { min-width:0; } .discovery-search, #register-action, #results-table input, #results-table .register-device { display:none; } .discovery-device-name { max-width:none; white-space:normal; overflow:visible; } }
  #topology-section { display:none; margin-top:1.25rem; }
  .topology-header { display:flex; flex-wrap:wrap; align-items:center; gap:.6rem; margin-bottom:.6rem; }
  .topology-toolbar { margin-left:auto; display:flex; flex-wrap:wrap; gap:.35rem; }
  .btn-xs { padding:.3rem .6rem; font-size:.78rem; }
  .topology-badge { font-size:.72rem; font-weight:600; letter-spacing:.02em; padding:.2rem .55rem; border-radius:9999px; background:#1e3a5f; color:#93c5fd; border:1px solid #1d4ed8; }
  #topology-canvas-wrap { position:relative; overflow:hidden; background:#0b1220; border:1px solid #334155; border-radius:.5rem; height:520px; }
  html[data-theme='light'] #topology-canvas-wrap { background:#f8fafc; border-color:#cbd5e1; }
  #topology-canvas { width:100%; height:100%; display:block; cursor:grab; touch-action:none; }
  #topology-canvas.panning { cursor:grabbing; }
  .topo-node-shape { fill:#1e293b; stroke:#38bdf8; stroke-width:2; }
  html[data-theme='light'] .topo-node-shape { fill:#ffffff; stroke:#0284c7; }
  .topo-node.endpoint .topo-node-shape { stroke:#94a3b8; }
  .topo-node.seed .topo-node-shape { stroke:#fbbf24; stroke-width:3; }
  .topo-node.offline .topo-node-shape { stroke:#f87171; }
  .topo-node.selected .topo-node-shape { stroke:#f472b6; stroke-width:3; }
  .topo-node { cursor:pointer; }
  .topo-node-label { fill:#e2e8f0; font-size:12px; font-weight:600; text-anchor:middle; dominant-baseline:middle; pointer-events:none; }
  .topo-node-sub { fill:#94a3b8; font-size:10px; text-anchor:middle; dominant-baseline:middle; pointer-events:none; }
  html[data-theme='light'] .topo-node-label { fill:#0f172a; }
  html[data-theme='light'] .topo-node-sub { fill:#64748b; }
  .topo-edge-line { stroke:#475569; stroke-width:2; }
  .topo-edge-line.cdp { stroke-dasharray:6 4; }
  .topo-edge-line.warn { stroke:#f59e0b; stroke-dasharray:6 4; }
  .topo-edge-line.predictive { stroke:#fbbf24; stroke-dasharray:8 6; animation:topo-predictive-dash 1.2s linear infinite; }
  .topo-edge-line.crit { stroke:#ef4444; stroke-width:4; }
  .topo-edge-hit { stroke:transparent; stroke-width:14; cursor:pointer; }
  .topo-edge.selected .topo-edge-line { stroke:#f472b6; stroke-width:3; }
  .topo-edge-label { fill:#94a3b8; font-size:10px; text-anchor:middle; dominant-baseline:middle; pointer-events:none; }
  html[data-theme='light'] .topo-edge-label { fill:#475569; }
  .topology-hidden-indicator { position:absolute; right:.75rem; bottom:.75rem; background:rgba(251,191,36,.14); border:1px solid #b45309; color:#fbbf24; font-size:.78rem; padding:.35rem .7rem; border-radius:.375rem; }
  .topology-empty { position:absolute; inset:0; display:flex; align-items:center; justify-content:center; color:#64748b; font-size:.9rem; text-align:center; padding:1rem; }
  .topo-loading-label { display:flex; align-items:center; gap:.6rem; }
  .topology-empty .topo-loading-label { justify-content:center; flex-wrap:wrap; }
  .topology-inspector { position:absolute; top:0; right:0; width:min(320px,80%); height:100%; background:#111c30; border-left:1px solid #334155; transform:translateX(100%); transition:transform .25s ease; overflow-y:auto; }
  html[data-theme='light'] .topology-inspector { background:#ffffff; border-left-color:#cbd5e1; }
  .topology-inspector.open { transform:translateX(0); }
  .inspector-head { display:flex; align-items:center; gap:.5rem; padding:.7rem .9rem; border-bottom:1px solid #334155; font-size:.95rem; }
  html[data-theme='light'] .inspector-head { border-bottom-color:#e2e8f0; }
  .inspector-close { margin-left:auto; background:none; border:none; color:#94a3b8; font-size:1.1rem; cursor:pointer; line-height:1; }
  .inspector-body { padding:.8rem .9rem; font-size:.85rem; color:#cbd5e1; }
  html[data-theme='light'] .inspector-body { color:#334155; }
  .inspector-row { display:flex; gap:.5rem; padding:.25rem 0; border-bottom:1px solid rgba(148,163,184,.15); }
  .inspector-row span:first-child { color:#94a3b8; min-width:96px; }
  .inspector-body h4 { font-size:.8rem; color:#94a3b8; margin:.9rem 0 .35rem; text-transform:uppercase; letter-spacing:.05em; }
  .inspector-if { display:flex; justify-content:space-between; gap:.5rem; padding:.2rem 0; font-size:.8rem; }
  .inspector-if.warn { color:#f59e0b; }
  .inspector-if.crit { color:#ef4444; font-weight:600; }
  .inspector-if-icon { margin-right:.25rem; }
    .inspector-body .inspector-state.good { color:#4ade80; }
    .inspector-body .inspector-state.bad { color:#f87171; }
    .inspector-body .inspector-state.unknown { color:#94a3b8; }
    html[data-theme='light'] .inspector-body .inspector-state.good { color:#15803d; }
    html[data-theme='light'] .inspector-body .inspector-state.bad { color:#b91c1c; }
    html[data-theme='light'] .inspector-body .inspector-state.unknown { color:#64748b; }
  .topology-list { margin-top:.5rem; display:grid; gap:.4rem; }
  .topology-edge { background:#1e293b; border:1px solid #334155; border-radius:.375rem; padding:.55rem .7rem; font-size:.85rem; color:#cbd5e1; }
  @keyframes topo-predictive-dash { to { stroke-dashoffset:-28; } }
</style>";

const DISCOVERY_HTML: &str = "<main>
  <h1 data-i18n='discovery_title'>Device Discovery</h1>
  <p class='discovery-description' data-i18n='discovery_description'>Discover devices by network range or map their connections.</p>

  <div class='scan-form' id='scan-form'>
        <div class='form-group discovery-community'>
      <label for='community' data-i18n='community'>Community</label>
      <input id='community' type='password' autocomplete='new-password' value='public' data-i18n-placeholder='public_placeholder'>
    </div>
        <div class='discovery-workflows'>
            <div class='discovery-workflow'>
                <div class='form-group'>
                    <label for='cidr' data-i18n='cidr_range'>CIDR Range</label>
                    <input id='cidr' type='text' placeholder='192.168.1.0/24' data-i18n-placeholder='cidr_range_placeholder' required oninput='updateHint()'>
                </div>
                <button class='btn' id='scan-btn' onclick='startScan()' data-i18n='scan'>Scan</button>
                <span id='host-hint' class='host-hint'></span>
            </div>
            <div class='discovery-workflow'>
                <div class='form-group'>
                    <label for='seed-ip' data-i18n='seed_device_ip'>Seed Device IP (LLDP/CDP)</label>
                    <input id='seed-ip' type='text' placeholder='192.168.11.23'>
                </div>
                <button class='btn btn-secondary' id='topology-btn' onclick='runTopologyOnly()' data-i18n='draw_topology'>Draw Topology</button>
            </div>
    </div>
        <div class='discovery-actions'>
            <button class='btn btn-secondary' id='cancel-btn' style='display:none' onclick='cancelScan()' data-i18n='cancel'>Cancel</button>
            <span class='manual-link'><a href='#' onclick='showManual();return false;' data-i18n='add_manually'>+ Add manually</a></span>
        </div>
  </div>

  <div id='scan-progress'>
    <div class='progress-header'>
      <span class='progress-label' id='progress-label' data-i18n='scanning'>Scanning\u{2026}</span>
      <span class='progress-stats' id='progress-stats'>0 / 0</span>
    </div>
    <div class='progress-bar-track'>
      <div class='progress-bar-fill' id='progress-bar'></div>
    </div>
    <div class='progress-elapsed' id='progress-elapsed'>Elapsed: 0s</div>
  </div>

  <div id='manual-box' class='manual-box' style='display:none'>
    <h3 style='margin:0 0 .75rem' data-i18n='add_device_manually'>Add Device Manually</h3>
    <div class='scan-form' style='margin-bottom:0'>
      <div class='form-group' style='flex:1;min-width:150px'>
        <label data-i18n='ip_address'>IP Address</label>
        <input id='manual-ip' type='text' placeholder='192.168.1.1' data-i18n-placeholder='ip_address_placeholder'>
      </div>
      <div class='form-group' style='flex:1;min-width:130px'>
        <label data-i18n='name'>Name</label>
        <input id='manual-name' type='text' placeholder='router-01' data-i18n-placeholder='name_placeholder'>
      </div>
      <div class='form-group' style='flex:1;min-width:120px'>
        <label data-i18n='community'>Community</label>
        <input id='manual-community' type='password' autocomplete='new-password' placeholder='Blank: global default / 空欄: システム共通設定'>
      </div>
      <button class='btn' style='margin-top:1.45rem' onclick='addManual()' data-i18n='add'>Add</button>
      <button class='btn btn-secondary' style='margin-top:1.45rem' onclick='hideManual()' data-i18n='cancel'>Cancel</button>
    </div>
    <div id='manual-result' style='margin-top:.5rem;font-size:.85rem'></div>
  </div>

  <div id='scan-error'></div>

  <div id='topology-section'>
    <div class='topology-header'>
      <h2 style='margin:0' data-i18n='topology_map'>Topology Map</h2>
      <span id='edition-badge' class='topology-badge'></span>
      <div class='topology-toolbar'>
        <button class='btn btn-secondary btn-xs' onclick='topoZoom(1.2)' data-i18n-title='topology_zoom_in' title='Zoom in'>+</button>
        <button class='btn btn-secondary btn-xs' onclick='topoZoom(0.8)' data-i18n-title='topology_zoom_out' title='Zoom out'>&#8722;</button>
        <button class='btn btn-secondary btn-xs' onclick='topoFit()' data-i18n='topology_fit'>Fit</button>
        <button class='btn btn-secondary btn-xs' onclick='topoRelayout()' data-i18n='topology_auto_layout'>Auto layout</button>
        <button class='btn btn-secondary btn-xs' onclick='exportTopology(&quot;json&quot;)' data-i18n='topology_export_json'>Export JSON</button>
        <button class='btn btn-secondary btn-xs' onclick='exportTopology(&quot;csv&quot;)' data-i18n='topology_export_csv'>Export CSV</button>
      </div>
    </div>
    <div id='topology-canvas-wrap'>
      <svg id='topology-canvas'></svg>
      <div id='topology-empty' class='topology-empty'></div>
      <div id='topology-hidden' class='topology-hidden-indicator' style='display:none'></div>
      <aside id='topology-inspector' class='topology-inspector'>
        <div class='inspector-head'>
          <strong id='inspector-title'></strong>
          <button class='inspector-close' onclick='closeInspector()' data-i18n-title='topology_close' title='Close'>&#215;</button>
        </div>
        <div id='inspector-body' class='inspector-body'></div>
      </aside>
    </div>
    <div id='topology-result' class='topology-list'></div>
  </div>

  <div id='results-section'>
    <div class='discovery-results-toolbar'><h2 id='results-title' data-i18n='scan_results'>Scan Results</h2>
      <div class='discovery-search'><svg viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='2' aria-hidden='true'><path d='M21 21l-4.4-4.4M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0'/></svg>
        <input id='discovery-search' type='search' data-i18n-placeholder='discovery_search' placeholder='Search scan results by IP, name, or status' aria-label='Search scan results by IP, name, or status'>
        <button id='discovery-search-clear' type='button' hidden title='Clear search' aria-label='Clear search' data-i18n-title='discovery_clear_search'>&#215;</button>
      </div>
    </div>
    <div class='discovery-results-scroll' role='region' tabindex='0' aria-label='Scan Results'><table id='results-table'>
      <thead>
        <tr>
          <th style='width:2.5rem'><input type='checkbox' id='select-all' onchange='toggleAll(this)' title='Select all visible devices' aria-label='Select all visible devices' data-i18n-title='discovery_select_visible'></th>
          <th data-i18n='ip_address'>IP</th>
          <th data-i18n='hostname'>Hostname</th>
          <th data-i18n='status'>Status</th>
          <th data-i18n='registration'>Registration</th>
        </tr>
      </thead>
            <tbody id='results-body'></tbody>
        </table></div>
    <p id='discovery-no-matches' hidden data-i18n='no_matching_devices'>No devices match the search and filters.</p>
    <div id='register-action' style='display:none;margin-top:1rem;align-items:center;gap:1rem'>
      <button class='btn btn-register' id='register-btn' onclick='registerSelected()' data-i18n='register_selected'>&#10003; Register Selected</button>
      <span id='select-count' style='font-size:.85rem;color:#94a3b8'></span>
    </div>
    <div id='register-result'></div>
  </div>
</main>";

// SCAN_TIMEOUT_SECS: クライアント側のポーリングタイムアウト（秒）
// ホスト数 × 推定時間で動的に計算するが上限はこの値
// ─── Utilities ────────────────────────────────────────────────────────────────

fn parse_form(body: &str) -> std::collections::HashMap<String, String> {
    body.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (url_decode(k), url_decode(v)))
        .collect()
}

fn url_decode(s: &str) -> String {
    let mut result = String::new();
    let mut chars = s.replace('+', " ").into_bytes().into_iter();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let h1 = chars.next().unwrap_or(b'0');
            let h2 = chars.next().unwrap_or(b'0');
            let hex = format!("{}{}", h1 as char, h2 as char);
            if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                result.push(byte as char);
                continue;
            }
        }
        result.push(b as char);
    }
    result
}

fn escape_json(s: &str) -> String {
    s.replace('\\', r"\\")
        .replace('"', "\\\"")
        .replace('\n', r"\n")
}

fn effective_interface_link_status(device_status: &str, sample_link_status: &str) -> String {
    if device_status.eq_ignore_ascii_case("offline") {
        "down".to_string()
    } else {
        sample_link_status.to_string()
    }
}

/// インターフェース状態テーブルの診断ステータスバッジを優先度順に判定する。
/// リンクダウン中はカウンタが陳腐化しているため最優先で "down" とする。
fn classify_interface_diagnostic(
    link_status: &str,
    in_errors_delta: u64,
    out_errors_delta: u64,
    in_discards_delta: u64,
    out_discards_delta: u64,
    late_collisions_delta: u64,
) -> &'static str {
    if !link_status.eq_ignore_ascii_case("up") {
        "down"
    } else if late_collisions_delta > 0 {
        "duplex_mismatch"
    } else if in_errors_delta > 0 || out_errors_delta > 0 {
        "l1_error"
    } else if in_discards_delta > 0 || out_discards_delta > 0 {
        "congestion"
    } else {
        "healthy"
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut idx = 0;
    while value >= 1024.0 && idx + 1 < UNITS.len() {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} {}", bytes, UNITS[idx])
    } else {
        format!("{:.1} {}", value, UNITS[idx])
    }
}

#[allow(dead_code)]
fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn parse_register_body(body: &str) -> Result<Vec<DeviceConfig>, AppError> {
    #[derive(serde::Deserialize)]
    struct Registration {
        ip: String,
        name: Option<String>,
        #[serde(default)]
        community: Option<String>,
    }
    let requests: Vec<Registration> = serde_json::from_str(body).map_err(|_| {
        AppError::Validation("invalid device registration JSON (contents redacted)".into())
    })?;
    requests
        .into_iter()
        .map(|request| {
            request
                .ip
                .parse::<std::net::IpAddr>()
                .map_err(|_| AppError::Validation("invalid device IP address".into()))?;
            let mut device = DeviceConfig::new(request.ip, request.community.unwrap_or_default());
            if let Some(name) = request.name {
                device.name = name;
            }
            Ok(device)
        })
        .collect()
}

// ─── Background polling loop ──────────────────────────────────────────────────

/// `verbose` が false の間は進捗を標準出力へ書かない（TUI の描画を壊さないため）。
pub(crate) fn run_polling_loop(
    config: Arc<Mutex<AppConfig>>,
    repo: Arc<Mutex<Repository>>,
    alerts: crate::alert::AlertBroadcaster,
    notifications: Option<Arc<dyn NotificationSettingsProvider>>,
    verbose: bool,
) {
    run_polling_loop_with_observer(config, repo, alerts, None, notifications, verbose);
}

fn run_polling_loop_with_observer(
    config: Arc<Mutex<AppConfig>>,
    repo: Arc<Mutex<Repository>>,
    alerts: crate::alert::AlertBroadcaster,
    observer: Option<Arc<dyn WebExtensionProvider>>,
    notifications: Option<Arc<dyn NotificationSettingsProvider>>,
    verbose: bool,
) {
    use crate::db::models::{AlertEvent, DeviceMetrics, InterfaceSample};
    use crate::monitor::calculate_duplex_bandwidth_utilization_from_deltas;
    use crate::snmp::SnmpClient;
    use std::time::Duration;

    if verbose {
        println!("Polling engine started");
    }
    const OFFLINE_GRACE_INTERVALS: i64 = 3;
    let mut metric_tracker = crate::alert::rules::MetricAlertTracker::default();

    loop {
        let (interval, spike_threshold) = config
            .lock()
            .map(|c| (c.polling.interval_seconds, c.alert.spike_threshold))
            .unwrap_or((30, 10));
        let snmp_overrides = config.lock().map(|c| c.snmp.clone()).unwrap_or_default();
        let alert_config = config.lock().map(|c| c.alert.clone()).unwrap_or_default();
        std::thread::sleep(Duration::from_secs(interval));

        let devices = match repo.lock() {
            Ok(r) => match (|| {
                if let Some(observer) = observer.as_deref()
                    && let Some(ports) =
                        observer.automatic_alert_ports(&r).map_err(AppError::Validation)?
                {
                    r.sync_topology_alert_ports(&ports)?;
                }
                r.list_devices()
            })() {
                Ok(devices) => devices.into_iter().filter_map(|device| {
                    match r.resolved_snmp_config(&device.ip, &snmp_overrides, &device.community) {
                        Ok(config) => Some((device, config)),
                        Err(error) => {
                            if let Some(id) = device.id
                                && let Err(_diagnostic_error) = r.record_poll_diagnostic(
                                    id, Some(crate::snmp::client::PollFailureKind::ConfigurationError)
                                )
                            {
                                tracing::error!(
                                    error_code = "ERR_POLL_DIAGNOSTIC_WRITE",
                                    context = %serde_json::json!({"device_id": id, "error_kind": "database_error"}),
                                    "Poll diagnostic could not be saved"
                                );
                            }
                            tracing::error!(ip=%device.ip, %error, "Polling skipped: invalid SNMP credentials");
                            None
                        }
                    }
                }).collect::<Vec<_>>(),
                Err(error) => {
                    tracing::error!(%error, "Polling skipped: device credentials could not be read");
                    continue;
                }
            },
            Err(error) => {
                tracing::error!(%error, "Polling skipped: repository lock failed");
                continue;
            }
        };

        if devices.is_empty() {
            continue;
        }

        let now = chrono_now();

        // 機器ごとに並列スレッドで SNMP 収集し、結果を Vec に集める
        // （SNMP はネットワーク I/O なのでスレッド並列が有効）
        let handles: Vec<_> = devices
            .into_iter()
            .map(|(device, snmp_overrides)| {
                let now = now.clone();
                let snmp_overrides = snmp_overrides.clone();
                std::thread::spawn(move || -> PollResult {
                    let device_id = match device.id {
                        Some(id) => id,
                        None => return PollResult::default_for(device.ip.clone()),
                    };
                    let dev_config = DeviceConfig {
                        id: device.id,
                        name: device.label().to_string(),
                        ip: device.ip.clone(),
                        community: device.community.clone(),
                        device_type: device.device_type.clone(),
                        status: device.status.clone(),
                        last_seen_at: device.last_seen_at.clone(),
                    };

                    let client = SnmpClient::with_snmp_config(snmp_overrides.default_community.clone(), snmp_overrides);

                    // 死活確認
                    let probe_error = client.probe_device(&dev_config).err()
                        .as_ref().map(crate::snmp::client::PollFailureKind::classify);
                    let is_online = probe_error.is_none();
                    let status = if is_online {
                        "online"
                    } else {
                        let grace_secs =
                            interval.saturating_mul(OFFLINE_GRACE_INTERVALS as u64) as i64;
                        let last_seen_secs = device
                            .last_seen_at
                            .as_ref()
                            .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
                            .map(|dt| {
                                (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_seconds()
                            })
                            .unwrap_or(i64::MAX);
                        if last_seen_secs <= grace_secs {
                            "warning"
                        } else {
                            "offline"
                        }
                    };
                    if verbose {
                        println!("polling: {} ({}) -> {}", device.name, device.ip, status);
                    }

                    let mut result = PollResult {
                        ip: device.ip.clone(),
                            name: device.label().to_string(),
                        community: device.community.clone(),
                        device_id,
                        status: status.to_string(),
                        polling_succeeded: is_online,
                        probe_error,
                        sampled_at: now.clone(),
                        metrics: None,
                        sys_object_id: None,
                        template_metrics: vec![],
                        samples: vec![],
                        interface_speeds: HashMap::new(),
                        port_states: vec![],
                    };

                    if is_online {
                        // CPU/メモリ
                        if let Ok(info) = client.query_device(&dev_config) {
                            result.sys_object_id = info.sys_object_id;
                            result.metrics = Some(DeviceMetrics {
                                id: None,
                                device_id,
                                cpu_usage: info.cpu_usage,
                                memory_usage: info.memory_usage,
                                memory_used_bytes: info.memory_used_bytes,
                                sampled_at: now.clone(),
                            });
                        }

                        match client.query_template_metrics(&dev_config) {
                            Ok(metrics) => result.template_metrics = metrics,
                            Err(error) => tracing::warn!(device = %device.ip, %error, "Optional template metric collection unavailable"),
                        }

                        // インターフェース（単一セッション再利用＋実ポート速度収集）
                        match client.poll_interfaces_with_shared_session(&dev_config) {
                            Ok(polled_ifaces) => {
                                if verbose {
                                    let indexes: Vec<i32> =
                                        polled_ifaces.iter().map(|i| i.if_index).collect();
                                    println!(
                                        "polling: {} ({}) if_indexes={:?}",
                                        device.name, device.ip, indexes
                                    );
                                }
                                for iface in polled_ifaces {
                                    if let Some(speed) = iface.speed_bps {
                                        result.interface_speeds.insert(iface.if_index, speed);
                                    }
                                    result.port_states.push((
                                        iface.if_index,
                                        iface.if_name.clone(),
                                        iface.if_admin_status,
                                        iface.if_oper_status,
                                    ));
                                    result.samples.push(InterfaceSample {
                                        id: None,
                                        device_id,
                                        if_index: iface.if_index,
                                        if_name: iface.if_name.clone(),
                                        link_status: iface.link_status.clone(),
                                        in_errors: iface.in_errors,
                                        out_errors: iface.out_errors,
                                        in_packets: iface.in_packets,
                                        out_packets: iface.out_packets,
                                        in_discards: iface.in_discards,
                                        out_discards: iface.out_discards,
                                        late_collisions: iface.late_collisions,
                                        fcs_errors: iface.fcs_errors,
                                        alignment_errors: iface.alignment_errors,
                                        frame_too_longs: iface.frame_too_longs,
                                        internal_mac_receive_errors: iface
                                            .internal_mac_receive_errors,
                                        rx_optical_power_dbm: iface.rx_optical_power_dbm,
                                        tx_power_dbm: iface.tx_power_dbm,
                                        in_octets: iface.in_octets,
                                        out_octets: iface.out_octets,
                                        bandwidth_utilization: iface.bandwidth_utilization,
                                        sampled_at: now.clone(),
                                    });
                                }
                            }
                            Err(e) => {
                                if verbose {
                                    eprintln!(
                                        "polling: interface collection failed {}: {}",
                                        device.ip, e
                                    );
                                }
                            }
                        }
                    }
                    if is_online {
                        match client.query_dom(&dev_config) {
                            Ok(powers) => {
                                for sample in &mut result.samples {
                                    if let Some(power) = powers.get(&(sample.if_index as u32)) {
                                        sample.rx_optical_power_dbm = power.rx_power_dbm;
                                        sample.tx_power_dbm = power.tx_power_dbm;
                                    }
                                }
                            }
                            Err(error) => tracing::warn!(device = %device.ip, %error, "Optional DOM collection unavailable"),
                        }
                    }
                    result
                })
            })
            .collect();

        // 全スレッドの完了を待ち、結果を DB に一括書き込み
        for handle in handles {
            let result = match handle.join() {
                Ok(r) => r,
                Err(_) => continue,
            };

            if let Ok(r) = repo.lock() {
                if result.device_id != 0
                    && let Err(_error) =
                        r.record_poll_diagnostic(result.device_id, result.probe_error)
                {
                    tracing::error!(
                        error_code = "ERR_POLL_DIAGNOSTIC_WRITE",
                        context = %serde_json::json!({"device_id": result.device_id, "error_kind": "database_error"}),
                        "Poll diagnostic could not be saved"
                    );
                }
                let dev_config = DeviceConfig {
                    id: Some(result.device_id),
                    name: result.name.clone(),
                    ip: result.ip.clone(),
                    community: result.community.clone(),
                    device_type: "network".to_string(),
                    status: result.status.clone(),
                    last_seen_at: None,
                };
                let send_resolved = if result.status == "online" {
                    let setting = if let Some(observer) = observer.as_deref() {
                        observer.send_device_recovery()
                    } else if let Some(notifications) = notifications.as_deref() {
                        notifications.send_resolved_enabled()
                    } else {
                        Ok(true)
                    };
                    match setting {
                        Ok(enabled) => enabled,
                        Err(error) => {
                            tracing::error!(device_id=result.device_id, %error, "Device recovery evaluation deferred");
                            continue;
                        }
                    }
                } else {
                    true
                };
                match r.update_device_status_with_recovery_setting(
                    &dev_config,
                    &result.status,
                    result.polling_succeeded,
                    send_resolved,
                ) {
                    Ok(Some(event)) => {
                        alerts.publish(event);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::error!(device_id=result.device_id, %error, "Device status transition could not be saved");
                    }
                }
                if !result.template_metrics.is_empty()
                    && let Err(error) = r.save_template_metric_samples(
                        result.device_id,
                        &result.template_metrics,
                        &result.sampled_at,
                    )
                {
                    tracing::warn!(device = %result.ip, %error, "Template metric history could not be saved");
                }
                for (index, name, admin, oper) in &result.port_states {
                    match r.observe_port_link(
                        &dev_config,
                        *index,
                        name,
                        *admin,
                        *oper,
                        chrono::Utc::now().timestamp(),
                    ) {
                        Ok(Some(event)) => {
                            alerts.publish(event);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            tracing::error!(device_id=result.device_id,if_index=index,%error,"Port link state could not be persisted")
                        }
                    }
                }

                let mut metric_events = Vec::new();
                if let Some(oid) = &result.sys_object_id
                    && let Err(error) = r.save_device_sys_object_id(&result.ip, oid)
                {
                    tracing::warn!(device = %result.ip, %error, "SNMP identity could not be saved");
                }
                if let Some(metrics) = result.metrics {
                    metric_events.extend(alert_config.system_alerts(
                        &dev_config,
                        metrics.cpu_usage,
                        metrics.memory_usage,
                    ));
                    let _ = r.save_device_metrics(&metrics);
                }

                for sample in &result.samples {
                    let mut sample = sample.clone();
                    let previous = r
                        .get_latest_interface_sample(sample.device_id, sample.if_index)
                        .ok()
                        .flatten();
                    if let Some(prev) = previous.as_ref() {
                        let capacity_bps = result
                            .interface_speeds
                            .get(&sample.if_index)
                            .copied()
                            .unwrap_or(1_000_000_000);
                        sample.bandwidth_utilization =
                            calculate_duplex_bandwidth_utilization_from_deltas(
                                prev.in_octets,
                                sample.in_octets,
                                prev.out_octets,
                                sample.out_octets,
                                interval,
                                capacity_bps,
                            );
                    }
                    metric_events.extend(alert_config.interface_alerts(
                        &dev_config,
                        previous.as_ref(),
                        &sample,
                    ));
                    let _ = r.save_sample(&sample);
                    if let Some(observer) = observer.as_deref() {
                        let history = r
                            .get_recent_interface_samples(sample.device_id, sample.if_index, 3)
                            .unwrap_or_default();
                        observer.observe_interface_sample(&dev_config, &sample, &history, &alerts);
                    }
                }

                if result.status == "online" {
                    let status = if metric_events
                        .iter()
                        .any(|event| event.severity == crate::alert::AlertSeverity::Critical)
                    {
                        "critical"
                    } else if !metric_events.is_empty() {
                        "warning"
                    } else {
                        "online"
                    };
                    let _ = r.update_device_status(&result.ip, status);
                }
                for event in metric_tracker.transitions(result.device_id, metric_events) {
                    let _ = r.save_alert(&AlertEvent {
                        id: None,
                        device_id: result.device_id,
                        alert_type: event.kind.as_str().to_string(),
                        severity: event.severity.to_string(),
                        details: event.message.clone(),
                        created_at: Some(event.occurred_at.to_rfc3339()),
                    });
                    alerts.publish(event);
                }

                // スパイク検出（インターフェース単位）
                match r.check_interface_spikes(result.device_id, spike_threshold) {
                    Ok(spikes) => {
                        for spike in spikes {
                            if verbose {
                                println!(
                                    "polling: SPIKE on {} ({}) {} (if-{}) total_delta={} in_errors={} out_errors={} in_discards={} out_discards={}",
                                    result.name,
                                    result.ip,
                                    spike.if_name,
                                    spike.if_index,
                                    spike.total_delta,
                                    spike.in_errors_delta,
                                    spike.out_errors_delta,
                                    spike.in_discards_delta,
                                    spike.out_discards_delta
                                );
                            }
                            let alert = AlertEvent {
                                id: None,
                                device_id: result.device_id,
                                alert_type: "interface_error_spike".to_string(),
                                severity: "warning".to_string(),
                                details: format!(
                                    "Interface {} (if-{}) spiked by {}: in_errors +{}, out_errors +{}, in_discards +{}, out_discards +{} (threshold: {})",
                                    spike.if_name,
                                    spike.if_index,
                                    spike.total_delta,
                                    spike.in_errors_delta,
                                    spike.out_errors_delta,
                                    spike.in_discards_delta,
                                    spike.out_discards_delta,
                                    spike_threshold
                                ),
                                created_at: None,
                            };
                            let _ = r.save_alert(&alert);
                            alerts.publish(crate::alert::AlertEvent::from_interface_spike(
                                &dev_config,
                                &spike,
                                spike_threshold,
                            ));
                        }
                    }
                    Err(e) => {
                        if verbose {
                            eprintln!("spike check failed for {}: {}", result.ip, e);
                        }
                    }
                }
            }
        }
    }
}

// ポーリング結果を運ぶ型（スレッド間で Send 可能）
struct PollResult {
    sys_object_id: Option<String>,
    ip: String,
    name: String,
    community: String,
    device_id: i64,
    status: String,
    polling_succeeded: bool,
    probe_error: Option<crate::snmp::client::PollFailureKind>,
    sampled_at: String,
    metrics: Option<crate::db::models::DeviceMetrics>,
    template_metrics: Vec<crate::snmp::client::TemplateMetricReading>,
    samples: Vec<crate::db::models::InterfaceSample>,
    interface_speeds: HashMap<i32, u64>,
    port_states: Vec<(i32, String, Option<u32>, Option<u32>)>,
}

impl PollResult {
    fn default_for(ip: String) -> Self {
        Self {
            sys_object_id: None,
            ip,
            name: String::new(),
            community: "public".to_string(),
            device_id: 0,
            status: "offline".to_string(),
            polling_succeeded: false,
            probe_error: Some(crate::snmp::client::PollFailureKind::Unknown),
            sampled_at: chrono_now(),
            metrics: None,
            template_metrics: vec![],
            samples: vec![],
            interface_speeds: HashMap::new(),
            port_states: vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn service_readiness_waits_for_listener_and_honors_shutdown() {
        use super::*;
        use std::sync::atomic::Ordering;

        let directory = tempfile::tempdir().unwrap();
        let repository =
            Repository::new(initialize_database(&directory.path().join("data.db")).unwrap())
                .unwrap();
        let mut config = AppConfig::default();
        config.flow.netflow_port = 0;
        config.flow.ipfix_port = 0;
        config.flow.sflow_port = 0;
        let server = WebServer::new("127.0.0.1", 0, config, repository)
            .with_config_path(directory.path().join("config.toml"));
        let shutdown = Arc::new(AtomicBool::new(false));
        let called = Arc::new(AtomicBool::new(false));
        let callback_shutdown = Arc::clone(&shutdown);
        let callback_called = Arc::clone(&called);
        server
            .start_as_service(
                shutdown,
                Box::new(move || {
                    callback_called.store(true, Ordering::Release);
                    callback_shutdown.store(true, Ordering::Release);
                    Ok(())
                }),
            )
            .unwrap();
        assert!(called.load(Ordering::Acquire));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let repository =
            Repository::new(initialize_database(&directory.path().join("other.db")).unwrap())
                .unwrap();
        let server = WebServer::new("127.0.0.1", port, AppConfig::default(), repository);
        let called = Arc::new(AtomicBool::new(false));
        let callback_called = Arc::clone(&called);
        assert!(
            server
                .start_as_service(
                    Arc::new(AtomicBool::new(false)),
                    Box::new(move || {
                        callback_called.store(true, Ordering::Release);
                        Ok(())
                    }),
                )
                .is_err()
        );
        assert!(!called.load(Ordering::Acquire));
    }

    #[test]
    fn interface_alert_api_validates_identity_and_persists_selection() {
        use super::*;
        let directory = tempfile::tempdir().unwrap();
        let repository =
            Repository::new(initialize_database(&directory.path().join("data.db")).unwrap())
                .unwrap();
        let device = DeviceConfig::new("192.0.2.88", "fixture");
        let id = repository.save_device_config(&device).unwrap();
        repository
            .observe_port_link(
                &DeviceConfig {
                    id: Some(id),
                    ..device
                },
                7,
                "Gi7",
                Some(1),
                Some(1),
                100,
            )
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let path = format!("/api/devices/{id}/interfaces/7/alert");
        let (status, body) =
            api_interface_alert(&path, r#"{"link_down_alert_enabled":true}"#, &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["link_down_alert_enabled"],
            true
        );
        for (invalid, body) in [
            (path.clone(), r#"{"link_down_alert_enabled":"true"}"#),
            (
                path.clone(),
                r#"{"link_down_alert_enabled":true,"topology_link":true}"#,
            ),
            (
                format!("/api/devices/{id}/interfaces/0/alert"),
                r#"{"link_down_alert_enabled":true}"#,
            ),
            (
                format!("/api/devices/{id}/interfaces/9999/alert"),
                r#"{"link_down_alert_enabled":true}"#,
            ),
        ] {
            assert_eq!(
                api_interface_alert(&invalid, body, &repo).0,
                "400 Bad Request"
            );
        }
        assert!(
            repo.lock()
                .unwrap()
                .interface_alert(id, 7)
                .unwrap()
                .link_down_alert_enabled
        );
    }

    #[test]
    fn identity_probe_resolves_encrypted_credentials_defaults_and_explicit_community() {
        use super::*;
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let id = repository
            .save_device_config(&DeviceConfig::new("192.0.2.61", "legacy-secret"))
            .unwrap();
        repository
            .save_device_config(&DeviceConfig::new("192.0.2.62", ""))
            .unwrap();
        let mut global = crate::config::SnmpConfig::default();
        global.default_community = "global-secret".into();
        let resolve = |body: &str| probe_snmp_config(body, &repository, &global).unwrap().1;
        assert_eq!(
            resolve(r#"{"ip":"192.0.2.61"}"#).default_community,
            "legacy-secret"
        );
        for ip in ["192.0.2.62", "192.0.2.63"] {
            assert_eq!(
                resolve(&format!(r#"{{"ip":"{ip}","community":""}}"#)).default_community,
                "global-secret"
            );
        }
        repository
            .set_device_snmp_credentials(
                &[id],
                crate::snmp::credentials::SnmpCredentials {
                    version: Some("3".into()),
                    v3_username: Some("monitor".into()),
                    v3_auth_password: Some("auth-secret".into()),
                    v3_priv_password: Some("privacy-secret".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let resolved = resolve(r#"{"ip":"192.0.2.61"}"#);
        assert_eq!(resolved.credentials.version.as_deref(), Some("3"));
        assert_eq!(
            resolved.credentials.v3_auth_password.as_deref(),
            Some("auth-secret")
        );
        let explicit = resolve(r#"{"ip":"192.0.2.61","community":"probe-secret"}"#);
        assert_eq!(explicit.credentials.version.as_deref(), Some("2c"));
        assert_eq!(explicit.default_community, "probe-secret");
        repository
            .save_device_sys_object_id("192.0.2.61", "1.3.6.1.4.1.9.1.2800")
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let cfg = Arc::new(Mutex::new(AppConfig::default()));
        let devices: serde_json::Value = serde_json::from_str(&api_devices(&repo, &cfg)).unwrap();
        assert_eq!(devices[0]["sys_object_id"], "1.3.6.1.4.1.9.1.2800");
        assert!(devices[1]["sys_object_id"].is_null());
        for body in [r#"{"ip":"not-an-ip"}"#, r#"{"community":"private-marker"}"#] {
            let (status, body) = api_probe_sysobjectid(body, &repo, &cfg);
            assert_eq!(status, "400 Bad Request");
            let response: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(response["ok"], false);
            assert!(response["error"].is_string());
            assert!(!body.contains("private-marker"));
        }
    }

    #[test]
    fn device_snmp_editor_reads_metadata_preserves_secrets_and_resets_overrides() {
        use super::*;
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let id = repository
            .save_device_config(&DeviceConfig::new("192.0.2.61", "old-community"))
            .unwrap();
        repository
            .set_device_snmp_credentials(
                &[id],
                crate::snmp::credentials::SnmpCredentials {
                    version: Some("3".into()),
                    community: Some("private-community-marker".into()),
                    v3_username: Some("monitor".into()),
                    v3_auth_protocol: Some("sha256".into()),
                    v3_auth_password: Some("private-auth-marker".into()),
                    v3_priv_protocol: Some("aes128".into()),
                    v3_priv_password: Some("private-privacy-marker".into()),
                },
            )
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let cfg = Arc::new(Mutex::new(AppConfig::default()));
        let (status, body) = api_get_device_snmp_credentials("192.0.2.61", &repo);
        assert_eq!(status, "200 OK");
        for secret in [
            "private-community-marker",
            "private-auth-marker",
            "private-privacy-marker",
        ] {
            assert!(!body.contains(secret));
        }
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["devices"]["credentials"]["version"], "3");
        assert_eq!(value["devices"]["secret_configured"]["community"], true);
        let request = serde_json::json!({"device_ids":[id],"preserve_secrets":true,"credentials":{"version":"3","v3_username":"new-monitor","v3_auth_protocol":"sha256","v3_priv_protocol":"aes128"}});
        assert_eq!(
            api_device_snmp_credentials(&request.to_string(), &repo, &cfg).0,
            "200 OK"
        );
        let stored = repo
            .lock()
            .unwrap()
            .device_snmp_credentials("192.0.2.61")
            .unwrap();
        assert_eq!(stored.v3_username.as_deref(), Some("new-monitor"));
        assert_eq!(
            stored.community.as_deref(),
            Some("private-community-marker")
        );
        assert_eq!(
            stored.v3_auth_password.as_deref(),
            Some("private-auth-marker")
        );
        assert_eq!(
            stored.v3_priv_password.as_deref(),
            Some("private-privacy-marker")
        );
        let reset = serde_json::json!({"device_ids":[id],"credentials":{}});
        assert_eq!(
            api_device_snmp_credentials(&reset.to_string(), &repo, &cfg).0,
            "200 OK"
        );
        let (_, body) = api_get_device_snmp_credentials("192.0.2.61", &repo);
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["devices"]["individual_configured"], false);
        assert_eq!(value["devices"]["secret_configured"]["community"], false);
        assert!(
            repo.lock()
                .unwrap()
                .find_device_by_ip("192.0.2.61")
                .unwrap()
                .unwrap()
                .community
                .is_empty()
        );
    }

    #[test]
    fn diagnostic_results_are_not_separated_from_target_by_the_definition_editor() {
        use super::*;
        let cfg = Arc::new(Mutex::new(AppConfig::default()));
        let diagnostics = page_diagnostics("/diagnostics", &cfg, None);
        assert!(!diagnostics.contains("id='snmp-definitions'"));
        assert!(!diagnostics.contains("/static/js/snmp-definitions.js"));
        assert_eq!(
            diagnostics.matches("data-i18n='diagnostics_help'").count(),
            1
        );
        assert!(diagnostics.contains("</div></main>"));
        let settings = page_settings(&cfg, None, true);
        assert!(settings.contains("href='/settings/snmp'"));
        assert!(!settings.contains("id='community'"));
        assert!(!settings.contains("id='snmp-connection-form'"));
        let editor = page_snmp_definitions(None);
        assert!(editor.contains("id='snmp-connection-form'"));
        assert!(editor.contains("id='community'"));
        assert!(editor.contains("href='/settings'"));
        assert!(editor.contains("id='snmp-definitions'"));
        assert!(editor.contains("/static/js/snmp-definitions.js"));
        assert!(!editor.contains("/static/js/diagnostics.js"));
        assert!(!editor.contains("id='diag-run-btn'"));
    }

    #[test]
    fn diagnostics_deep_link_renders_before_running_probe() {
        use super::*;
        let cfg = Arc::new(Mutex::new(AppConfig::default()));
        let html = page_diagnostics(
            "/diagnostics?ip=not-an-ip&community=ignored-secret",
            &cfg,
            None,
        );
        assert!(html.contains("value='not-an-ip'"));
        assert!(html.contains("data-diagnostics-autostart"));
        assert!(!html.contains("ignored-secret"));
        assert!(!html.contains("<p class='diag-error'>"));

        let params = HashMap::from([("ip".to_string(), "not-an-ip".to_string())]);
        let result = page_diagnostics_from_params(params, &cfg, None, true);
        assert!(result.contains("<p class='diag-error'>"));
        assert!(!result.contains("data-diagnostics-autostart"));
        assert!(
            !page_diagnostics("/diagnostics", &cfg, None).contains("data-diagnostics-autostart")
        );
    }

    #[test]
    fn credential_responses_are_masked_and_empty_settings_preserve_encrypted_values() {
        use super::*;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let secret = "API-private-marker-471239";
        let mut config = AppConfig::default();
        config.snmp.default_community = secret.into();
        persist_config(&config, &path).unwrap();
        let cfg = Arc::new(Mutex::new(config));
        let repo = Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
            .unwrap();
        repo.save_device_config(&DeviceConfig::new("192.0.2.1", secret))
            .unwrap();
        let repo = Arc::new(Mutex::new(repo));
        for response in [
            api_devices(&repo, &cfg),
            api_device_detail("192.0.2.1", &repo, &cfg, false),
            api_get_settings(&cfg),
            page_dashboard(&repo, &cfg, None, false),
            page_settings(&cfg, None, true),
            page_snmp_definitions(None),
            page_diagnostics("/diagnostics", &cfg, None),
        ] {
            assert!(!response.contains(secret));
        }
        let devices: serde_json::Value = serde_json::from_str(&api_devices(&repo, &cfg)).unwrap();
        assert_eq!(devices[0]["community"], crate::crypto::MASK);
        assert_eq!(devices[0]["community_configured"], true);
        let escaped_secret = "brace}quote\"backslash\\日本語";
        let registration = serde_json::json!([{"ip":"192.0.2.2","community":escaped_secret}]);
        assert!(
            api_register(&registration.to_string(), &repo, WebLimits::community())
                .contains("registered")
        );
        assert_eq!(
            repo.lock()
                .unwrap()
                .find_device_by_ip("192.0.2.2")
                .unwrap()
                .unwrap()
                .community,
            escaped_secret
        );
        let invalid = api_register(
            r#"[{"ip":"invalid","community":"must-not-be-echoed"}]"#,
            &repo,
            WebLimits::community(),
        );
        assert!(invalid.contains("error"));
        assert!(!invalid.contains("must-not-be-echoed"));
        let body = api_post_settings(
            r#"{"default_community":"","interval_seconds":45}"#,
            &cfg,
            &path,
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["ok"],
            true
        );
        assert_eq!(cfg.lock().unwrap().snmp.default_community, secret);
        assert_eq!(
            AppConfig::load(&path).unwrap().snmp.default_community,
            secret
        );
        assert!(!std::fs::read_to_string(&path).unwrap().contains(secret));
        let mut job = ScanJob::new(1);
        job.state = ScanState::Done;
        job.found.push(DeviceConfig::new("192.0.2.1", secret));
        let jobs = Arc::new(Mutex::new(HashMap::from([("job".into(), job)])));
        let result = api_scan_status("job", &jobs);
        assert!(!result.contains(secret));
        assert!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["devices"][0]
                .get("community")
                .is_none()
        );
        std::fs::remove_file(directory.path().join("secret.key")).unwrap();
        let encrypted = std::fs::read_to_string(&path).unwrap();
        assert!(api_post_settings(r#"{"interval_seconds":60}"#, &cfg, &path).contains("error"));
        assert_eq!(cfg.lock().unwrap().polling.interval_seconds, 45);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), encrypted);
    }

    #[test]
    fn bulk_action_api_validates_and_applies_selected_devices() {
        use crate::device::DeviceConfig;
        let repo = Arc::new(Mutex::new(
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap(),
        ));
        {
            let repository = repo.lock().unwrap();
            repository
                .save_device_config(&DeviceConfig::new("192.0.2.1", "private"))
                .unwrap();
            repository
                .save_device_config(&DeviceConfig::new("192.0.2.2", "private"))
                .unwrap();
        }
        for body in [
            "{}",
            r#"{"action":"unknown","device_ids":[1]}"#,
            r#"{"action":"unregister","device_ids":[1,999]}"#,
            r#"{"action":"unregister","device_ids":[1,1]}"#,
            r#"{"action":"add_tags","device_ids":[1],"tags":[]}"#,
            r#"{"action":"add_tags","device_ids":[1],"tags":[4]}"#,
            r#"{"action":"unregister","device_ids":[1],"tags":["unexpected"]}"#,
        ] {
            assert_eq!(super::api_bulk_action(body, &repo).0, "400 Bad Request");
            assert_eq!(repo.lock().unwrap().list_devices().unwrap().len(), 2);
        }
        let (status, body) = super::api_bulk_action(
            r#"{"action":"add_tags","device_ids":[1,2],"tags":["東京","Core"]}"#,
            &repo,
        );
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["devices"]["affected"],
            2
        );
        assert_eq!(
            repo.lock().unwrap().list_devices().unwrap()[0].tags,
            ["東京", "Core"]
        );
        assert_eq!(
            super::api_bulk_action(r#"{"action":"unregister","device_ids":[1,2]}"#, &repo).0,
            "200 OK"
        );
        assert!(repo.lock().unwrap().list_devices().unwrap().is_empty());
    }

    #[test]
    fn metadata_apis_validate_persist_preview_and_escape_embedded_json() {
        use crate::{
            db::{repository::Repository, sqlite::initialize_database},
            device::DeviceConfig,
        };
        use std::{
            path::Path,
            sync::{Arc, Mutex},
        };
        let repository =
            Repository::new(initialize_database(Path::new(":memory:")).unwrap()).unwrap();
        repository
            .save_device_config(&DeviceConfig::new("192.0.2.1", "public"))
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let config = Arc::new(Mutex::new(crate::config::AppConfig::default()));
        for body in ["{", r#"{"display_name":1,"tags":[]}"#, r#"{"tags":"bad"}"#] {
            assert_eq!(
                super::api_device_metadata("192.0.2.1", body, &repo).0,
                "400 Bad Request"
            );
        }
        let alias = "東京SW-01</script><script>alert(1)</script>";
        let body = serde_json::json!({"display_name":alias, "tags":["東京HQ","Core"]}).to_string();
        assert_eq!(
            super::api_device_metadata("192.0.2.1", &body, &repo).0,
            "200 OK"
        );
        assert_eq!(
            super::api_device_metadata("192.0.2.99", &body, &repo).0,
            "400 Bad Request"
        );
        let devices: serde_json::Value =
            serde_json::from_str(&super::api_devices(&repo, &config)).unwrap();
        assert_eq!(devices[0]["display_name"], alias);
        assert_eq!(devices[0]["id"], 1);
        assert_eq!(devices[0]["tags"], serde_json::json!(["東京HQ", "Core"]));
        let detail: serde_json::Value = serde_json::from_str(&super::api_device_detail(
            "192.0.2.1",
            &repo,
            &config,
            false,
        ))
        .unwrap();
        assert_eq!(detail["display_name"], alias);
        assert_eq!(detail["name"], "device-1");
        assert_eq!(detail["device_id"], "192.0.2.1");
        assert_eq!(detail["id"], 1);
        let html = super::page_dashboard(&repo, &config, None, false);
        assert!(!html.contains(alias));
        assert!(html.contains("\\u003c/script\\u003e"));
        let request = r#"{"device_ids":[1],"prefix":"大阪SW-","padding":2,"sort_by":"ip_asc"}"#;
        let (status, preview) = super::api_bulk_rename(request, &repo, true);
        assert_eq!(status, "200 OK");
        assert_eq!(
            repo.lock().unwrap().list_devices().unwrap()[0]
                .display_name
                .as_deref(),
            Some(alias)
        );
        assert_eq!(super::api_bulk_rename(request, &repo, false).1, preview);
        assert_eq!(
            super::api_bulk_rename("{}", &repo, false).0,
            "400 Bad Request"
        );
        let broken = Arc::new(Mutex::new(
            Repository::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap(),
        ));
        assert_eq!(
            super::api_device_metadata("192.0.2.1", &body, &broken).0,
            "500 Internal Server Error"
        );
    }

    use super::{
        MAX_MONITORED_NODES, WebLimits, WebServer, WebTopologyEdge, WebTopologyInterface,
        WebTopologyReport, annotate_edge_health, api_acknowledge_alert, api_acknowledge_all_alerts,
        api_alert_history, api_clear_alert_history, api_flow_analytics, api_live_flow_analytics,
        classify_interface_diagnostic, effective_interface_link_status, evaluate_port_health,
        merge_duplicate_edges, page_alerts, page_dashboard, page_device_detail, page_discovery,
        parse_cdp_edges, persist_config, strip_community,
    };
    use crate::config::AppConfig;
    use crate::db::models::{Device, FlowRecord, InterfacePortDelta, InterfaceSample};
    use crate::db::repository::Repository;
    use crate::db::sqlite::initialize_database;
    use crate::device::DeviceConfig;
    use rusqlite::Connection;
    use std::collections::BTreeMap;

    #[test]
    fn community_navigation_uses_tracepulse_branding() {
        let navigation = super::navigation_html(None);

        assert!(navigation.contains("aria-label='TracePulse'"));
        assert!(!navigation.contains("Enterprise"));
    }

    #[test]
    fn enterprise_can_override_core_settings_path() {
        let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
        let path = std::path::PathBuf::from("enterprise-settings.toml");
        let server = WebServer::new(
            "127.0.0.1",
            0,
            AppConfig::default(),
            Repository::new(connection).unwrap(),
        )
        .with_config_path(path.clone());
        assert_eq!(server.config_path, path);
    }

    #[test]
    fn redacts_community_values_recursively() {
        let body = r#"{"devices":[{"ip":"192.0.2.1","community":"private"}],"snmp":{"default_community":"private"},"ok":true}"#;
        let redacted = strip_community(body.to_string());
        let value: serde_json::Value = serde_json::from_str(&redacted).unwrap();
        assert!(value["devices"][0].get("community").is_none());
        assert!(value["snmp"].get("default_community").is_none());
        assert_eq!(value["devices"][0]["ip"], "192.0.2.1");
    }

    #[test]
    fn extension_guard_rejects_core_api_before_dispatch() {
        use super::{
            ConnectionContext, WebExtensionProvider, WebExtensionResponse, WebServer,
            handle_connection,
        };
        use std::collections::HashMap;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::Arc;

        struct Deny;
        impl WebExtensionProvider for Deny {
            fn handle_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
            ) -> Option<WebExtensionResponse> {
                None
            }
            fn authorize_request(
                &self,
                _: &str,
                _: &str,
                _: &HashMap<String, String>,
                _: &str,
            ) -> Result<(), WebExtensionResponse> {
                Err(WebExtensionResponse {
                    status: "401 Unauthorized".into(),
                    content_type: "application/json".into(),
                    body: "{}".into(),
                    no_cache: true,
                })
            }
        }
        let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
        let server = WebServer::with_limits(
            "127.0.0.1",
            0,
            AppConfig::default(),
            Repository::new(connection).unwrap(),
            WebLimits::community(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(
                stream,
                ConnectionContext {
                    repo: Arc::clone(&server.repository),
                    jobs: Arc::clone(&server.jobs),
                    cfg: Arc::clone(&server.config),
                    cfg_path: server.config_path.clone(),
                    limits: server.limits,
                    web_extension: Some(Arc::new(Deny)),
                    community_notifications: None,
                    authority: None,
                },
            )
            .unwrap();
        });
        let mut client = TcpStream::connect(endpoint).unwrap();
        client
            .write_all(b"GET /api/summary HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        worker.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 401 Unauthorized"));
    }

    #[test]
    fn binary_extension_is_authorized_and_preserves_wire_bytes() {
        use super::{
            ConnectionContext, WebExtensionBinaryReply, WebExtensionProvider, WebExtensionResponse,
            WebServer, handle_connection,
        };
        use std::collections::HashMap;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::Arc;

        struct Binary(bool);
        impl WebExtensionProvider for Binary {
            fn handle_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
            ) -> Option<WebExtensionResponse> {
                None
            }
            fn authorize_request(
                &self,
                _: &str,
                _: &str,
                _: &HashMap<String, String>,
                _: &str,
            ) -> Result<(), WebExtensionResponse> {
                if self.0 {
                    Ok(())
                } else {
                    Err(WebExtensionResponse {
                        status: "401 Unauthorized".into(),
                        content_type: "application/json".into(),
                        body: "{}".into(),
                        no_cache: true,
                    })
                }
            }
            fn handle_binary_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
                _: &HashMap<String, String>,
            ) -> Option<WebExtensionBinaryReply> {
                Some(WebExtensionBinaryReply {
                    status: "200 OK".into(),
                    content_type: "application/zip".into(),
                    body: vec![0x50, 0x4b, 0x00, 0x80, 0xff],
                    no_cache: true,
                    headers: vec![(
                        "Content-Disposition".into(),
                        "attachment; filename=\"test.zip\"".into(),
                    )],
                })
            }
        }
        for allowed in [false, true] {
            let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
            let server = WebServer::with_limits(
                "127.0.0.1",
                0,
                AppConfig::default(),
                Repository::new(connection).unwrap(),
                WebLimits::community(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let worker = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                handle_connection(
                    stream,
                    ConnectionContext {
                        repo: Arc::clone(&server.repository),
                        jobs: Arc::clone(&server.jobs),
                        cfg: Arc::clone(&server.config),
                        cfg_path: server.config_path.clone(),
                        limits: server.limits,
                        web_extension: Some(Arc::new(Binary(allowed))),
                        community_notifications: None,
                        authority: None,
                    },
                )
                .unwrap();
            });
            let mut client = TcpStream::connect(address).unwrap();
            client
                .write_all(b"POST /binary HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).unwrap();
            worker.join().unwrap();
            let end = response
                .windows(4)
                .position(|part| part == b"\r\n\r\n")
                .unwrap()
                + 4;
            let headers = std::str::from_utf8(&response[..end]).unwrap();
            if allowed {
                assert!(headers.starts_with("HTTP/1.1 200 OK"));
                assert!(headers.contains("Content-Type: application/zip\r\n"));
                assert!(headers.contains("Content-Length: 5\r\n"));
                assert!(headers.contains("Cache-Control: no-store\r\n"));
                assert!(
                    headers.contains("Content-Disposition: attachment; filename=\"test.zip\"\r\n")
                );
                assert_eq!(&response[end..], &[0x50, 0x4b, 0x00, 0x80, 0xff]);
            } else {
                assert!(headers.starts_with("HTTP/1.1 401 Unauthorized"));
            }
        }
    }
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    #[test]
    fn websocket_upgrade_preserves_first_diagnostic_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let request = super::parse_request(&stream).unwrap();
            assert_eq!(request.path, "/ws/diagnostics");
            let key = request.headers.get("sec-websocket-key").unwrap();
            let connection = crate::diagnostics::Connection::accept(stream, key).unwrap();
            crate::diagnostics::handle(connection).unwrap();
        });
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        stream.write_all(b"GET /ws/diagnostics HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        assert!(header.starts_with(b"HTTP/1.1 101"));
        let payload = br#"{"kind":"ping","target":"127.0.0.1","count":5}"#;
        let mask = [1_u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        stream.write_all(&frame).unwrap();
        for sequence in 1..=5 {
            let mut frame_header = [0; 2];
            stream.read_exact(&mut frame_header).unwrap();
            assert_eq!(frame_header[0], 0x81);
            let length = match frame_header[1] & 0x7f {
                126 => {
                    let mut bytes = [0; 2];
                    stream.read_exact(&mut bytes).unwrap();
                    u16::from_be_bytes(bytes) as usize
                }
                length => length as usize,
            };
            let mut result = vec![0; length];
            stream.read_exact(&mut result).unwrap();
            let message: serde_json::Value = serde_json::from_slice(&result).unwrap();
            assert!(
                message["line"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("PING {sequence}:"))
            );
            assert_eq!(message["done"], sequence == 5);
            if sequence == 5 {
                assert_eq!(message["message_type"], "ping_result");
                assert_eq!(message["data"]["sent"], 5);
                assert_eq!(
                    message["data"]["received"].as_u64().unwrap()
                        + message["data"]["lost"].as_u64().unwrap(),
                    5
                );
            }
        }
        server.join().unwrap();
    }

    #[test]
    fn flow_analytics_api_exposes_extended_contract() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let connection = initialize_database(&path).expect("database should initialize");
        let repository = Repository::new(connection).unwrap();
        repository
            .save_flow_record(&FlowRecord {
                exporter_ip: Some("192.0.2.10".to_string()),
                source_ip: "192.0.2.1".to_string(),
                destination_ip: "198.51.100.2".to_string(),
                source_port: 50000,
                destination_port: 443,
                protocol: "TCP".to_string(),
                bytes: 1000,
                packets: 10,
                ingress_if_index: Some(7),
                egress_if_index: Some(8),
                tcp_flags: 0x12,
                sampling_rate: 1,
                dscp: 0,
                bgp_next_hop: None,
                l7_hostname: None,
                observed_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            })
            .expect("flow should save");
        let repository = Arc::new(Mutex::new(repository));
        let body = api_flow_analytics(&repository, 300, 10);
        let data: serde_json::Value =
            serde_json::from_str(&body).expect("valid flow analytics JSON");
        assert!(data["summary"].is_object());
        assert!(data["protocols"].is_array());
        let talker = &data["top_talkers"][0];
        assert_eq!(talker["packets"], 10);
        assert_eq!(talker["tcp_flags"], serde_json::json!(["SYN", "ACK"]));
        assert_eq!(talker["ingress_if_index"], 7);
        assert_eq!(talker["ingress_if_name"], "if-7");
        assert_eq!(talker["egress_if_index"], 8);
        assert_eq!(talker["egress_if_name"], "if-8");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn dashboard_has_no_extension_without_provider() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let repository =
            Repository::new(initialize_database(&path).expect("database should initialize"))
                .unwrap();
        let repository = Arc::new(Mutex::new(repository));
        let config = Arc::new(Mutex::new(AppConfig::default()));

        let community = page_dashboard(&repository, &config, None, false);
        assert!(!community.contains("Sankey Flow"));
        assert!(!community.contains("GeoIP / ASN"));
        assert!(!community.contains("BGP / QoS"));
        assert!(!community.contains("Threat Badges"));
        assert!(!community.contains("Flow Explorer"));
        assert!(community.contains("--tp-accent:#38c5b2"));
        assert!(community.contains("body main .card { background:var(--tp-surface); }"));
        assert_eq!(
            community
                .matches("class='dashboard-device-management'")
                .count(),
            1
        );
        assert!(
            community.contains(
                "<div class='dashboard-device-management'><section id='device-attention'"
            )
        );
        assert!(community.contains("</tr></thead><tbody id='dash-tbody'></tbody></table></div></div><section class='detail-section dashboard-recent-alerts'"));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn community_settings_include_shared_notifications_and_maintenance() {
        let config = Arc::new(Mutex::new(AppConfig::default()));
        let html = super::page_settings(&config, None, true);
        assert!(html.contains("destination-grid"));
        assert!(html.contains("notifications.js"));
        assert!(html.contains("id='core-maintenance'"));
        assert!(html.contains("href='/settings/snmp'"));
        assert!(super::page_snmp_definitions(None).contains(
            "TraceWorks assumes no liability for unauthorized access to proprietary vendor metrics."
        ));
    }

    #[test]
    fn shared_notification_api_persists_settings_and_requires_same_origin_mutations() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("core.db");
        let connection = initialize_database(&database).unwrap();
        connection
            .execute(
                "INSERT INTO devices(id,name,ip,community,device_type,status)
            VALUES(1,'fixture','192.0.2.1','fixture','switch','online')",
                [],
            )
            .unwrap();
        let runtime = Arc::new(
            crate::notifications::NotificationRuntime::open(
                directory.path().join("config.toml"),
                database,
            )
            .unwrap(),
        );
        let context = super::CommunityNotificationContext {
            runtime: runtime.clone(),
            authority: "127.0.0.1:18080".into(),
        };
        let mut headers =
            std::collections::HashMap::from([("host".into(), "127.0.0.1:18080".into())]);
        assert!(context.authorized("GET", &headers));
        assert!(!context.authorized("POST", &headers));
        headers.insert("origin".into(), "http://untrusted.invalid".into());
        assert!(!context.authorized("PUT", &headers));
        headers.insert("origin".into(), "http://127.0.0.1:18080".into());
        assert!(context.authorized("PUT", &headers));
        headers.insert("host".into(), "untrusted.invalid".into());
        assert!(!context.authorized("GET", &headers));
        let call = |method: &str, path: &str, body: &str| {
            super::common_notification_response(&runtime, method, path, body).unwrap()
        };
        assert_eq!(call("POST", "/api/notifications", "{}").0, "200 OK");
        let (_, document) = call("GET", "/api/notifications", "");
        assert!(
            serde_json::from_str::<serde_json::Value>(&document).unwrap()["webhook"].is_object()
        );
        assert_eq!(call("POST", "/api/notifications", "{").0, "400 Bad Request");
        for id in ["null", "1"] {
            let request_body = format!(
                r#"{{"device_id":{id},"enabled":true,"duration":3600,"reason":"fixture"}}"#
            );
            let (status, body) = call("POST", "/api/maintenance", &request_body);
            assert_eq!(status, "200 OK", "{body}");
            let value: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                if id == "null" {
                    &value["global"]["enabled"]
                } else {
                    &value["devices"][id]["enabled"]
                },
                true
            );
        }
        assert_eq!(
            call(
                "POST",
                "/api/maintenance",
                r#"{"enabled":true,"duration":60}"#
            )
            .0,
            "400 Bad Request"
        );
        assert_eq!(
            call(
                "POST",
                "/api/maintenance",
                r#"{"device_id":999,"enabled":true}"#
            )
            .0,
            "404 Not Found"
        );
        assert_eq!(
            call("DELETE", "/api/maintenance", "").0,
            "405 Method Not Allowed"
        );
    }

    #[test]
    fn account_menu_is_after_language_controls() {
        struct AccountMenu;
        impl super::WebExtensionProvider for AccountMenu {
            fn handle_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
            ) -> Option<super::WebExtensionResponse> {
                None
            }

            fn account_menu_html(&self) -> String {
                "<button id='account-trigger'>Account</button>".into()
            }

            fn settings_navigation_html(&self) -> String {
                "<a href='/users'>User Management</a>".into()
            }
        }
        let navigation = super::navigation_html(Some(&AccountMenu));
        assert!(
            navigation.find("User Management").unwrap()
                < navigation.find("href='/settings'").unwrap()
        );
        assert!(
            navigation.find("href='/diagnostics'").unwrap()
                < navigation.find("User Management").unwrap()
        );
        assert!(
            navigation.find("lang-select").unwrap() < navigation.find("account-trigger").unwrap()
        );
        assert!(navigation.find("account-trigger").unwrap() < navigation.find("</nav>").unwrap());
        let links = navigation.split("<div class='nav-links'>").nth(1).unwrap();
        let (links, controls) = links.split_once("<div class='nav-controls'>").unwrap();
        assert!(links.contains("User Management"));
        assert!(!links.contains("theme-select"));
        assert!(controls.contains("account-trigger"));
        assert!(controls.contains("for='theme-select'"));
        assert!(controls.contains("for='lang-select'"));
        assert!(controls.contains("Account</button>  </div>\n</nav>"));
    }

    #[test]
    fn restricted_settings_hide_core_credentials_and_actions() {
        struct OperatorSettings;
        impl super::WebExtensionProvider for OperatorSettings {
            fn handle_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
            ) -> Option<super::WebExtensionResponse> {
                None
            }

            fn settings_html(&self) -> String {
                "<section id='operator-settings'>Notifications and alert rules</section>".into()
            }

            fn operator_settings_html(&self) -> String {
                "<section id='operator-alert-rules'>Alert thresholds</section>".into()
            }
        }
        let config = Arc::new(Mutex::new(AppConfig::default()));
        let html = super::page_settings(&config, Some(&OperatorSettings), false);
        assert!(html.contains("operator-settings"));
        assert!(html.contains("operator-alert-rules"));
        assert!(!html.contains("var INIT"));
        assert!(!html.contains("settings.js"));
        assert!(!html.contains("saveSettings()"));
    }

    #[test]
    fn settings_maintenance_follows_save_actions_without_affecting_community() {
        struct Maintenance;
        impl super::WebExtensionProvider for Maintenance {
            fn handle_request(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: &str,
            ) -> Option<super::WebExtensionResponse> {
                None
            }

            fn settings_html(&self) -> String {
                "<section id='extra-settings'></section>".into()
            }

            fn settings_maintenance_html(&self) -> String {
                "<section id='maintenance'></section>".into()
            }
        }
        let config = Arc::new(Mutex::new(AppConfig::default()));
        let html = super::page_settings(&config, Some(&Maintenance), true);
        assert!(html.find("id='extra-settings'").unwrap() < html.find("saveSettings()").unwrap());
        assert!(html.find("saveSettings()").unwrap() < html.find("id='maintenance'").unwrap());
        assert!(!super::page_settings(&config, None, true).contains("id='maintenance'"));
    }

    #[test]
    fn device_detail_hides_traffic_section_until_flow_data_arrives() {
        struct ExtraDiagnostics;
        impl super::WebExtensionProvider for ExtraDiagnostics {
            fn handle_request(
                &self,
                _method: &str,
                _path: &str,
                _query: &str,
                _body: &str,
            ) -> Option<super::WebExtensionResponse> {
                None
            }

            fn device_diagnostics_buttons(&self) -> String {
                "<button>Extra Probe</button>".to_string()
            }

            fn device_diagnostics_scripts(&self) -> String {
                "<script src='/static/js/extra-probe.js'></script>".to_string()
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let repository =
            Repository::new(initialize_database(&path).expect("database should initialize"))
                .unwrap();
        repository
            .save_device(&Device {
                id: None,
                display_name: None,
                tags: Vec::new(),
                name: "router".to_string(),
                ip: "192.0.2.1".to_string(),
                community: "public".to_string(),
                device_type: "router".to_string(),
                status: "online".to_string(),
                last_seen_at: None,
                created_at: None,
                updated_at: None,
            })
            .expect("device should save");
        let repository = Arc::new(Mutex::new(repository));
        let html = page_device_detail("192.0.2.1", &repository, None);
        assert!(html.contains("openActiveDiagnostic(DEVICE_IP,'ping')"));
        assert!(html.contains("openActiveDiagnosticWithPortPrompt(DEVICE_IP,'port',80)"));
        assert!(html.contains("/static/js/diagnostics.js"));
        assert!(!html.contains("Extra Probe"));
        assert!(html.contains("id='template-metrics'"));
        let passive = super::api_device_detail(
            "192.0.2.1",
            &repository,
            &Arc::new(Mutex::new(AppConfig::default())),
            false,
        );
        let passive: serde_json::Value = serde_json::from_str(&passive).unwrap();
        assert_eq!(passive["template_metrics"], serde_json::json!([]));
        assert!(passive["template_metrics_error"].is_null());
        assert!(passive["sys_object_id"].is_null());
        assert!(passive["snmp_profile"].is_null());
        repository
            .lock()
            .unwrap()
            .save_device_sys_object_id("192.0.2.1", "1.3.6.1.4.1.1182.2")
            .unwrap();
        let identified: serde_json::Value = serde_json::from_str(&super::api_device_detail(
            "192.0.2.1",
            &repository,
            &Arc::new(Mutex::new(AppConfig::default())),
            false,
        ))
        .unwrap();
        assert_eq!(identified["sys_object_id"], "1.3.6.1.4.1.1182.2");
        assert!(identified["snmp_profile"]["id"].is_string());

        assert!(html.contains("id='traffic-protocols-section' style='display:none'"));
        let extended = page_device_detail("192.0.2.1", &repository, Some(&ExtraDiagnostics));
        assert!(extended.contains("<button>Extra Probe</button>"));
        let base_script = extended.find("/static/js/diagnostics.js").unwrap();
        let extra_script = extended.find("/static/js/extra-probe.js").unwrap();
        assert!(base_script < extra_script);
        assert!(!html.contains("extra-probe.js"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn dom_device_api_exposes_nullable_tx_rx_power_from_persisted_samples() {
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let device = crate::device::types::DeviceConfig::new("192.0.2.77", "public");
        let id = repository.save_device_config(&device).unwrap();
        let mut interface = crate::monitor::interface::InterfaceMonitor::new(7, "xe-0/0/0");
        interface.rx_optical_power_dbm = Some(-3.5);
        interface.tx_power_dbm = Some(-4.2);
        repository.save_sample(&interface.into_sample(id)).unwrap();
        repository
            .save_sample(
                &crate::monitor::interface::InterfaceMonitor::new(8, "copper").into_sample(id),
            )
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let body = super::api_device_detail(
            &device.ip,
            &repo,
            &Arc::new(Mutex::new(AppConfig::default())),
            false,
        );
        let data: serde_json::Value = serde_json::from_str(&body).unwrap();
        let interfaces = data["interfaces"].as_array().unwrap();
        let optical = interfaces
            .iter()
            .find(|interface| interface["if_index"] == 7)
            .unwrap();
        assert_eq!(optical["rx_power_dbm"], -3.5);
        assert_eq!(optical["tx_power_dbm"], -4.2);
        let copper = interfaces
            .iter()
            .find(|interface| interface["if_index"] == 8)
            .unwrap();
        assert!(copper["rx_power_dbm"].is_null());
        assert!(copper["tx_power_dbm"].is_null());
        let html = super::page_device_detail(&device.ip, &repo, None);
        assert!(html.contains("<th>Tx Power</th><th>Rx Power</th>"));
    }

    #[test]
    fn live_flow_analytics_exposes_all_sections() {
        let records = vec![FlowRecord {
            exporter_ip: Some("192.0.2.10".to_string()),
            source_ip: "192.0.2.1".to_string(),
            destination_ip: "198.51.100.2".to_string(),
            source_port: 50000,
            destination_port: 443,
            protocol: "TCP".to_string(),
            bytes: 2048,
            packets: 20,
            ingress_if_index: Some(7),
            egress_if_index: Some(8),
            tcp_flags: 0x12,
            sampling_rate: 1,
            dscp: 0,
            bgp_next_hop: None,
            l7_hostname: None,
            observed_at: "2026-09-12 12:00:00".to_string(),
        }];
        let body = api_live_flow_analytics(&records, 60, 10);
        let data: serde_json::Value =
            serde_json::from_str(&body).expect("valid live analytics JSON");
        assert_eq!(
            data["top_talkers"][0]["tcp_flags"],
            serde_json::json!(["SYN", "ACK"])
        );
        for section in [
            "summary",
            "timeseries",
            "protocols",
            "applications",
            "top_sources",
            "top_destinations",
            "top_talkers",
        ] {
            assert!(
                body.contains(&format!("\"{section}\"")),
                "missing {section}: {body}"
            );
        }
        assert!(body.contains("HTTPS (TCP/443)"));
        assert!(body.contains("tcp_flags"));
    }

    #[test]
    fn long_window_rollup_preserves_flags_and_exporter_interface_names() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let connection = initialize_database(&path).expect("database should initialize");
        let repository = Repository::new(connection).unwrap();
        let device_id = repository
            .save_device(&Device {
                id: None,
                name: "exporter".to_string(),
                display_name: None,
                tags: Vec::new(),
                ip: "192.0.2.10".to_string(),
                community: "public".to_string(),
                device_type: "router".to_string(),
                status: "online".to_string(),
                last_seen_at: None,
                created_at: None,
                updated_at: None,
            })
            .expect("exporter should save");
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        repository
            .save_sample(&InterfaceSample {
                id: None,
                device_id,
                if_index: 7,
                if_name: "Gigabit\"Ethernet\\1\tport".to_string(),
                link_status: "up".to_string(),
                in_errors: 0,
                out_errors: 0,
                in_packets: 0,
                out_packets: 0,
                in_discards: 0,
                out_discards: 0,
                late_collisions: 0,
                fcs_errors: 0,
                alignment_errors: 0,
                frame_too_longs: 0,
                internal_mac_receive_errors: 0,
                rx_optical_power_dbm: None,
                tx_power_dbm: None,
                in_octets: 0,
                out_octets: 0,
                bandwidth_utilization: 0.0,
                sampled_at: now.clone(),
            })
            .expect("interface sample should save");
        repository
            .save_flow_record(&FlowRecord {
                exporter_ip: Some("192.0.2.10".to_string()),
                source_ip: "192.0.2.1".to_string(),
                destination_ip: "198.51.100.2".to_string(),
                source_port: 50000,
                destination_port: 443,
                protocol: "TCP".to_string(),
                bytes: 1000,
                packets: 10,
                ingress_if_index: Some(7),
                egress_if_index: Some(0),
                tcp_flags: 0x12,
                sampling_rate: 1,
                dscp: 0,
                bgp_next_hop: None,
                l7_hostname: None,
                observed_at: now,
            })
            .expect("flow should save");
        let repository = Arc::new(Mutex::new(repository));
        for window in [3600, 86400] {
            let body = api_flow_analytics(&repository, window, 10);
            let data: serde_json::Value =
                serde_json::from_str(&body).expect("valid flow analytics JSON");
            let talker = &data["top_talkers"][0];
            assert_eq!(talker["ingress_if_name"], "Gigabit\"Ethernet\\1\tport");
            assert_eq!(talker["egress_if_name"], "Internal/Local");
            assert_eq!(talker["tcp_flags"], serde_json::json!(["SYN", "ACK"]));
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn persist_config_preserves_unmanaged_toml_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
        &path,
        "[polling]\ninterval_seconds = 10\ncustom_polling_key = true\n\n[notifier]\nendpoint = 'https://example.invalid'\n",
      )
      .expect("test config should be written");

        let mut config = AppConfig::default();
        config.polling.interval_seconds = 45;
        persist_config(&config, &path).expect("config should be persisted");

        let content = std::fs::read_to_string(&path).expect("test config should be readable");
        let root: toml::Table = content
            .parse()
            .expect("persisted config should be valid TOML");
        let polling = root["polling"]
            .as_table()
            .expect("polling should be a table");
        let notifier = root["notifier"]
            .as_table()
            .expect("notifier should be preserved");

        assert_eq!(polling["interval_seconds"].as_integer(), Some(45));
        assert_eq!(polling["custom_polling_key"].as_bool(), Some(true));
        assert_eq!(
            notifier["endpoint"].as_str(),
            Some("https://example.invalid")
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn metric_settings_save_reload_and_reject_invalid_updates_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let config = Arc::new(Mutex::new(AppConfig::default()));
        let result = super::api_post_settings(
            r#"{"interval_seconds":45,"cpu":{"warning":70,"critical":95},"error_rate":{"warning":1,"critical":2}}"#,
            &config,
            &path,
        );
        assert_eq!(result, r#"{"ok":true}"#);
        let reloaded = AppConfig::load(&path).unwrap();
        assert_eq!(reloaded.alert.cpu.warning, 70.0);
        assert_eq!(reloaded.alert.error_rate.warning, 1.0);
        assert_eq!(reloaded.alert.error_rate.critical, 2.0);
        let saved = std::fs::read_to_string(&path).unwrap();
        for invalid in [
            r#"{"interval_seconds":60,"memory":{"warning":90,"critical":80}}"#,
            r#"{"cpu":{"warning":-1,"critical":90}}"#,
            r#"{"error_rate":{"warning":1,"critical":101}}"#,
            r#"{"bandwidth":{"warning":null,"critical":90}}"#,
            r#"{"cpu":{"warning":80,"critical":90,"typo":1}}"#,
        ] {
            assert!(super::api_post_settings(invalid, &config, &path).contains("error"));
            assert_eq!(config.lock().unwrap().polling.interval_seconds, 45);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        }
        assert!(
            super::api_post_alert_thresholds(
                r#"{"memory":{"warning":75,"critical":85}}"#,
                &config,
                &path
            )
            .contains("ok")
        );
        let body: serde_json::Value =
            serde_json::from_str(&super::api_get_settings(&config)).unwrap();
        assert_eq!(body["alert"]["memory"]["critical"], 85.0);
        assert!(
            super::api_post_alert_thresholds(r#"{"error_rate_threshold":0.02}"#, &config, &path)
                .contains("ok")
        );
        assert_eq!(config.lock().unwrap().alert.error_rate.warning, 2.0);
        assert_eq!(config.lock().unwrap().alert.error_rate.critical, 4.0);
        std::fs::write(&path, "[alert]\nerror_rate_threshold = 0.01\n").unwrap();
        let migrated = AppConfig::load(&path).unwrap();
        assert_eq!(migrated.alert.error_rate.warning, 1.0);
        assert_eq!(migrated.alert.error_rate.critical, 2.0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn offline_device_forces_interface_status_down() {
        assert_eq!(effective_interface_link_status("offline", "up"), "down");
    }

    #[test]
    fn online_device_preserves_sample_interface_status() {
        assert_eq!(effective_interface_link_status("online", "up"), "up");
        assert_eq!(effective_interface_link_status("online", "down"), "down");
    }

    #[test]
    fn discovery_page_exposes_system_ceiling_without_cidr_restriction() {
        let repo = Arc::new(Mutex::new(
            Repository::new(Connection::open_in_memory().expect("in-memory db should open"))
                .unwrap(),
        ));

        let html = page_discovery(&repo, WebLimits::unrestricted(), None);

        assert!(
            html.contains("window.TRACEPULSE_DISCOVERY_LIMITS = {maxCidrs:null,nodeLimit:200};")
        );
        assert!(html.contains("/static/js/discovery.js"));
        assert!(html.contains("/static/js/topology.js"));
        assert!(html.contains("id='seed-ip'"));
        assert!(html.contains(
            "body main .discovery-workflow { background:var(--tp-surface); border-color:var(--tp-border); }"
        ));
    }

    #[test]
    fn discovery_page_exposes_default_limits_to_browser_js() {
        let repo = Arc::new(Mutex::new(
            Repository::new(Connection::open_in_memory().expect("in-memory db should open"))
                .unwrap(),
        ));

        let html = page_discovery(&repo, WebLimits::community(), None);

        assert!(html.contains("window.TRACEPULSE_DISCOVERY_LIMITS = {maxCidrs:1,nodeLimit:200};"));
    }

    #[test]
    fn registration_enforces_200_nodes_and_retains_stricter_license_limits() {
        use crate::device::DeviceConfig;
        let repository = Repository::new(
            crate::db::sqlite::initialize_database(std::path::Path::new(":memory:")).unwrap(),
        )
        .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let register = |start: usize, end: usize, limits: WebLimits| -> serde_json::Value {
            let body = serde_json::to_string(
                &(start..=end)
                    .map(|index| {
                        serde_json::json!({
                            "ip": format!("192.0.2.{index}"), "community": "test"
                        })
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            serde_json::from_str(&super::api_register(&body, &repo, limits)).unwrap()
        };
        let licensed = WebLimits {
            max_devices: Some(26),
            max_discovery_cidrs: None,
        };
        assert_eq!(
            register(1, 26, licensed)["registered"]
                .as_array()
                .unwrap()
                .len(),
            26
        );
        let rejected = register(27, 27, licensed);
        assert!(rejected["errors"][0].as_str().unwrap().contains("26 nodes"));
        assert!(rejected["registered"].as_array().unwrap().is_empty());
        assert_eq!(
            register(27, 200, WebLimits::community())["registered"]
                .as_array()
                .unwrap()
                .len(),
            174
        );
        for limits in [
            WebLimits::community(),
            WebLimits::unrestricted(),
            WebLimits {
                max_devices: Some(500),
                max_discovery_cidrs: None,
            },
        ] {
            let result = register(201, 201, limits);
            assert!(result["errors"][0].as_str().unwrap().contains("200 nodes"));
            assert!(result["registered"].as_array().unwrap().is_empty());
        }
        assert_eq!(
            register(1, 1, WebLimits::community())["skipped"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        repo.lock()
            .unwrap()
            .remove_device_by_ip("192.0.2.1")
            .unwrap();
        let result = register(201, 202, WebLimits::community());
        assert_eq!(result["registered"].as_array().unwrap().len(), 1);
        assert_eq!(result["errors"].as_array().unwrap().len(), 1);
        assert_eq!(repo.lock().unwrap().list_devices().unwrap().len(), 200);
        // Existing devices remain updatable at the ceiling.
        repo.lock()
            .unwrap()
            .save_device_config(&DeviceConfig::new("192.0.2.2", "replacement"))
            .unwrap();
        assert_eq!(
            WebLimits {
                max_devices: Some(0),
                max_discovery_cidrs: None
            }
            .effective_max_devices(),
            0
        );
        let html = page_discovery(&repo, licensed, None);
        assert!(html.contains("nodeLimit:26"));
        let mut report = topology_report_with(30);
        report.apply_node_limit(licensed);
        assert_eq!(report.nodes.len(), 26);
        assert_eq!(report.hidden_nodes, 4);
    }

    fn topology_report_with(node_count: usize) -> WebTopologyReport {
        let mut edges = Vec::new();
        for index in 1..node_count {
            edges.push(WebTopologyEdge {
                id: format!("e{index}"),
                protocol: "LLDP".to_string(),
                source: "10.0.0.1".to_string(),
                target: format!("10.0.0.{}", index + 1),
                local_ip: "10.0.0.1".to_string(),
                local_if_index: Some(index as i64),
                local_port: Some(format!("Gi1/0/{index}")),
                remote_ip: Some(format!("10.0.0.{}", index + 1)),
                remote_hostname: Some(format!("sw-{index}")),
                remote_port: Some("Gi1/0/23".to_string()),
                health_status: None,
            });
        }

        let mut report = WebTopologyReport {
            seed_ip: "10.0.0.1".to_string(),
            nodes: Vec::new(),
            edges,
            warnings: Vec::new(),
            total_nodes: 0,
            hidden_nodes: 0,
            node_limit: None,
        };
        report.rebuild_nodes(&BTreeMap::new());
        report
    }

    #[test]
    fn monitoring_history_filters_time_ranges_and_bounds_each_series() {
        let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
        connection.execute("INSERT INTO devices(id,name,ip,community,device_type,status) VALUES(1,'history','192.0.2.244','','switch','online'),(2,'other','192.0.2.243','','switch','online')", []).unwrap();
        let start = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z").unwrap();
        for index in -1..=1500 {
            let sampled_at = (start + chrono::Duration::seconds(index)).to_rfc3339();
            for if_index in [1, 2] {
                connection.execute("INSERT INTO interface_samples(device_id,if_index,if_name,link_status,bandwidth_utilization,sampled_at) VALUES(1,?1,'Gi0/1','up',77.29,?2)", rusqlite::params![if_index, sampled_at]).unwrap();
            }
            connection.execute("INSERT INTO device_metrics(device_id,cpu_usage,memory_usage,memory_used_bytes,sampled_at) VALUES(1,0,60,1024,?1)", [&sampled_at]).unwrap();
        }
        connection.execute("INSERT INTO device_metrics(device_id,cpu_usage,memory_usage,sampled_at) VALUES(2,99,99,'2026-01-02T00:00:00Z')", []).unwrap();
        let repository = Arc::new(Mutex::new(Repository::new(connection).unwrap()));
        let (status, body) = super::api_device_history(
            "192.0.2.244",
            "/api/device/192.0.2.244/history?range=custom&start=2026-01-02T00:00:00Z&end=2026-01-02T00:24:59Z",
            &repository,
        );
        assert_eq!(status, "200 OK", "{body}");
        let history: serde_json::Value = serde_json::from_str(&body).unwrap();
        let metrics = history["metrics"].as_array().unwrap();
        assert!(metrics.len() <= 600 && metrics.len() > 2);
        assert_eq!(metrics.first().unwrap()["t"], "2026-01-02T00:00:00+00:00");
        assert_eq!(metrics.last().unwrap()["t"], "2026-01-02T00:24:59+00:00");
        assert!(
            metrics
                .iter()
                .all(|point| point["cpu"] == 0 && point["memory"] == 60)
        );
        let interfaces = history["if_series"].as_array().unwrap();
        assert_eq!(interfaces.len(), 2);
        for interface in interfaces {
            let points = interface["points"].as_array().unwrap();
            assert!(points.len() <= 600 && points.len() > 2);
            assert_eq!(points.first().unwrap()["t"], metrics.first().unwrap()["t"]);
            assert_eq!(points.last().unwrap()["t"], metrics.last().unwrap()["t"]);
            assert_eq!(points[0]["bw"], 77.29);
        }
        for range in ["1h", "6h", "24h", "7d"] {
            assert_eq!(
                super::api_device_history(
                    "192.0.2.244",
                    &format!("/history?range={range}"),
                    &repository
                )
                .0,
                "200 OK"
            );
        }
        for query in [
            "range=invalid",
            "range=custom",
            "range=custom&start=bad&end=bad",
            "range=custom&start=2026-01-02T00:00:00Z&end=2026-01-01T00:00:00Z",
            "range=custom&start=2026-01-01T00:00:00Z&end=2026-03-01T00:00:00Z",
        ] {
            assert_eq!(
                super::api_device_history("192.0.2.244", &format!("/history?{query}"), &repository)
                    .0,
                "400 Bad Request"
            );
        }
        assert_eq!(
            super::api_device_history("192.0.2.242", "/history?range=1h", &repository).0,
            "404 Not Found"
        );
    }

    #[test]
    fn topology_hostname_enrichment_requires_a_unique_registered_device() {
        let cases: &[(&str, &str, &[&str], Option<usize>)] = &[
            ("switch01", "", &["switch01"], Some(0)),
            ("SWITCH01", "", &["switch01"], Some(0)),
            ("switch01.domain.com", "", &["switch01"], Some(0)),
            ("switch01", "", &["SWITCH01.domain.com"], Some(0)),
            (
                " switch01.domain.com. ",
                "",
                &["switch01.domain.com"],
                Some(0),
            ),
            ("switch01", "", &["switch01", "SWITCH01"], None),
            ("switch01", "", &["switch01.a.com", "switch01.b.com"], None),
            (
                "switch01.c.com",
                "",
                &["switch01.a.com", "switch01.b.com"],
                None,
            ),
            (
                "switch01.a.com",
                "",
                &["switch01.a.com", "switch01.b.com"],
                Some(0),
            ),
            (
                "switch01.a.com",
                "",
                &["switch01.a.com", "SWITCH01.A.COM"],
                None,
            ),
            ("missing", "", &["switch01"], None),
            ("", "", &[""], None),
            (".domain.com", "", &[".other.com"], None),
            ("display-only", "", &["switch01"], None),
            ("switch01", "192.0.2.99", &["switch01"], None),
            ("switch01", "192.0.2.2", &["switch01", "other"], Some(1)),
        ];
        for &(hostname, existing_ip, names, expected_index) in cases {
            let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
            let repository = Repository::new(connection).unwrap();
            for (index, name) in names.iter().enumerate() {
                repository
                    .save_device(&Device {
                        id: None,
                        name: (*name).to_string(),
                        display_name: Some("display-only".to_string()),
                        tags: Vec::new(),
                        ip: format!("192.0.2.{}", index + 1),
                        community: String::new(),
                        device_type: "switch".to_string(),
                        status: "online".to_string(),
                        last_seen_at: None,
                        created_at: None,
                        updated_at: None,
                    })
                    .unwrap();
            }
            let repository = Arc::new(Mutex::new(repository));
            let mut report = topology_report_with(2);
            report.edges[0].target = format!("name:{hostname}");
            report.edges[0].remote_hostname = Some(hostname.to_string());
            report.edges[0].remote_ip = (!existing_ip.is_empty()).then(|| existing_ip.to_string());
            report.rebuild_nodes(&BTreeMap::new());
            let edges = report.edges.clone();
            let node_id = report.nodes[1].id.clone();

            super::enrich_topology_nodes(&mut report, &repository);

            let expected_ip = expected_index
                .map(|index| format!("192.0.2.{}", index + 1))
                .unwrap_or_else(|| existing_ip.to_string());
            assert_eq!(
                report.nodes[1].ip, expected_ip,
                "hostname: {hostname}, names: {names:?}"
            );
            assert_eq!(report.nodes[1].id, node_id);
            assert_eq!(report.edges, edges);
            assert_eq!(
                report.nodes[1].status,
                if expected_index.is_some() {
                    "online"
                } else {
                    "unknown"
                }
            );
            let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
            assert_eq!(json["nodes"][1]["ip"], expected_ip);
        }
    }

    #[test]
    fn duplicate_lldp_and_cdp_edges_to_same_neighbor_are_merged() {
        let lldp = WebTopologyEdge {
            id: "e0".to_string(),
            protocol: "LLDP".to_string(),
            source: "10.0.0.1".to_string(),
            target: "10.0.0.2".to_string(),
            local_ip: "10.0.0.1".to_string(),
            local_if_index: Some(2),
            local_port: None,
            remote_ip: Some("10.0.0.2".to_string()),
            remote_hostname: Some("core-sw-02".to_string()),
            remote_port: Some("Gi1/0/23".to_string()),
            health_status: None,
        };
        let cdp = WebTopologyEdge {
            id: "e1".to_string(),
            protocol: "CDP".to_string(),
            source: "10.0.0.1".to_string(),
            target: "10.0.0.2".to_string(),
            local_ip: "10.0.0.1".to_string(),
            local_if_index: Some(3),
            local_port: Some("Gi1/0/2".to_string()),
            remote_ip: Some("10.0.0.2".to_string()),
            remote_hostname: Some("core-sw-02".to_string()),
            remote_port: Some("Gi1/0/23".to_string()),
            health_status: None,
        };

        let merged = merge_duplicate_edges(vec![lldp, cdp]);

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].protocol, "LLDP+CDP");
        assert_eq!(merged[0].local_if_index, Some(2));
        assert_eq!(merged[0].local_port, Some("Gi1/0/2".to_string()));
    }

    #[test]
    fn edges_with_distinct_remote_ports_are_kept_separate() {
        let a = WebTopologyEdge {
            id: "e0".to_string(),
            protocol: "LLDP".to_string(),
            source: "10.0.0.1".to_string(),
            target: "10.0.0.2".to_string(),
            local_ip: "10.0.0.1".to_string(),
            local_if_index: Some(2),
            local_port: Some("Gi1/0/2".to_string()),
            remote_ip: Some("10.0.0.2".to_string()),
            remote_hostname: Some("core-sw-02".to_string()),
            remote_port: Some("Gi1/0/23".to_string()),
            health_status: None,
        };
        let b = WebTopologyEdge {
            id: "e1".to_string(),
            protocol: "LLDP".to_string(),
            source: "10.0.0.1".to_string(),
            target: "10.0.0.2".to_string(),
            local_ip: "10.0.0.1".to_string(),
            local_if_index: Some(3),
            local_port: Some("Gi1/0/3".to_string()),
            remote_ip: Some("10.0.0.2".to_string()),
            remote_hostname: Some("core-sw-02".to_string()),
            remote_port: Some("Gi1/0/24".to_string()),
            health_status: None,
        };

        let merged = merge_duplicate_edges(vec![a, b]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn cdp_local_if_index_uses_ifindex_not_device_index() {
        let varbind = crate::snmp::SnmpVarBind {
            oid: [super::topology::CDP_CACHE_DEVICE_ID.as_slice(), &[23, 1]].concat(),
            value: crate::snmp::SnmpValue::OctetString(b"core-sw-02".to_vec()),
        };

        let edges = parse_cdp_edges("10.0.0.1", &[varbind], &[]);

        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].local_if_index, Some(23));
    }

    fn topology_varbind(
        column: &[u32],
        index: &[u32],
        value: crate::snmp::SnmpValue,
    ) -> crate::snmp::SnmpVarBind {
        crate::snmp::SnmpVarBind {
            oid: [column, index].concat(),
            value,
        }
    }

    #[test]
    fn topology_discovery_collects_lldp_and_cdp_with_getbulk() {
        use super::topology::*;
        use crate::snmp::client::template_collection_tests::{TemplateAgent, tlv};

        let mut rows: Vec<(String, Vec<u8>)> = Vec::new();
        let mut add = |column: &[u32], index: &[u32], value: Vec<u8>| {
            let oid = [column, index]
                .concat()
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
            rows.push((oid, value));
        };
        add(&IF_NAME, &[101], tlv(4, b"Gi1/0/1"));
        add(&IF_ALIAS, &[101], tlv(4, b"uplink"));
        add(&LLDP_LOC_PORT_SUBTYPE, &[7], tlv(2, &[1]));
        add(&LLDP_LOC_PORT_ID, &[7], tlv(4, b"uplink"));
        for index in 1..=19 {
            let key = [0, 7, index];
            add(
                &LLDP_REM_SYS_NAME,
                &key,
                tlv(4, format!("lldp-{index}").as_bytes()),
            );
            add(&LLDP_REM_PORT_ID, &key, tlv(4, b"remote"));
            add(
                &LLDP_REM_MAN_ADDR,
                &[0, 7, index, 1, 4, 192, 0, 2, index],
                tlv(2, &[1]),
            );
        }
        add(&CDP_CACHE_DEVICE_ID, &[101, 1], tlv(4, b"cdp-peer"));
        add(&CDP_CACHE_DEVICE_PORT, &[101, 1], tlv(4, b"cdp-port"));
        add(&CDP_CACHE_ADDRESS, &[101, 1], tlv(4, &[192, 0, 2, 20]));
        let agent = TemplateAgent::new(
            rows.iter()
                .map(|(oid, value)| (oid.as_str(), value.clone()))
                .collect(),
        );
        let client = crate::snmp::SnmpClient::new("public").with_destination_port(agent.port);
        let report = super::discover_topology_with_client("127.0.0.1", "public", &client).unwrap();

        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.nodes.len(), 21);
        assert_eq!(report.edges.len(), 20);
        for index in 1..=19 {
            let edge = report
                .edges
                .iter()
                .find(|edge| edge.remote_ip.as_deref() == Some(&format!("192.0.2.{index}")))
                .unwrap();
            assert_eq!(edge.protocol, "LLDP");
            assert_eq!(edge.local_if_index, Some(101));
            assert_eq!(edge.local_port.as_deref(), Some("Gi1/0/1"));
            assert_eq!(
                edge.remote_hostname.as_deref(),
                Some(format!("lldp-{index}").as_str())
            );
        }
        let cdp = report
            .edges
            .iter()
            .find(|edge| edge.protocol == "CDP")
            .unwrap();
        assert_eq!(cdp.remote_ip.as_deref(), Some("192.0.2.20"));
        assert_eq!(cdp.remote_hostname.as_deref(), Some("cdp-peer"));
        assert_eq!(cdp.local_port.as_deref(), Some("Gi1/0/1"));
        let requests = agent.request_pdus.lock().unwrap();
        assert!(requests.iter().all(|(pdu, _, _)| *pdu == 0xa5));
        for oid in [
            IF_NAME.as_slice(),
            IF_DESCR.as_slice(),
            IF_ALIAS.as_slice(),
            IF_PHYS_ADDRESS.as_slice(),
            LLDP_LOC_PORT_TABLE.as_slice(),
            LLDP_REM_TABLE.as_slice(),
            LLDP_REM_MAN_ADDR.as_slice(),
            CDP_CACHE_TABLE.as_slice(),
        ] {
            assert!(
                requests.iter().any(|(_, requested, _)| requested == oid),
                "missing walk {oid:?}"
            );
        }
    }

    #[test]
    fn topology_discovery_warns_on_failed_and_unsupported_walks() {
        use crate::snmp::client::template_collection_tests::{TemplateAgent, tlv};

        for (agent, status) in [
            (TemplateAgent::with_bulk_error(vec![], 5), "Failed"),
            (
                TemplateAgent::new(vec![("2.0.1", tlv(0x80, &[]))]),
                "Unsupported",
            ),
        ] {
            let client = crate::snmp::SnmpClient::new("public").with_destination_port(agent.port);
            let report =
                super::discover_topology_with_client("127.0.0.1", "public", &client).unwrap();
            assert_eq!(report.warnings.len(), 8);
            assert!(
                report
                    .warnings
                    .iter()
                    .all(|warning| warning.contains(status)),
                "expected all warnings to contain {status}, got {:?}",
                report.warnings
            );
            assert!(report.edges.is_empty());
        }
    }

    #[test]
    fn web_topology_lldp_resolves_local_port_and_joins_full_remote_index() {
        use super::topology::*;
        use crate::snmp::SnmpValue::{Integer, OctetString};
        let mut rows = Vec::new();
        let mut addresses = Vec::new();
        // Both remIndex and timeMark must participate in management-address joins.
        for (key, hostname, address) in [
            ([0, 7, 1], b"peer-a".as_slice(), [10, 0, 0, 2]),
            ([0, 7, 2], b"peer-b".as_slice(), [10, 0, 0, 3]),
            ([9, 7, 1], b"peer-c".as_slice(), [10, 0, 0, 4]),
        ] {
            rows.push(topology_varbind(
                &LLDP_REM_SYS_NAME,
                &key,
                OctetString(hostname.to_vec()),
            ));
            rows.push(topology_varbind(
                &LLDP_REM_PORT_ID,
                &key,
                OctetString(b"Gi1/0/23".to_vec()),
            ));
            let index = [key.as_slice(), &[1, 4], &address].concat();
            // Real LLDP management table values are interface identifiers, not IP octets.
            addresses.push(topology_varbind(&LLDP_REM_MAN_ADDR, &index, Integer(42)));
        }
        let local_ports = [
            topology_varbind(&LLDP_LOC_PORT_SUBTYPE, &[7], Integer(5)),
            topology_varbind(&LLDP_LOC_PORT_ID, &[7], OctetString(b"Gi1/0/1".to_vec())),
        ];
        let interfaces = [
            topology_varbind(&IF_NAME, &[101], OctetString(b"Gi1/0/1".to_vec())),
            topology_varbind(&IF_NAME, &[7], OctetString(b"wrong-port".to_vec())),
        ];
        let edges =
            super::parse_lldp_edges("10.0.0.1", &rows, &addresses, &local_ports, &interfaces);

        assert_eq!(edges.len(), 3);
        for (edge, (hostname, ip)) in edges.iter().zip([
            ("peer-a", "10.0.0.2"),
            ("peer-b", "10.0.0.3"),
            ("peer-c", "10.0.0.4"),
        ]) {
            assert_eq!(edge.protocol, "LLDP");
            assert_eq!(edge.local_if_index, Some(101));
            assert_eq!(edge.local_port.as_deref(), Some("Gi1/0/1"));
            assert_eq!(edge.remote_hostname.as_deref(), Some(hostname));
            assert_eq!(edge.remote_ip.as_deref(), Some(ip));
            assert_eq!(edge.label(), "Gi1/0/1 \u{2194} Gi1/0/23");
        }
    }

    #[test]
    fn web_topology_lldp_uses_if_mib_identity_and_leaves_unresolved_ports_unknown() {
        use super::topology::*;
        use crate::snmp::SnmpValue::{Integer, OctetString};
        let rows = [topology_varbind(
            &LLDP_REM_SYS_NAME,
            &[0, 7, 1],
            OctetString(b"peer".to_vec()),
        )];
        let name = topology_varbind(&IF_NAME, &[101], OctetString(b"Gi1/0/1".to_vec()));
        for (subtype, local_column, interface_column, identity) in [
            (
                5,
                LLDP_LOC_PORT_ID.as_slice(),
                IF_NAME.as_slice(),
                b"Gi1/0/1".as_slice(),
            ),
            (
                1,
                LLDP_LOC_PORT_ID.as_slice(),
                IF_ALIAS.as_slice(),
                b"uplink".as_slice(),
            ),
            (
                3,
                LLDP_LOC_PORT_ID.as_slice(),
                IF_PHYS_ADDRESS.as_slice(),
                &[0, 1, 2, 3, 4, 5],
            ),
            (
                7,
                LLDP_LOC_PORT_DESC.as_slice(),
                IF_DESCR.as_slice(),
                b"Ethernet 1".as_slice(),
            ),
        ] {
            let local = [
                topology_varbind(&LLDP_LOC_PORT_SUBTYPE, &[7], Integer(subtype)),
                topology_varbind(local_column, &[7], OctetString(identity.to_vec())),
            ];
            let interfaces = [
                name.clone(),
                topology_varbind(interface_column, &[101], OctetString(identity.to_vec())),
            ];
            let edges = super::parse_lldp_edges("10.0.0.1", &rows, &[], &local, &interfaces);
            assert_eq!(edges[0].local_if_index, Some(101));
        }
        let same_number = [topology_varbind(
            &IF_NAME,
            &[7],
            OctetString(b"Gi1/0/1".to_vec()),
        )];
        let unresolved = super::parse_lldp_edges("10.0.0.1", &rows, &[], &[], &same_number);
        assert_eq!(unresolved[0].local_if_index, None);
        assert_eq!(unresolved[0].local_port, None);
        assert!(unresolved[0].to_json().contains("\"local_if_index\":null"));

        let local = [
            topology_varbind(&LLDP_LOC_PORT_SUBTYPE, &[7], Integer(5)),
            topology_varbind(&LLDP_LOC_PORT_ID, &[7], OctetString(b"Gi1/0/1".to_vec())),
        ];
        let ambiguous = super::parse_lldp_edges(
            "10.0.0.1",
            &rows,
            &[],
            &local,
            &[name, same_number[0].clone()],
        );
        assert_eq!(ambiguous[0].local_if_index, None);
    }

    #[test]
    fn web_topology_cdp_joins_device_rows_without_conflating_neighbors() {
        use super::topology::*;
        use crate::snmp::SnmpValue::OctetString;
        let mut rows = Vec::new();
        for (index, hostname, port, ip) in [
            (
                1,
                b"peer-a".as_slice(),
                b"Gi1/0/23".as_slice(),
                [10, 0, 0, 2],
            ),
            (
                2,
                b"peer-b".as_slice(),
                b"Gi1/0/24".as_slice(),
                [10, 0, 0, 3],
            ),
        ] {
            for (column, bytes) in [
                (CDP_CACHE_DEVICE_ID.as_slice(), hostname),
                (CDP_CACHE_DEVICE_PORT.as_slice(), port),
                (CDP_CACHE_ADDRESS.as_slice(), ip.as_slice()),
            ] {
                rows.push(topology_varbind(
                    column,
                    &[23, index],
                    OctetString(bytes.to_vec()),
                ));
            }
        }
        let interfaces = [topology_varbind(
            &IF_NAME,
            &[23],
            OctetString(b"Gi1/0/1".to_vec()),
        )];
        let edges = parse_cdp_edges("10.0.0.1", &rows, &interfaces);
        assert_eq!(edges.len(), 2);
        for edge in &edges {
            assert_eq!(edge.protocol, "CDP");
            assert_eq!(edge.local_if_index, Some(23));
            assert_eq!(edge.local_port.as_deref(), Some("Gi1/0/1"));
        }
        assert_eq!(edges[0].remote_hostname.as_deref(), Some("peer-a"));
        assert_eq!(edges[0].remote_port.as_deref(), Some("Gi1/0/23"));
        assert_eq!(edges[0].remote_ip.as_deref(), Some("10.0.0.2"));
        assert_eq!(edges[1].remote_hostname.as_deref(), Some("peer-b"));
        assert_eq!(edges[1].remote_port.as_deref(), Some("Gi1/0/24"));
        assert_eq!(edges[1].remote_ip.as_deref(), Some("10.0.0.3"));
    }

    #[test]
    fn topology_is_truncated_to_configured_node_limit() {
        let mut report = topology_report_with(MAX_MONITORED_NODES + 1);
        report.apply_node_limit(WebLimits::community());

        assert_eq!(report.nodes.len(), MAX_MONITORED_NODES);
        assert_eq!(report.hidden_nodes, 1);
        assert!(
            report
                .edges
                .iter()
                .all(|edge| report.nodes.iter().any(|node| node.id == edge.target))
        );
    }

    #[test]
    fn unrestricted_topology_retains_nodes_below_system_ceiling() {
        let mut report = topology_report_with(30);
        report.apply_node_limit(WebLimits::unrestricted());

        assert_eq!(report.nodes.len(), 30);
        assert_eq!(report.hidden_nodes, 0);
        assert!(report.to_json().contains(r#""node_limit":200"#));
        let mut oversized = topology_report_with(MAX_MONITORED_NODES + 1);
        oversized.apply_node_limit(WebLimits::unrestricted());
        assert_eq!(oversized.nodes.len(), MAX_MONITORED_NODES);
        assert_eq!(oversized.hidden_nodes, 1);
    }

    #[test]
    fn topology_json_exposes_graph_schema() {
        let mut report = topology_report_with(3);
        report.apply_node_limit(WebLimits::community());
        let json = report.to_json();

        assert!(json.contains(r#""nodes":[{"id":"10.0.0.1""#));
        assert!(json.contains(r#""kind":"switch""#));
        assert!(json.contains(r#""source":"10.0.0.1","target":"10.0.0.2""#));
        assert!(json.contains("\"label\":\"Gi1/0/1 \u{2194} Gi1/0/23\""));
        assert!(json.contains(r#""hidden_nodes":0"#));
    }

    #[test]
    fn l1_physical_error_is_flagged_warning_below_threshold() {
        let delta = InterfacePortDelta {
            in_errors_delta: 5,
            ..Default::default()
        };
        let (status, alerts) = evaluate_port_health(&delta);
        assert_eq!(status, "Warning");
        assert_eq!(
            alerts,
            vec!["L1 Physical Error (CRC/Frame Error)".to_string()]
        );
    }

    #[test]
    fn l1_physical_error_escalates_to_critical_above_threshold() {
        let delta = InterfacePortDelta {
            in_errors_delta: 50,
            ..Default::default()
        };
        let (status, _) = evaluate_port_health(&delta);
        assert_eq!(status, "Critical");
    }

    #[test]
    fn late_collisions_are_flagged_as_duplex_mismatch() {
        let delta = InterfacePortDelta {
            late_collisions_delta: 1,
            ..Default::default()
        };
        let (status, alerts) = evaluate_port_health(&delta);
        assert_eq!(status, "Warning");
        assert_eq!(alerts, vec!["Duplex Mismatch / Late Collision".to_string()]);
    }

    #[test]
    fn discards_are_flagged_as_congestion() {
        let delta = InterfacePortDelta {
            out_discards_delta: 10,
            ..Default::default()
        };
        let (status, alerts) = evaluate_port_health(&delta);
        assert_eq!(status, "Warning");
        assert_eq!(
            alerts,
            vec!["Buffer Overflow / Congestion (Packet Discards)".to_string()]
        );
    }

    #[test]
    fn healthy_port_has_no_alerts() {
        let (status, alerts) = evaluate_port_health(&InterfacePortDelta::default());
        assert_eq!(status, "Healthy");
        assert!(alerts.is_empty());
    }

    #[test]
    fn edge_inherits_local_port_health_from_source_node() {
        let mut report = topology_report_with(2);
        let unhealthy_iface = WebTopologyInterface {
            if_index: Some(1),
            if_name: "Gi1/0/1".to_string(),
            link_status: "up".to_string(),
            metrics: InterfacePortDelta {
                in_errors_delta: 5,
                ..Default::default()
            },
            health_status: "Warning".to_string(),
            alerts: vec!["L1 Physical Error (CRC/Frame Error)".to_string()],
        };
        report.nodes[0].interfaces = vec![unhealthy_iface];

        annotate_edge_health(&mut report);

        assert_eq!(report.edges[0].health_status, Some("Warning".to_string()));
    }

    #[test]
    fn diagnostic_status_prioritizes_down_over_counters() {
        assert_eq!(classify_interface_diagnostic("down", 5, 0, 0, 0, 5), "down");
    }

    #[test]
    fn diagnostic_status_prioritizes_duplex_mismatch_over_l1_error() {
        assert_eq!(
            classify_interface_diagnostic("up", 5, 0, 0, 0, 1),
            "duplex_mismatch"
        );
    }

    #[test]
    fn diagnostic_status_flags_l1_error_over_congestion() {
        assert_eq!(
            classify_interface_diagnostic("up", 1, 0, 3, 0, 0),
            "l1_error"
        );
    }

    #[test]
    fn diagnostic_status_flags_congestion_when_only_discards_present() {
        assert_eq!(
            classify_interface_diagnostic("up", 0, 0, 0, 4, 0),
            "congestion"
        );
    }

    #[test]
    fn diagnostic_status_is_healthy_when_no_deltas() {
        assert_eq!(
            classify_interface_diagnostic("up", 0, 0, 0, 0, 0),
            "healthy"
        );
    }

    #[test]
    fn alert_history_api_filters_paginates_acknowledges_and_clears() {
        use crate::db::models::AlertEvent;

        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let device_id = repository
            .save_device_config(&DeviceConfig::new("192.0.2.91", "fixture"))
            .unwrap();
        let save_alert = |severity: &str, details: &str| {
            repository
                .save_alert(&AlertEvent {
                    id: None,
                    device_id,
                    alert_type: format!("{severity}_event"),
                    severity: severity.to_string(),
                    details: details.to_string(),
                    created_at: None,
                })
                .unwrap()
        };
        let critical_id = save_alert("critical", "router link down");
        let warning_id = save_alert("warning", "router CPU high");
        let info_id = save_alert("info", "router memory normal");
        repository
            .acknowledge_alert(warning_id, "2026-11-21 00:00:00")
            .unwrap();
        let repo = Arc::new(Mutex::new(repository));

        let (status, body) = api_alert_history("limit=1&offset=0&status=all", &repo);
        assert_eq!(status, "200 OK");
        let page: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(page["total"], 3);
        assert_eq!(page["unacknowledged_count"], 2);
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        let (status, next_body) = api_alert_history("limit=1&offset=1&status=all", &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&next_body).unwrap()["total"],
            3
        );

        let (status, filtered_body) = api_alert_history(
            "limit=20&offset=0&severity=critical&status=unacknowledged&q=router&days=30",
            &repo,
        );
        assert_eq!(status, "200 OK");
        let filtered: serde_json::Value = serde_json::from_str(&filtered_body).unwrap();
        assert_eq!(filtered["total"], 1);
        assert_eq!(filtered["items"][0]["id"], critical_id);

        let (status, first_ack) = api_acknowledge_alert(&critical_id.to_string(), &repo);
        assert_eq!(status, "200 OK");
        let first_ack: serde_json::Value = serde_json::from_str(&first_ack).unwrap();
        let (status, repeated_ack) = api_acknowledge_alert(&critical_id.to_string(), &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&repeated_ack).unwrap()["acknowledged_at"],
            first_ack["acknowledged_at"]
        );

        let (status, bulk_ack) =
            api_acknowledge_all_alerts(r#"{"severity":"info","q":"router","days":30}"#, &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&bulk_ack).unwrap()["updated"],
            1
        );
        assert!(info_id > 0);
        assert_eq!(
            api_alert_history("status=unacknowledged", &repo).0,
            "200 OK"
        );
        let unacknowledged: serde_json::Value =
            serde_json::from_str(&api_alert_history("status=unacknowledged", &repo).1).unwrap();
        assert_eq!(unacknowledged["total"], 0);

        let (status, cleared_acknowledged) =
            api_clear_alert_history(r#"{"mode":"acknowledged"}"#, &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&cleared_acknowledged).unwrap()["deleted"],
            3
        );
        repo.lock()
            .unwrap()
            .save_alert(&AlertEvent {
                id: None,
                device_id,
                alert_type: "warning_event".into(),
                severity: "warning".into(),
                details: "new router event".into(),
                created_at: None,
            })
            .unwrap();
        let (status, cleared_all) = api_clear_alert_history(r#"{"mode":"all"}"#, &repo);
        assert_eq!(status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&cleared_all).unwrap()["deleted"],
            1
        );
        assert_eq!(api_alert_history("limit=0", &repo).0, "400 Bad Request");
        assert_eq!(
            api_clear_alert_history(r#"{"mode":"invalid"}"#, &repo).0,
            "400 Bad Request"
        );
    }

    #[test]
    fn alert_history_page_includes_shared_navigation_and_compiled_script() {
        let page = page_alerts(None);
        assert!(page.contains("href='/alerts' data-i18n='nav_alerts'"));
        assert!(page.contains("id='alerts-page'"));
        assert!(page.contains("/static/js/alerts.js"));
    }

    #[test]
    fn html_escaping_and_device_detail_block_reflected_xss() {
        use super::*;
        assert_eq!(escape_html("a'\"<>&"), "a&#39;&quot;&lt;&gt;&amp;");
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let repo = Arc::new(Mutex::new(repository));
        let payload = "</title><script>alert(1)</script>'";
        let page = page_device_detail(payload, &repo, None);
        assert!(!page.contains("<script>alert(1)</script>"));
        assert!(page.contains("&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;&#39;"));
    }

    #[test]
    fn community_origin_and_host_guard_blocks_csrf_cswsh_and_rebinding() {
        use super::*;
        let mut ok_headers = HashMap::new();
        ok_headers.insert("host".into(), "127.0.0.1:8080".into());
        ok_headers.insert("origin".into(), "http://127.0.0.1:8080".into());
        assert!(community_request_allowed(
            &ok_headers,
            Some("127.0.0.1:8080"),
            false
        ));

        let mut evil_origin = ok_headers.clone();
        evil_origin.insert("origin".into(), "https://attacker.example".into());
        assert!(!community_request_allowed(
            &evil_origin,
            Some("127.0.0.1:8080"),
            false
        ));

        let mut cross_site = HashMap::new();
        cross_site.insert("host".into(), "127.0.0.1:8080".into());
        cross_site.insert("sec-fetch-site".into(), "cross-site".into());
        assert!(!community_request_allowed(
            &cross_site,
            Some("127.0.0.1:8080"),
            false
        ));

        let mut rebind = HashMap::new();
        rebind.insert("host".into(), "rebind.attacker.example:8080".into());
        assert!(!community_request_allowed(
            &rebind,
            Some("127.0.0.1:8080"),
            false
        ));
    }

    #[test]
    fn enterprise_extension_alert_post_bypasses_community_origin_guard() {
        use super::{
            ConnectionContext, WebExtensionProvider, WebExtensionResponse, WebServer,
            handle_connection,
        };
        use std::collections::HashMap;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::Arc;

        struct AllowAlert;
        impl WebExtensionProvider for AllowAlert {
            fn handle_request(
                &self,
                method: &str,
                path: &str,
                _: &str,
                _: &str,
            ) -> Option<WebExtensionResponse> {
                (method == "POST" && path == "/api/alerts/ack-all").then(|| WebExtensionResponse {
                    status: "200 OK".into(),
                    content_type: "application/json".into(),
                    body: r#"{"ok":true}"#.into(),
                    no_cache: true,
                })
            }
            fn authorize_request(
                &self,
                _: &str,
                _: &str,
                _: &HashMap<String, String>,
                _: &str,
            ) -> Result<(), WebExtensionResponse> {
                Ok(())
            }
        }

        let connection = initialize_database(std::path::Path::new(":memory:")).unwrap();
        let server = WebServer::with_limits(
            "127.0.0.1",
            0,
            AppConfig::default(),
            Repository::new(connection).unwrap(),
            WebLimits::unrestricted(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(
                stream,
                ConnectionContext {
                    repo: Arc::clone(&server.repository),
                    jobs: Arc::clone(&server.jobs),
                    cfg: Arc::clone(&server.config),
                    cfg_path: server.config_path.clone(),
                    limits: server.limits,
                    web_extension: Some(Arc::new(AllowAlert)),
                    community_notifications: None,
                    authority: Some("127.0.0.1:18080".into()),
                },
            )
            .unwrap();
        });
        let mut client = TcpStream::connect(endpoint).unwrap();
        client
            .write_all(
                b"POST /api/alerts/ack-all HTTP/1.1\r\nHost: 192.0.2.10:8443\r\nOrigin: https://192.0.2.10:8443\r\nContent-Length: 2\r\n\r\n{}",
            )
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        worker.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "got: {response}");
    }
}

/// UTC 現在時刻を ISO 8601 文字列で返す（chrono 非依存）
fn chrono_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, mo, d, h, mi, s) = epoch_to_ymd_hms(secs);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, mi, s)
}

fn epoch_to_ymd_hms(mut secs: u64) -> (u64, u64, u64, u64, u64, u64) {
    let s = secs % 60;
    secs /= 60;
    let mi = secs % 60;
    secs /= 60;
    let h = secs % 24;
    secs /= 24;
    // days since 1970-01-01
    let mut days = secs;
    let mut y = 1970u64;
    loop {
        let dy = if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) {
            366
        } else {
            365
        };
        if days < dy {
            break;
        }
        days -= dy;
        y += 1;
    }
    let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    let months = [
        31u64,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut mo = 1u64;
    for dm in &months {
        if days < *dm {
            break;
        }
        days -= dm;
        mo += 1;
    }
    (y, mo, days + 1, h, mi, s)
}
