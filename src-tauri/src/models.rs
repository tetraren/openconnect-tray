use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalConfig {
    #[serde(default)]
    pub openconnect_path: String,
    #[serde(default)]
    pub active_profile_id: Option<String>,
    #[serde(default = "default_true")]
    pub minimize_to_tray_on_close: bool,
    #[serde(default)]
    pub auto_connect_on_start: bool,
    #[serde(default)]
    pub verbose_logging: bool,
    #[serde(default = "default_true")]
    pub check_updates: bool,
    #[serde(default)]
    pub skipped_app_version: Option<String>,
    #[serde(default)]
    pub skipped_cli_version: Option<String>,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            openconnect_path: String::new(),
            active_profile_id: None,
            minimize_to_tray_on_close: true,
            auto_connect_on_start: false,
            verbose_logging: false,
            check_updates: true,
            skipped_app_version: None,
            skipped_cli_version: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoutingMode {
    Server,
    AllowedOnly,
}

impl Default for RoutingMode {
    fn default() -> Self {
        Self::AllowedOnly
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientCertMode {
    None,
    Pfx,
    Pem,
}

impl Default for ClientCertMode {
    fn default() -> Self {
        Self::Pfx
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub server_url: String,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub authgroup: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub client_cert_mode: ClientCertMode,
    #[serde(default)]
    pub pfx_path: String,
    #[serde(default = "default_true")]
    pub pfx_extract_to_temp_pem: bool,
    #[serde(default)]
    pub pem_cert_path: String,
    #[serde(default)]
    pub pem_client_ca_path: String,
    #[serde(default)]
    pub pem_key_path: String,
    #[serde(default)]
    pub ca_file_path: String,
    #[serde(default = "default_true")]
    pub no_system_trust: bool,
    #[serde(default)]
    pub server_cert_pin: String,
    #[serde(default)]
    pub routing_mode: RoutingMode,
    #[serde(default = "default_true")]
    pub enforce_server_policy: bool,
    #[serde(default = "default_true")]
    pub split_dns: bool,
    #[serde(default)]
    pub preferred_mfa_choice: String,
    #[serde(default)]
    pub extra_args: String,
}

fn default_true() -> bool {
    true
}

fn default_protocol() -> String {
    "anyconnect".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSecretStatus {
    pub has_vpn_password: bool,
    pub has_key_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSummary {
    pub profile: Profile,
    pub secrets: ProfileSecretStatus,
    pub cert_status: CertValidationSummary,
    pub routes_count: usize,
    pub dns_domains_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertValidationSummary {
    pub ok: bool,
    pub status_text: String,
    pub warnings: Vec<String>,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertDisplayInfo {
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    pub is_ca: bool,
    pub is_self_signed: bool,
    pub sha256_fingerprint: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedCertChain {
    pub final_url: String,
    pub redirect_chain: Vec<String>,
    pub saved_ca_path: String,
    pub root_ca_found: bool,
    pub leaf_pin_sha256: String,
    pub certs: Vec<CertDisplayInfo>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    WaitingMfa,
    Connected,
    Disconnecting,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSnapshot {
    pub status: ConnectionStatus,
    pub profile_id: Option<String>,
    pub vpn_ip: Option<String>,
    pub connected_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub command_preview: Option<String>,
    pub status_detail: Option<String>,
    #[serde(default)]
    pub awaiting_confirmation: bool,
    #[serde(default)]
    pub attempt_id: u64,
}

impl Default for ConnectionSnapshot {
    fn default() -> Self {
        Self {
            status: ConnectionStatus::Disconnected,
            profile_id: None,
            vpn_ip: None,
            connected_at_ms: None,
            last_error: None,
            command_preview: None,
            status_detail: None,
            awaiting_confirmation: false,
            attempt_id: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MfaChoice {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MfaPromptEvent {
    pub prompt_id: String,
    pub prompt_label: String,
    pub context_lines: Vec<String>,
    pub choices: Vec<MfaChoice>,
    pub is_secret: bool,
    pub allow_empty_enter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEvent {
    #[serde(default)]
    pub seq: u64,
    pub timestamp: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSnapshot {
    pub last_log_seq: u64,
    pub connection: ConnectionSnapshot,
    pub pending_prompt: Option<MfaPromptEvent>,
    pub logs: Vec<LogEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenConnectCheckResult {
    pub resolved_path: String,
    pub exists: bool,
    pub version_line: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub skipped: bool,
    pub release_url: String,
    pub release_name: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliUpdateInfo {
    pub installed: bool,
    pub current_version: Option<String>,
    pub latest_id: Option<String>,
    pub latest_label: Option<String>,
    pub update_available: bool,
    pub skipped: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub app: AppUpdateInfo,
    pub cli: CliUpdateInfo,
    pub checked_at_ms: i64,
}
