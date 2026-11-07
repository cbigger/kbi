//! The KBI package manifest, `kbi-manifest.yaml` (architecture.md section 4).
//!
//! One definition shared by the registry, policy and the CLI. A manifest says
//! what a server *requests*; root's approval record says what is granted.
//! Manifests are written by untrusted package authors, so parsing is strict:
//! unknown fields are rejected and every field is validated.

mod validate;

use serde::Deserialize;
use thiserror::Error;

pub use validate::validate;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ManifestError {
    #[error("failed to parse kbi-manifest.yaml: {0}")]
    Parse(String),
    #[error("manifest: {field}: {reason}")]
    Invalid { field: String, reason: String },
}

impl ManifestError {
    pub(crate) fn invalid(field: impl Into<String>, reason: impl Into<String>) -> Self {
        ManifestError::Invalid {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

/// Parse and validate a manifest.
pub fn parse(yaml: &str) -> Result<Manifest, ManifestError> {
    let manifest: Manifest =
        serde_yaml::from_str(yaml).map_err(|e| ManifestError::Parse(e.to_string()))?;
    validate(&manifest)?;
    Ok(manifest)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    /// One line; the namespace summary shown in KBI instructions (ADR-0019).
    pub description: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,

    pub runtime: Runtime,
    pub trust: Trust,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub mcp: Mcp,

    /// Optional: for the install review and to name sampling and elicitation
    /// scope. Schemas come from the live server (ADR-0015 d1).
    #[serde(default)]
    pub tools: Vec<ToolDecl>,
    #[serde(default)]
    pub sampling: Option<Sampling>,
    #[serde(default)]
    pub elicitation: Option<Elicitation>,
    #[serde(default)]
    pub resources: Vec<ResourceDecl>,
    #[serde(default)]
    pub prompts: Vec<PromptDecl>,
    #[serde(default)]
    pub config: Vec<ConfigDecl>,
}

impl Manifest {
    /// The description as a single trimmed line.
    pub fn summary(&self) -> &str {
        self.description.trim()
    }

    /// The declared `skill://` resource, if any.
    pub fn skill_resource(&self) -> Option<&ResourceDecl> {
        self.resources
            .iter()
            .find(|r| r.uri.starts_with("skill://"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeType {
    Binary,
    Node,
    Python,
    /// No local process: transport http, mode remote.
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// Native sd_listen_fds server.
    Socket,
    /// Unmodified stdio server behind kbi-shim.
    Stdio,
    /// Streamable HTTP, local or remote, behind kbi-shim.
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HttpMode {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Instancing {
    #[default]
    Shared,
    PerAgent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    #[serde(rename = "type")]
    pub runtime_type: RuntimeType,
    /// Relative path inside the package; omitted for `remote`.
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub node_version: Option<String>,
    #[serde(default)]
    pub python_version: Option<String>,
    pub transport: Transport,
    #[serde(default)]
    pub http: Option<Http>,
    #[serde(default)]
    pub instancing: Instancing,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Http {
    pub mode: HttpMode,
    /// Remote: full URL.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Local: loopback port inside the sandbox.
    #[serde(default)]
    pub local_port: Option<u16>,
    /// Local: endpoint path.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HomeAccess {
    #[default]
    None,
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trust {
    /// 1 or 2. Ring 0 is only ever granted by root in the approval record.
    pub minimum_ring: u8,
    pub network: Network,
    #[serde(default)]
    pub filesystem: Filesystem,
    /// Per-agent servers only (ADR-0020 d12).
    #[serde(default)]
    pub home_access: HomeAccess,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub syscall_extras: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkMode {
    None,
    Direct,
    Proxied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolver {
    #[default]
    None,
    System,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub mode: NetworkMode,
    /// Direct: address ranges.
    #[serde(default)]
    pub destinations: Vec<String>,
    /// Direct: documented destination ports.
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub protocols: Vec<String>,
    /// Direct: allow the systemd-resolved stub (ADR-0012 d8).
    #[serde(default)]
    pub resolver: Resolver,
    /// Proxied: exact "host:port" pairs.
    #[serde(default)]
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filesystem {
    #[serde(default)]
    pub state: bool,
    #[serde(default)]
    pub state_size_estimate: Option<String>,
    #[serde(default)]
    pub extra_read_paths: Vec<String>,
    #[serde(default)]
    pub extra_write_paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthType {
    #[default]
    None,
    Bearer,
    Oauth,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    #[serde(rename = "type", default)]
    pub auth_type: AuthType,
    /// Credential name under /etc/kbi/credentials/<server>/.
    #[serde(default)]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Correlation {
    /// Echoes `_meta["dev.kbi/relatedRequestId"]` (ADR-0007 d11, d12).
    Echo,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mcp {
    #[serde(default = "default_protocol_version")]
    pub protocol_version: String,
    #[serde(default)]
    pub correlation: Correlation,
    #[serde(default)]
    pub tools_list_changed: bool,
    #[serde(default)]
    pub resources_list_changed: bool,
    #[serde(default)]
    pub prompts_list_changed: bool,
    #[serde(default)]
    pub resources_subscribe: bool,
}

impl Default for Mcp {
    fn default() -> Self {
        Mcp {
            protocol_version: default_protocol_version(),
            correlation: Correlation::None,
            tools_list_changed: false,
            resources_list_changed: false,
            prompts_list_changed: false,
            resources_subscribe: false,
        }
    }
}

fn default_protocol_version() -> String {
    "2025-11-25".into()
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDecl {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub sampling: bool,
    #[serde(default)]
    pub elicitation: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sampling {
    #[serde(default)]
    pub tools_requiring_sampling: Vec<String>,
    #[serde(default)]
    pub limits: SamplingLimits,
    #[serde(default)]
    pub tool_use_in_sampling: ToolUseInSampling,
    #[serde(default)]
    pub content_inspection: ContentInspection,
    #[serde(default)]
    pub purpose: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplingLimits {
    #[serde(default = "default_max_tokens")]
    pub max_tokens_per_call: u64,
    #[serde(default = "default_max_rounds")]
    pub max_rounds_per_invocation: u32,
    #[serde(default = "default_one")]
    pub max_concurrent_sampling: u32,
}

impl Default for SamplingLimits {
    fn default() -> Self {
        SamplingLimits {
            max_tokens_per_call: default_max_tokens(),
            max_rounds_per_invocation: default_max_rounds(),
            max_concurrent_sampling: default_one(),
        }
    }
}

fn default_max_tokens() -> u64 {
    2000
}
fn default_max_rounds() -> u32 {
    3
}
fn default_one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolUseInSampling {
    #[serde(default)]
    pub allowed: bool,
    /// Maximum scope. Cross-server tool use is never allowed.
    #[serde(default = "default_true")]
    pub own_tools_only: bool,
}

impl Default for ToolUseInSampling {
    fn default() -> Self {
        ToolUseInSampling {
            allowed: false,
            own_tools_only: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentInspection {
    #[serde(default = "default_true")]
    pub allow_system_prompt: bool,
    #[serde(default = "default_max_message_length")]
    pub max_message_length: u64,
}

impl Default for ContentInspection {
    fn default() -> Self {
        ContentInspection {
            allow_system_prompt: true,
            max_message_length: default_max_message_length(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_max_message_length() -> u64 {
    10000
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Elicitation {
    #[serde(default)]
    pub tools_requiring_elicitation: Vec<String>,
    #[serde(default)]
    pub purpose: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDecl {
    pub uri: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDecl {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigDecl {
    pub key: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub default: Option<String>,
}

/// Lowercase names as written in manifests, for display in reviews and logs.
macro_rules! display_as {
    ($ty:ty { $($variant:ident => $s:literal),+ $(,)? }) => {
        impl $ty {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $s),+ }
            }
        }
        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

display_as!(RuntimeType { Binary => "binary", Node => "node", Python => "python", Remote => "remote" });
display_as!(Transport { Socket => "socket", Stdio => "stdio", Http => "http" });
display_as!(HttpMode { Local => "local", Remote => "remote" });
display_as!(Instancing { Shared => "shared", PerAgent => "per-agent" });
display_as!(HomeAccess { None => "none", ReadOnly => "read-only", ReadWrite => "read-write" });
display_as!(NetworkMode { None => "none", Direct => "direct", Proxied => "proxied" });
display_as!(Resolver { None => "none", System => "system" });
display_as!(AuthType { None => "none", Bearer => "bearer", Oauth => "oauth" });
display_as!(Correlation { Echo => "echo", None => "none" });
