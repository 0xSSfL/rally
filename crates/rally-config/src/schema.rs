//! Typed v2 location configuration schema (`packages/schema/src/config.ts` + `config/**`).
//!
//! Field order matches the original schema declaration order, so `serde_json::to_value`
//! produces the same canonical (encoded) JSON as `Schema.encode` in the original. Decoding is
//! implemented by [`Decode`] (Effect Schema semantics: excess properties ignored, optional keys
//! may be absent but not `null`, malformed values fail the containing value).

use std::path::PathBuf;

use indexmap::IndexMap;
use rally_schema::types::{Effect as PermissionEffect, PermissionRule};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Number, Value};

use crate::decode::{
    Decode, finite, int, literal, non_negative_int, opt, opt_with, positive_int, record, req, req_with,
};

pub type Ruleset = Vec<PermissionRule>;
pub type JsonRecord = IndexMap<String, Value>;
pub type StringRecord = IndexMap<String, String>;

macro_rules! literal_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub const ALL: &'static [&'static str] = &[$($text),+];
            pub fn as_str(&self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some(Self::$variant),)+ _ => None }
            }
        }
        impl Decode for $name {
            fn decode(value: &Value) -> Option<Self> {
                Self::parse(value.as_str()?)
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

/// Implement serde `Deserialize` through [`Decode`] so consumers can use serde directly.
macro_rules! deserialize_via_decode {
    ($($name:ty),+ $(,)?) => {$(
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = Value::deserialize(d)?;
                <$name as Decode>::decode(&value)
                    .ok_or_else(|| serde::de::Error::custom(concat!("invalid ", stringify!($name))))
            }
        }
    )+};
}

literal_enum!(
    /// `update`: "Disable updates, notify when one is available, or install updates automatically"
    UpdatePolicy { Disable = "disable", Notify = "notify", Auto = "auto" }
);
literal_enum!(
    /// `share`
    Share { Manual = "manual", Auto = "auto", Disabled = "disabled" }
);
literal_enum!(AgentMode { Subagent = "subagent", Primary = "primary", All = "all" });
literal_enum!(McpProtocol { Legacy = "legacy", Auto = "auto", V20260728 = "2026-07-28" });
literal_enum!(Transport { Http = "http", Websocket = "websocket" });
literal_enum!(MaxTokensField { MaxCompletionTokens = "max_completion_tokens", MaxTokens = "max_tokens" });
literal_enum!(
    /// `Provider.Encoding`: HTTP request body compression; only endpoints known to decode it should enable it.
    Encoding { Zstd = "zstd", Gzip = "gzip", None = "none" }
);
literal_enum!(
    /// `Tool.FreeformFormat`: a freeform tool input format (`text`, `regex` or `lark`).
    FreeformFormat { Text = "text", Regex = "regex", Lark = "lark" }
);
literal_enum!(
    /// `Model.CacheFormat`: prompt-cache marker syntax the endpoint accepts.
    CacheFormat { Anthropic = "anthropic", Alibaba = "alibaba" }
);
literal_enum!(
    /// `ConfigPolicy.Action`: `provider.use` (a provider ID), `tool.use` (`<tool>:<input>`), `integration.connect`
    /// (an integration ID: which integrations are listed and connectable), `integration.use`
    /// (`<integration>#<account>`, or the bare integration ID for connectionless use), and `mcp.use`, `skill.use`,
    /// `plugin.use` (an MCP server name, skill ID or plugin target), and `websearch.use` (a web search provider ID,
    /// 2.2.7).
    PolicyAction {
        ProviderUse = "provider.use",
        ToolUse = "tool.use",
        IntegrationConnect = "integration.connect",
        IntegrationUse = "integration.use",
        McpUse = "mcp.use",
        SkillUse = "skill.use",
        PluginUse = "plugin.use",
        WebsearchUse = "websearch.use",
    }
);
literal_enum!(PolicyEffect { Allow = "allow", Deny = "deny" });

// ---------------------------------------------------------------------------------------------
// Permission rules (`packages/schema/src/permission.ts`)
// ---------------------------------------------------------------------------------------------

pub fn decode_effect(value: &Value) -> Option<PermissionEffect> {
    match value.as_str()? {
        "allow" => Some(PermissionEffect::Allow),
        "deny" => Some(PermissionEffect::Deny),
        "ask" => Some(PermissionEffect::Ask),
        _ => None,
    }
}

impl Decode for PermissionRule {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(PermissionRule {
            action: req(o, "action")?,
            resource: req(o, "resource")?,
            effect: req_with(o, "effect", decode_effect)?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Model selection (`config/model.ts`)
// ---------------------------------------------------------------------------------------------

/// `Config.ModelSelection`: `provider/model[#variant]` string or explicit object; always encoded
/// as the object form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelSelection {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

fn no_hash(s: &str) -> bool {
    !s.is_empty() && !s.contains('#')
}

impl ModelSelection {
    /// Short form `/^[^/#]+\/[^#]+(?:#[^#]+)?$/u` parsed like `Model.Ref.parse`.
    pub fn parse(input: &str) -> Option<Self> {
        let slash = input.find('/')?;
        let provider = &input[..slash];
        if provider.is_empty() || provider.contains('#') {
            return None;
        }
        let rest = &input[slash + 1..];
        let (model, variant) = match rest.find('#') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        if model.is_empty() {
            return None;
        }
        if let Some(v) = variant
            && !no_hash(v)
        {
            return None;
        }
        Some(ModelSelection {
            provider_id: provider.to_string(),
            model: model.to_string(),
            variant: variant.map(str::to_string),
        })
    }
}

impl Decode for ModelSelection {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(s) = value.as_str() {
            return Self::parse(s);
        }
        let o = record(value)?;
        let provider_id: String = req(o, "providerID")?;
        let model: String = req(o, "model")?;
        let variant: Option<String> = opt(o, "variant")?;
        if !no_hash(&provider_id) || provider_id.contains('/') || !no_hash(&model) {
            return None;
        }
        if let Some(v) = &variant
            && !no_hash(v)
        {
            return None;
        }
        Some(ModelSelection { provider_id, model, variant })
    }
}

// ---------------------------------------------------------------------------------------------
// Agent (`config/agent.ts`)
// ---------------------------------------------------------------------------------------------

/// `Config.Provider.Request`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Request {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<JsonRecord>,
}

impl Decode for Request {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Request { headers: opt(o, "headers")?, body: opt(o, "body")? })
    }
}

/// `/^#[0-9a-fA-F]{6}$/u`
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// `Agent.Info.instructions`: text added to the default prompt while this agent is selected.
/// A plain string is introduced under the agent's name and withdrawn when the session switches away;
/// `{ selected, unselected }` sends both texts exactly as written.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AgentInstructions {
    Text(String),
    Selected { selected: String, unselected: String },
}

impl Decode for AgentInstructions {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(text) = value.as_str() {
            return Some(Self::Text(text.into()));
        }
        let o = record(value)?;
        // The object form is a struct with two required string fields upstream: a missing one
        // invalidates the whole value rather than defaulting to an empty text.
        Some(Self::Selected { selected: opt(o, "selected")??, unselected: opt(o, "unselected")?? })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Agent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<Request>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Not the top-level `Config.instructions` below: this belongs to one agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<AgentInstructions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<AgentMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Ruleset>,
    /// Which tools this agent is advertised (HO-09). Absent keeps the full set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<AgentTools>,
}

/// Field names of `ConfigAgent.Info` (used by Markdown v1 detection).
pub const AGENT_FIELDS: &[&str] = &[
    "model",
    "request",
    "system",
    "instructions",
    "description",
    "mode",
    "hidden",
    "color",
    "steps",
    "disabled",
    "permissions",
    "tools",
];

impl Decode for Agent {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        // An unsupported color, such as a V1 theme name, should not drop the whole agent.
        let color = o.get("color").and_then(Value::as_str).filter(|c| is_hex_color(c)).map(String::from);
        Some(Agent {
            model: opt(o, "model")?,
            request: opt(o, "request")?,
            system: opt(o, "system")?,
            instructions: opt(o, "instructions")?,
            description: opt(o, "description")?,
            mode: opt(o, "mode")?,
            hidden: opt(o, "hidden")?,
            color,
            steps: opt_with(o, "steps", positive_int)?,
            disabled: opt(o, "disabled")?,
            permissions: opt(o, "permissions")?,
            tools: opt(o, "tools")?,
        })
    }
}

/// `agent.tools`: the advertised tool set of one agent (HO-09). Opt-in: an
/// absent block keeps the full set.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct AgentTools {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<ToolPreset>,
    /// Tools added on top of the preset (wildcards allowed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<String>>,
    /// Tools removed from the preset (wildcards allowed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<String>>,
}

impl Decode for AgentTools {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(AgentTools { preset: opt(o, "preset")?, include: opt(o, "include")?, exclude: opt(o, "exclude")? })
    }
}

literal_enum! {
    /// A named advertised-tool set: `full` is today's behaviour, `core` keeps the
    /// small coding set and takes the rest through `include`.
    ToolPreset {
        Full = "full",
        Core = "core",
    }
}

// ---------------------------------------------------------------------------------------------
// Formatter / LSP
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct FormatterEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Vec<String>>,
}

impl Decode for FormatterEntry {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(FormatterEntry {
            disabled: opt(o, "disabled")?,
            command: opt(o, "command")?,
            environment: opt(o, "environment")?,
            extensions: opt(o, "extensions")?,
        })
    }
}

/// `boolean | Record<string, FormatterEntry>`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Formatter {
    Enabled(bool),
    Entries(IndexMap<String, FormatterEntry>),
}

impl Decode for Formatter {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(b) = value.as_bool() {
            return Some(Formatter::Enabled(b));
        }
        Decode::decode(value).map(Formatter::Entries)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LspServer {
    pub command: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization: Option<JsonRecord>,
}

/// `{ disabled: true } | Server`
#[derive(Debug, Clone, PartialEq)]
pub enum LspEntry {
    Disabled,
    Server(LspServer),
}

impl Serialize for LspEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            LspEntry::Disabled => serde_json::json!({ "disabled": true }).serialize(s),
            LspEntry::Server(server) => server.serialize(s),
        }
    }
}

impl Decode for LspEntry {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        if o.get("disabled") == Some(&Value::Bool(true)) {
            return Some(LspEntry::Disabled);
        }
        Some(LspEntry::Server(LspServer {
            command: req(o, "command")?,
            extensions: opt(o, "extensions")?,
            disabled: opt(o, "disabled")?,
            env: opt(o, "env")?,
            initialization: opt(o, "initialization")?,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Lsp {
    Enabled(bool),
    Entries(IndexMap<String, LspEntry>),
}

impl Decode for Lsp {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(b) = value.as_bool() {
            return Some(Lsp::Enabled(b));
        }
        Decode::decode(value).map(Lsp::Entries)
    }
}

// ---------------------------------------------------------------------------------------------
// Media / tool output / watcher / enterprise / worktree / websearch
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct MediaImage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_resize: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_base64_bytes: Option<u64>,
}

impl Decode for MediaImage {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(MediaImage {
            auto_resize: opt(o, "auto_resize")?,
            max_width: opt_with(o, "max_width", positive_int)?,
            max_height: opt_with(o, "max_height", positive_int)?,
            max_base64_bytes: opt_with(o, "max_base64_bytes", positive_int)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Media {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<MediaImage>,
}

impl Decode for Media {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Media { image: opt(o, "image")? })
    }
}

/// `telemetry`: what the harness records about its own requests. HO-37 reads
/// `request_accounting`; it never changes what is sent to a provider.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Telemetry {
    /// Write one `RequestAccounting` record per model request and a debug log line. Default on;
    /// `false` is the documented rollback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_accounting: Option<bool>,
}

impl Decode for Telemetry {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Telemetry { request_accounting: opt(o, "request_accounting")? })
    }
}

/// `context`: how the harness sizes the context it sends (HO-01).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Context {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimator: Option<ContextEstimator>,
}

impl Decode for Context {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Context { estimator: opt(o, "estimator")? })
    }
}

/// `context.estimator`: which token-estimation formula sizes prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextEstimator {
    /// The historical UTF-16-length/4 formula.
    Legacy,
    /// Script-aware, media-sized and calibrated (HO-01).
    Calibrated,
}

impl Decode for ContextEstimator {
    fn decode(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "legacy" => Some(ContextEstimator::Legacy),
            "calibrated" => Some(ContextEstimator::Calibrated),
            _ => None,
        }
    }
}

/// `tools`: tool-advertisement switches (HO-08, HO-09).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Tools {
    /// Opt-in deferred disclosure of MCP/plugin tools behind the `tool_search` bridge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_search: Option<bool>,
    /// Token budget of the manifest attached to `tool_search` (default 1 200).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_search_manifest_tokens: Option<u64>,
}

impl Decode for Tools {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Tools { tool_search: opt(o, "tool_search")?, tool_search_manifest_tokens: opt_with(o, "tool_search_manifest_tokens", positive_int)? })
    }
}

/// A finite, non-negative USD amount.
fn usd(value: &Value) -> Option<f64> {
    let n = value.as_f64()?;
    (n.is_finite() && n >= 0.0).then_some(n)
}

/// A finite share in 0..=1.
fn share(value: &Value) -> Option<f64> {
    let n = value.as_f64()?;
    (n.is_finite() && (0.0..=1.0).contains(&n)).then_some(n)
}

/// `team`: collaboration generation settings. HO-29 reads `budget`; HO-30 reads
/// `require_review` and `review_independence`.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Team {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<TeamBudget>,
    /// Require an approved independent review (or a recorded Lead waiver) before a
    /// task may complete. Default true; `false` is HO-30's documented rollback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_review: Option<bool>,
    /// What a review does when the reviewer and the task author run on the same
    /// provider/model. Default `warn`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_independence: Option<ReviewIndependence>,
}

literal_enum!(
    /// `team.review_independence`: `off` records the models only, `warn` (the
    /// default) records a warning, `enforce` refuses a same-model review.
    ReviewIndependence { Off = "off", Warn = "warn", Enforce = "enforce" }
);

impl Default for ReviewIndependence {
    fn default() -> Self {
        Self::Warn
    }
}

impl Decode for Team {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Team {
            budget: opt(o, "budget")?,
            require_review: opt(o, "require_review")?,
            review_independence: opt(o, "review_independence")?,
        })
    }
}

/// `team.budget`: the effort one generation may spend (HO-29). Every limit is optional; an
/// absent one keeps the conservative default, and `enabled: false` is the rollback.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct TeamBudget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_wall_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_active_members: Option<u64>,
}

impl Decode for TeamBudget {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(TeamBudget {
            enabled: opt(o, "enabled")?,
            max_tokens: opt_with(o, "max_tokens", positive_int)?,
            // `finite` yields a JSON number; the field is USD as f64.
            max_cost: opt_with(o, "max_cost", |v| finite(v).and_then(|n| n.as_f64()))?,
            max_wall_seconds: opt_with(o, "max_wall_seconds", positive_int)?,
            max_active_members: opt_with(o, "max_active_members", positive_int)?,
        })
    }
}

impl TeamBudget {
    /// Fold another document's budget in: later documents win per field, and a field a later
    /// document does not set keeps its earlier value.
    pub fn merge(&mut self, other: &TeamBudget) {
        if other.enabled.is_some() {
            self.enabled = other.enabled;
        }
        if other.max_tokens.is_some() {
            self.max_tokens = other.max_tokens;
        }
        if other.max_cost.is_some() {
            self.max_cost = other.max_cost;
        }
        if other.max_wall_seconds.is_some() {
            self.max_wall_seconds = other.max_wall_seconds;
        }
        if other.max_active_members.is_some() {
            self.max_active_members = other.max_active_members;
        }
    }
}

/// `memory`: rally-owned persistent memory (HO-21). Off by default; every limit is a
/// hard cap, and the store is inert while `enabled` is false.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Memory {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Token budget of the always-in-context facts block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facts_budget_tokens: Option<u64>,
    /// Hard cap on one entry's title + content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_entry_chars: Option<u64>,
    /// Hard cap on one scope (global or one project), all entries together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_scope_chars: Option<u64>,
}

impl Decode for Memory {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Memory {
            enabled: opt(o, "enabled")?,
            facts_budget_tokens: opt_with(o, "facts_budget_tokens", non_negative_int)?,
            max_entry_chars: opt_with(o, "max_entry_chars", non_negative_int)?,
            max_scope_chars: opt_with(o, "max_scope_chars", non_negative_int)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ToolOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_lines: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// HO-05: the byte budget of grep/glob text (default 51 200; 0 restores the
    /// legacy unbounded behaviour of the two tools).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grep_max_bytes: Option<u64>,
    /// HO-07: one-release rollback to exempting any result that carries a
    /// `truncated` metadata key (default false: only a declared bound is exempt).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_truncated: Option<bool>,
}

/// `knowledge`: the Work-vault knowledge schema and project mapping (HO-41). This key
/// adds nothing to the vault itself; it only names, per project, the one vault
/// subdirectory rally may read, plus a human-approved label for the vault root it
/// lives in. Everything except `vault` is optional and defaults to the schema's own
/// defaults; with no `knowledge.vault` a project has no knowledge scope at all, which
/// is the D1 opt-in default. rally never writes this key's targets.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Knowledge {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Absolute path to the configured project subdirectory inside the named vault
    /// root. `~` is expanded; the rest must be absolute and already inside a
    /// `vault_roots` entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    /// Human-approved labels for vault roots rally may touch, each `name = "~/path"`.
    /// A scope outside every root is refused (D14).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_roots: Option<Vec<String>>,
    /// Hard cap on the token budget any retrieval is allowed to request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u64>,
    /// Age after which a derived note counts as stale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_after_days: Option<u64>,
}

impl Decode for Knowledge {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        let roots = match o.get("vault_roots") {
            None | Some(Value::Null) => None,
            Some(Value::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(item.as_str()?.to_string());
                }
                Some(out)
            }
            Some(_) => return None,
        };
        Some(Knowledge {
            enabled: opt(o, "enabled")?,
            vault: opt(o, "vault")?,
            vault_roots: roots,
            budget_tokens: opt_with(o, "budget_tokens", positive_int)?,
            stale_after_days: opt_with(o, "stale_after_days", positive_int)?,
        })
    }
}

impl Decode for ToolOutput {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(ToolOutput {
            max_lines: opt_with(o, "max_lines", positive_int)?,
            max_bytes: opt_with(o, "max_bytes", positive_int)?,
            grep_max_bytes: opt_with(o, "grep_max_bytes", non_negative_int)?,
            legacy_truncated: opt(o, "legacy_truncated")?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Instruction-source budgets (HO-04)
// ---------------------------------------------------------------------------------------------

/// Source keys of `instructions.budget.<source>`: one budget per instruction source.
pub const INSTRUCTION_SOURCE_AGENTS_MD: &str = "agents_md";
/// The repository map context source (HO-19/HO-20).
pub const INSTRUCTION_SOURCE_REPO_MAP: &str = "repo_map";
pub const INSTRUCTION_SOURCE_SKILL_LISTING: &str = "skill_listing";
pub const INSTRUCTION_SOURCE_SKILL_DESCRIPTION: &str = "skill_description";
pub const INSTRUCTION_SOURCE_SKILL_BODY: &str = "skill_body";
pub const INSTRUCTION_SOURCE_MCP_INSTRUCTIONS: &str = "mcp_instructions";
pub const INSTRUCTION_SOURCE_CODEMODE_CATALOG: &str = "codemode_catalog";

literal_enum! {
    /// How a budget's `limit` is counted. `tokens` uses the harness's existing estimate
    /// (`(UTF-16 units + 2) / 4`), not a provider tokenizer.
    InstructionBudgetUnit {
        Chars = "chars",
        Tokens = "tokens",
    }
}

literal_enum! {
    /// What happens when a source exceeds its budget: `head_tail` keeps a head and a tail around
    /// an explicit marker (default), `head` keeps the head only, `error` refuses the content.
    InstructionBudgetStrategy {
        HeadTail = "head_tail",
        Head = "head",
        Error = "error",
    }
}

/// `instructions.budget.<source>`: a hard cap plus how to count it and what to do at the cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstructionBudget {
    /// Hard cap in `unit`s. Required and positive.
    pub limit: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<InstructionBudgetUnit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<InstructionBudgetStrategy>,
}

impl Decode for InstructionBudget {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(InstructionBudget { limit: req_with(o, "limit", positive_int)?, unit: opt(o, "unit")?, strategy: opt(o, "strategy")? })
    }
}

/// One applied budget: the text the model may see, plus what was cut (if anything).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budgeted {
    pub text: String,
    pub truncation: Option<Truncation>,
}

/// A record of one cut, for a visible warning. `refused` means the `error` strategy fired and
/// `text` is an error marker rather than the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Truncation {
    pub source: String,
    pub label: String,
    pub unit: InstructionBudgetUnit,
    pub original: u64,
    pub kept: u64,
    pub omitted: u64,
    pub refused: bool,
}

fn unit_count(text: &str, unit: InstructionBudgetUnit) -> u64 {
    match unit {
        InstructionBudgetUnit::Chars => text.chars().count() as u64,
        // The harness's existing estimate, mirrored from `compaction.rs:250-257`.
        InstructionBudgetUnit::Tokens => (text.encode_utf16().count() as u64 + 2) / 4,
    }
}

/// Count `text` in a budget's unit. Public so a caller that has to allocate one total budget
/// across sources (the skill listing) measures exactly as the budget does.
pub fn instruction_units(text: &str, unit: InstructionBudgetUnit) -> u64 {
    unit_count(text, unit)
}

fn fits(count: u64, limit: u64, unit: InstructionBudgetUnit) -> bool {
    match unit {
        InstructionBudgetUnit::Chars => count <= limit,
        InstructionBudgetUnit::Tokens => (count + 2) / 4 <= limit,
    }
}

/// The longest prefix within `limit` units, on a char boundary.
fn take_prefix(text: &str, limit: u64, unit: InstructionBudgetUnit) -> &str {
    let mut utf16 = 0u64;
    let mut chars = 0u64;
    for (i, ch) in text.char_indices() {
        let next = chars + 1;
        let next16 = utf16 + ch.len_utf16() as u64;
        if !fits(match unit { InstructionBudgetUnit::Chars => next, InstructionBudgetUnit::Tokens => next16 }, limit, unit) {
            return &text[..i];
        }
        chars = next;
        utf16 = next16;
    }
    text
}

/// The longest suffix within `limit` units, on a char boundary.
fn take_suffix(text: &str, limit: u64, unit: InstructionBudgetUnit) -> &str {
    let mut utf16 = 0u64;
    let mut chars = 0u64;
    for (i, ch) in text.char_indices().rev() {
        let next = chars + 1;
        let next16 = utf16 + ch.len_utf16() as u64;
        if !fits(match unit { InstructionBudgetUnit::Chars => next, InstructionBudgetUnit::Tokens => next16 }, limit, unit) {
            return &text[i + ch.len_utf8()..];
        }
        chars = next;
        utf16 = next16;
    }
    text
}

fn marker(
    source: &str,
    label: &str,
    kept: u64,
    original: u64,
    unit: InstructionBudgetUnit,
    hint: &str,
    head_only: bool,
) -> String {
    let omitted = original.saturating_sub(kept);
    let where_ = if head_only { "the first" } else { "a head and a tail of" };
    format!(
        "… [instructions.budget.{source}: {label}] kept {where_} {kept} of {original} {unit}; {omitted} {unit} omitted. {hint} …"
    )
}

impl InstructionBudget {
    pub fn unit(&self) -> InstructionBudgetUnit {
        self.unit.unwrap_or(InstructionBudgetUnit::Chars)
    }

    pub fn strategy(&self) -> InstructionBudgetStrategy {
        self.strategy.unwrap_or(InstructionBudgetStrategy::HeadTail)
    }

    /// Apply the budget to one source text. Deterministic: the same input yields the same output,
    /// and the result never exceeds `limit` units. `label` names the file, server or skill and
    /// `hint` says how to read the rest.
    pub fn apply(&self, source: &str, label: &str, text: &str, hint: &str) -> Budgeted {
        let unit = self.unit();
        let original = unit_count(text, unit);
        if original <= self.limit {
            return Budgeted { text: text.to_string(), truncation: None };
        }
        let truncation = |kept: u64, refused: bool| Truncation {
            source: source.to_string(),
            label: label.to_string(),
            unit,
            original,
            kept,
            omitted: original.saturating_sub(kept),
            refused,
        };
        if self.strategy() == InstructionBudgetStrategy::Error {
            let text = format!(
                "[instructions.budget.{source}: {label}] {original} {unit} exceeds the {} {unit} limit. {hint}",
                self.limit
            );
            return Budgeted { text, truncation: Some(truncation(0, true)) };
        }
        let head_only = self.strategy() == InstructionBudgetStrategy::Head;
        // Reserve the longest possible marker plus its surrounding newlines. Both numbers can be
        // wide, so measure the kept-max and omitted-max forms and take the larger.
        let skeleton = |kept: u64| format!("\n{}\n", marker(source, label, kept, original, unit, hint, head_only));
        // Four units of slack: the two numbers can both be wider in the middle than at either
        // extreme (e.g. 67 of 5000), so measuring only the extremes would underestimate.
        let reserved = unit_count(&skeleton(0), unit).max(unit_count(&skeleton(original), unit)) + 4;
        if reserved >= self.limit {
            let short = format!("[instructions.budget.{source}: {original} {unit} omitted]");
            let short = take_prefix(&short, self.limit, unit).to_string();
            return Budgeted { text: short, truncation: Some(truncation(0, false)) };
        }
        let content = self.limit - reserved;
        let (head_len, tail_len) = if head_only { (content, 0) } else { (content * 2 / 3, content - content * 2 / 3) };
        let head = take_prefix(text, head_len, unit);
        let tail = if tail_len == 0 { "" } else { take_suffix(&text[head.len()..], tail_len, unit) };
        let kept = unit_count(head, unit) + unit_count(tail, unit);
        let mut out = format!("{head}\n{}\n{tail}", marker(source, label, kept, original, unit, hint, head_only));
        // Rounding in the token estimate is not additive; shrink the tail if the assembled text
        // is still over.
        let mut guard = 0;
        while unit_count(&out, unit) > self.limit && guard < 8 {
            let over = unit_count(&out, unit) - self.limit;
            let tail_now = take_suffix(tail, unit_count(tail, unit).saturating_sub(over.max(1)), unit);
            if tail_now.len() == tail.len() {
                break;
            }
            out = format!("{head}\n{}\n{tail_now}", marker(source, label, unit_count(head, unit) + unit_count(tail_now, unit), original, unit, hint, head_only));
            guard += 1;
        }
        Budgeted { text: out, truncation: Some(truncation(kept, false)) }
    }
}

/// `instructions.budget`: one optional budget per instruction source.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct InstructionBudgetConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents_md: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_listing: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_description: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_body: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_instructions: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codemode_catalog: Option<InstructionBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_map: Option<InstructionBudget>,
}

impl Decode for InstructionBudgetConfig {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(InstructionBudgetConfig {
            agents_md: opt(o, INSTRUCTION_SOURCE_AGENTS_MD)?,
            skill_listing: opt(o, INSTRUCTION_SOURCE_SKILL_LISTING)?,
            skill_description: opt(o, INSTRUCTION_SOURCE_SKILL_DESCRIPTION)?,
            skill_body: opt(o, INSTRUCTION_SOURCE_SKILL_BODY)?,
            mcp_instructions: opt(o, INSTRUCTION_SOURCE_MCP_INSTRUCTIONS)?,
            codemode_catalog: opt(o, INSTRUCTION_SOURCE_CODEMODE_CATALOG)?,
            repo_map: opt(o, INSTRUCTION_SOURCE_REPO_MAP)?,
        })
    }
}

impl InstructionBudgetConfig {
    /// The budget declared for one source key, if any.
    pub fn get(&self, source: &str) -> Option<&InstructionBudget> {
        match source {
            INSTRUCTION_SOURCE_AGENTS_MD => self.agents_md.as_ref(),
            INSTRUCTION_SOURCE_SKILL_LISTING => self.skill_listing.as_ref(),
            INSTRUCTION_SOURCE_SKILL_DESCRIPTION => self.skill_description.as_ref(),
            INSTRUCTION_SOURCE_SKILL_BODY => self.skill_body.as_ref(),
            INSTRUCTION_SOURCE_MCP_INSTRUCTIONS => self.mcp_instructions.as_ref(),
            INSTRUCTION_SOURCE_CODEMODE_CATALOG => self.codemode_catalog.as_ref(),
            INSTRUCTION_SOURCE_REPO_MAP => self.repo_map.as_ref(),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.agents_md.is_none()
            && self.skill_listing.is_none()
            && self.skill_description.is_none()
            && self.skill_body.is_none()
            && self.mcp_instructions.is_none()
            && self.codemode_catalog.is_none()
            && self.repo_map.is_none()
    }

    /// Field-wise merge: `other`'s declared sources replace this config's, undeclared ones stay.
    pub fn merge(&mut self, other: &Self) {
        if other.agents_md.is_some() {
            self.agents_md = other.agents_md.clone();
        }
        if other.skill_listing.is_some() {
            self.skill_listing = other.skill_listing.clone();
        }
        if other.skill_description.is_some() {
            self.skill_description = other.skill_description.clone();
        }
        if other.skill_body.is_some() {
            self.skill_body = other.skill_body.clone();
        }
        if other.mcp_instructions.is_some() {
            self.mcp_instructions = other.mcp_instructions.clone();
        }
        if other.codemode_catalog.is_some() {
            self.codemode_catalog = other.codemode_catalog.clone();
        }
        if other.repo_map.is_some() {
            self.repo_map = other.repo_map.clone();
        }
    }
}

/// `instructions`: either the legacy list of sources, or `{ entries, budget }` (HO-04). Serializes
/// back to the list when no budget is declared, so existing configs round-trip unchanged.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstructionsConfig {
    pub entries: Vec<String>,
    pub budget: Option<InstructionBudgetConfig>,
}

impl Decode for InstructionsConfig {
    fn decode(value: &Value) -> Option<Self> {
        if value.is_array() {
            return Some(InstructionsConfig { entries: Vec::<String>::decode(value)?, budget: None });
        }
        let o = record(value)?;
        if o.get("entries").is_none() && o.get("budget").is_none() {
            // An object must say what it configures; `{}` is the old malformed root.
            return None;
        }
        Some(InstructionsConfig {
            entries: match o.get("entries") {
                Some(v) => Vec::<String>::decode(v)?,
                None => Vec::new(),
            },
            budget: opt(o, "budget")?,
        })
    }
}

impl Serialize for InstructionsConfig {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.budget {
            None => self.entries.serialize(s),
            Some(budget) => {
                use serde::ser::SerializeStruct;
                let mut st = s.serialize_struct("InstructionsConfig", 2)?;
                st.serialize_field("entries", &self.entries)?;
                st.serialize_field("budget", budget)?;
                st.end()
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Repository map (HO-19/HO-20)
// ---------------------------------------------------------------------------------------------

/// `repo_map`: the repository map as an optional context item. Off by default: it is an
/// experiment until a paired evaluation decides it ships.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct RepoMap {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Token budget of the rendered map. Unset keeps [`RepoMap::DEFAULT_BUDGET_TOKENS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<u64>,
}

impl Decode for RepoMap {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(RepoMap { enabled: opt(o, "enabled")?, budget: opt_with(o, "budget", positive_int)? })
    }
}

impl RepoMap {
    pub const DEFAULT_BUDGET_TOKENS: u64 = 1_024;

    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    pub fn budget_tokens(&self) -> u64 {
        self.budget.unwrap_or(Self::DEFAULT_BUDGET_TOKENS)
    }

    /// Field-wise merge: a later document that sets only `budget` keeps `enabled`.
    pub fn merge(&mut self, other: &Self) {
        if other.enabled.is_some() {
            self.enabled = other.enabled;
        }
        if other.budget.is_some() {
            self.budget = other.budget;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Skill lifecycle (HO-26)
// ---------------------------------------------------------------------------------------------

literal_enum! {
    /// What to do with a project-local skill that has not been trusted: ask the user, allow it,
    /// or refuse it. User-owned skills are unaffected.
    SkillTrustPolicy {
        Ask = "ask",
        Allow = "allow",
        Deny = "deny",
    }
}

/// `skill_lifecycle.reattach`: budgets for rebuilding loaded skills after compaction.
/// Defaults are HO-26's 5,000 per skill and 25,000 total, in tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ReattachBudget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_skill: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<InstructionBudgetUnit>,
}

impl Decode for ReattachBudget {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(ReattachBudget {
            per_skill: opt_with(o, "per_skill", positive_int)?,
            total: opt_with(o, "total", positive_int)?,
            unit: opt(o, "unit")?,
        })
    }
}

impl ReattachBudget {
    pub const DEFAULT_PER_SKILL: u64 = 5_000;
    pub const DEFAULT_TOTAL: u64 = 25_000;

    pub fn per_skill(&self) -> u64 {
        self.per_skill.unwrap_or(Self::DEFAULT_PER_SKILL)
    }

    pub fn total(&self) -> u64 {
        self.total.unwrap_or(Self::DEFAULT_TOTAL)
    }

    pub fn unit(&self) -> InstructionBudgetUnit {
        self.unit.unwrap_or(InstructionBudgetUnit::Tokens)
    }
}

/// `skill_lifecycle`: budgets, trust and report-only tracking for skills. Every field is
/// optional; the default keeps today's behaviour (no re-attach budgets applied by the old
/// call path, project skills follow `trust: ask`, no effectiveness ledger).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SkillLifecycle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reattach: Option<ReattachBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust: Option<SkillTrustPolicy>,
    /// Canonical project roots whose skills need no first-use confirmation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_dirs: Option<Vec<String>>,
    /// Record skill loads into rally's own data directory (report-only; never deletes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effectiveness: Option<bool>,
    /// Report a skill as stale after this many days without a recorded load.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_after_days: Option<u64>,
    /// Stage every agent-authored skill write for explicit human approval.
    /// Default true: a write is never applied directly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_approval: Option<bool>,
    /// Whether agent-authored skills are allowed at all. Default true; the
    /// approval gate still applies when it is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_authored: Option<bool>,
}

impl Decode for SkillLifecycle {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(SkillLifecycle {
            reattach: opt(o, "reattach")?,
            trust: opt(o, "trust")?,
            trusted_dirs: opt(o, "trusted_dirs")?,
            effectiveness: opt(o, "effectiveness")?,
            stale_after_days: opt_with(o, "stale_after_days", positive_int)?,
            write_approval: opt(o, "write_approval")?,
            agent_authored: opt(o, "agent_authored")?,
        })
    }
}

impl SkillLifecycle {
    pub fn trust(&self) -> SkillTrustPolicy {
        self.trust.unwrap_or(SkillTrustPolicy::Ask)
    }

    pub fn effectiveness(&self) -> bool {
        self.effectiveness.unwrap_or(false)
    }

    pub fn trusted_dirs(&self) -> &[String] {
        self.trusted_dirs.as_deref().unwrap_or(&[])
    }

    /// Agent-authored skill writes are staged unless this is explicitly off.
    pub fn write_approval(&self) -> bool {
        self.write_approval.unwrap_or(true)
    }

    pub fn agent_authored(&self) -> bool {
        self.agent_authored.unwrap_or(true)
    }

    /// Field-wise merge: a later document that sets only `trust` keeps the earlier budgets.
    pub fn merge(&mut self, other: &Self) {
        if other.reattach.is_some() {
            self.reattach = other.reattach.clone();
        }
        if other.trust.is_some() {
            self.trust = other.trust;
        }
        if other.trusted_dirs.is_some() {
            self.trusted_dirs = other.trusted_dirs.clone();
        }
        if other.effectiveness.is_some() {
            self.effectiveness = other.effectiveness;
        }
        if other.stale_after_days.is_some() {
            self.stale_after_days = other.stale_after_days;
        }
        if other.write_approval.is_some() {
            self.write_approval = other.write_approval;
        }
        if other.agent_authored.is_some() {
            self.agent_authored = other.agent_authored;
        }
    }
}

/// `handoff`: the structured handoff artifact across context windows (HO-17).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Handoff {
    /// Write and reload the structured handoff. Default true; `false` is the rollback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl Decode for Handoff {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Handoff { enabled: opt(o, "enabled")? })
    }
}

/// `models`: model choices that are not the session's own.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Models {
    /// Per-role utility models (HO-34).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utility: Option<UtilityModels>,
}

impl Decode for Models {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Models { utility: opt(o, "utility")? })
    }
}

/// `models.utility`: one optional model per auxiliary role, each `provider/model[#variant]`.
/// Unset is today's behaviour: the call site's own choice, then the session model.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct UtilityModels {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warming: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl UtilityModels {
    /// The pin for one role, if any.
    pub fn get(&self, role: &str) -> Option<&str> {
        match role {
            "compaction" => self.compaction.as_deref(),
            "title" => self.title.as_deref(),
            "warming" => self.warming.as_deref(),
            "vision" => self.vision.as_deref(),
            "summary" => self.summary.as_deref(),
            _ => None,
        }
    }
}

impl Decode for UtilityModels {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(UtilityModels {
            compaction: opt(o, "compaction")?,
            title: opt(o, "title")?,
            warming: opt(o, "warming")?,
            vision: opt(o, "vision")?,
            summary: opt(o, "summary")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Watcher {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore: Option<Vec<String>>,
}

impl Decode for Watcher {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Watcher { ignore: opt(o, "ignore")? })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Enterprise {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Decode for Enterprise {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Enterprise { url: opt(o, "url")? })
    }
}

/// `Config.Fleet`: what this machine accepts from the machines that drive its chats.
///
/// A chat can be driven from another machine over the relay, and a model there can only resolve
/// against a provider this machine has. `accept_turn_config` is the operator's answer to "may a
/// driver supply that provider's credential for its turns": off by default, because a machine
/// must not take a secret from a peer merely because the peer shares an account.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Fleet {
    /// Accept `chat.turn` requests: use a driver's credential for the turns it drives here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept_turn_config: Option<bool>,
    /// Relay device ids allowed to send one. Unset means any device in this account's relay
    /// group; an explicit empty list means trust nobody, because an empty list matches no device
    /// id. The two are different, and reading `[]` as "anyone" would invert a deliberate
    /// restriction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_devices: Option<Vec<String>>,
}

impl Decode for Fleet {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Fleet { accept_turn_config: opt(o, "accept_turn_config")?, trusted_devices: opt(o, "trusted_devices")? })
    }
}

/// `{ directory }` where directory is `Schema.Trim` + non-empty (decoded value is trimmed).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Worktree {
    pub directory: String,
}

/// JavaScript `String.prototype.trim` whitespace set.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

impl Decode for Worktree {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        let directory: String = req(o, "directory")?;
        let trimmed = js_trim(&directory);
        if trimmed.is_empty() {
            return None;
        }
        Some(Worktree { directory: trimmed.to_string() })
    }
}

/// `false | { provider: "random" | string }`
#[derive(Debug, Clone, PartialEq)]
pub enum WebSearch {
    Disabled,
    Provider(String),
}

impl Serialize for WebSearch {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            WebSearch::Disabled => s.serialize_bool(false),
            WebSearch::Provider(p) => serde_json::json!({ "provider": p }).serialize(s),
        }
    }
}

impl Decode for WebSearch {
    fn decode(value: &Value) -> Option<Self> {
        if value == &Value::Bool(false) {
            return Some(WebSearch::Disabled);
        }
        let o = record(value)?;
        Some(WebSearch::Provider(req(o, "provider")?))
    }
}

// ---------------------------------------------------------------------------------------------
// Warming (`config/warming.ts`) with Effect `DurationFromString`
// ---------------------------------------------------------------------------------------------

/// Effect `Duration` value as produced by `Duration.fromInput(string)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Duration {
    /// Integral millisecond value (`0` is the zero duration).
    Millis(f64),
    Nanos(i128),
    Infinity,
    NegativeInfinity,
}

impl Duration {
    fn make_millis(input: f64) -> Duration {
        if input.is_nan() || input == 0.0 {
            return Duration::Millis(0.0);
        }
        if !input.is_finite() {
            return if input > 0.0 { Duration::Infinity } else { Duration::NegativeInfinity };
        }
        if input.fract() != 0.0 {
            return Duration::make_nanos(round_ties_away(input * 1_000_000.0));
        }
        Duration::Millis(input)
    }

    fn make_nanos(nanos: i128) -> Duration {
        if nanos == 0 { Duration::Millis(0.0) } else { Duration::Nanos(nanos) }
    }

    /// `Duration.fromInput` for strings.
    pub fn parse(input: &str) -> Option<Duration> {
        if input == "Infinity" {
            return Some(Duration::Infinity);
        }
        if input == "-Infinity" {
            return Some(Duration::NegativeInfinity);
        }
        static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(
                r"^(-?[0-9]+(?:\.[0-9]+)?)\s+(nanos?|micros?|millis?|seconds?|minutes?|hours?|days?|weeks?)$",
            )
            .unwrap()
        });
        let caps = RE.captures(input)?;
        let value_str = caps.get(1)?.as_str();
        let unit = caps.get(2)?.as_str();
        let parse_nanos = |scale: i128| -> Option<i128> {
            if value_str.contains('.') {
                Some(round_ties_away(value_str.parse::<f64>().ok()? * scale as f64))
            } else {
                Some(value_str.parse::<i128>().ok()? * scale)
            }
        };
        let value: f64 = value_str.parse().ok()?;
        Some(match unit {
            "nano" | "nanos" => Duration::make_nanos(parse_nanos(1)?),
            "micro" | "micros" => Duration::make_nanos(parse_nanos(1_000)?),
            "milli" | "millis" => Duration::make_millis(value),
            "second" | "seconds" => Duration::make_millis(value * 1_000.0),
            "minute" | "minutes" => Duration::make_millis(value * 60_000.0),
            "hour" | "hours" => Duration::make_millis(value * 3_600_000.0),
            "day" | "days" => Duration::make_millis(value * 86_400_000.0),
            "week" | "weeks" => Duration::make_millis(value * 604_800_000.0),
            _ => return None,
        })
    }

    pub fn minutes(n: f64) -> Duration {
        Duration::make_millis(n * 60_000.0)
    }

    /// `Duration.toMillis`
    pub fn to_millis(&self) -> f64 {
        match self {
            Duration::Millis(m) => *m,
            Duration::Nanos(n) => *n as f64 / 1_000_000.0,
            Duration::Infinity => f64::INFINITY,
            Duration::NegativeInfinity => f64::NEG_INFINITY,
        }
    }

    /// `String(duration)`
    pub fn encode(&self) -> String {
        match self {
            Duration::Infinity => "Infinity".into(),
            Duration::NegativeInfinity => "-Infinity".into(),
            Duration::Nanos(n) => format!("{n} nanos"),
            Duration::Millis(m) => format!("{} millis", crate::decode::js_number_string(*m)),
        }
    }
}

fn round_ties_away(input: f64) -> i128 {
    if input < 0.0 { (input - 0.5).ceil() as i128 } else { (input + 0.5).floor() as i128 }
}

impl Serialize for Duration {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.encode())
    }
}

impl Decode for Duration {
    fn decode(value: &Value) -> Option<Self> {
        Duration::parse(value.as_str()?)
    }
}

/// `Config.Warming.interval`: `"auto"` (the default: 90% of the model's `cache.ttl`, or 4 minutes when it has none)
/// or a duration (2.2.7).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum WarmingInterval {
    #[serde(serialize_with = "serialize_auto")]
    Auto,
    Duration(Duration),
}

fn serialize_auto<S: serde::Serializer>(s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str("auto")
}

impl Decode for WarmingInterval {
    fn decode(value: &Value) -> Option<Self> {
        if value.as_str() == Some("auto") {
            return Some(WarmingInterval::Auto);
        }
        Duration::decode(value).map(WarmingInterval::Duration)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct WarmingInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<WarmingInterval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<Duration>,
    /// HO-12: minimum cache-read share of a ping's prompt (default 0.8).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_hit_ratio: Option<f64>,
    /// HO-12: USD cap on one warming window (default 0.25; 0 disables it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_spend_usd: Option<f64>,
}

impl Decode for WarmingInfo {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(WarmingInfo {
            prompt: opt(o, "prompt")?,
            interval: opt(o, "interval")?,
            duration: opt(o, "duration")?,
            min_hit_ratio: opt_with(o, "min_hit_ratio", share)?,
            max_spend_usd: opt_with(o, "max_spend_usd", usd)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Warming {
    Enabled(bool),
    Settings(WarmingInfo),
}

impl Decode for Warming {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(b) = value.as_bool() {
            return Some(Warming::Enabled(b));
        }
        WarmingInfo::decode(value).map(Warming::Settings)
    }
}

// ---------------------------------------------------------------------------------------------
// MCP (`packages/schema/src/mcp.ts`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct McpTimeout {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<u64>,
}

pub const MCP_TIMEOUT_FIELDS: &[&str] = &["startup", "catalog", "execution"];

impl Decode for McpTimeout {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(McpTimeout {
            startup: opt_with(o, "startup", positive_int)?,
            catalog: opt_with(o, "catalog", positive_int)?,
            execution: opt_with(o, "execution", positive_int)?,
        })
    }
}

impl McpTimeout {
    /// `Object.assign(self, other)` for defined leaves.
    pub fn assign(&mut self, other: &McpTimeout) {
        if other.startup.is_some() {
            self.startup = other.startup;
        }
        if other.catalog.is_some() {
            self.catalog = other.catalog;
        }
        if other.execution.is_some() {
            self.execution = other.execution;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct McpOAuth {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_server_metadata_url: Option<String>,
}

pub fn port(value: &Value) -> Option<u16> {
    let i = int(value)?;
    (1..=65535).contains(&i).then_some(i as u16)
}

impl Decode for McpOAuth {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(McpOAuth {
            client_id: opt(o, "client_id")?,
            client_secret: opt(o, "client_secret")?,
            scope: opt(o, "scope")?,
            callback_port: opt_with(o, "callback_port", port)?,
            redirect_uri: opt(o, "redirect_uri")?,
            auth_server_metadata_url: opt(o, "auth_server_metadata_url")?,
        })
    }
}

/// `OAuthConfig | false`
#[derive(Debug, Clone, PartialEq)]
pub enum McpOAuthSetting {
    Disabled,
    Config(McpOAuth),
}

impl Serialize for McpOAuthSetting {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            McpOAuthSetting::Disabled => s.serialize_bool(false),
            McpOAuthSetting::Config(c) => c.serialize(s),
        }
    }
}

impl Decode for McpOAuthSetting {
    fn decode(value: &Value) -> Option<Self> {
        if value == &Value::Bool(false) {
            return Some(McpOAuthSetting::Disabled);
        }
        McpOAuth::decode(value).map(McpOAuthSetting::Config)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct McpLocal {
    pub command: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codemode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<McpTimeout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<McpProtocol>,
    /// Share one connection between locations with the same server settings (2.2.7 opt-in; accepted, rally connects
    /// per location).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct McpRemote {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth: Option<McpOAuthSetting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codemode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<McpTimeout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<McpProtocol>,
    /// Share one connection between locations with the same server settings (2.2.7 opt-in; accepted, rally connects
    /// per location).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<bool>,
}

/// `Mcp.ServerConfig`, discriminated by `type`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpServer {
    Local(McpLocal),
    Remote(McpRemote),
}

impl McpServer {
    pub fn timeout(&self) -> Option<&McpTimeout> {
        match self {
            McpServer::Local(l) => l.timeout.as_ref(),
            McpServer::Remote(r) => r.timeout.as_ref(),
        }
    }
    pub fn set_timeout(&mut self, timeout: Option<McpTimeout>) {
        match self {
            McpServer::Local(l) => l.timeout = timeout,
            McpServer::Remote(r) => r.timeout = timeout,
        }
    }
    pub fn disabled(&self) -> Option<bool> {
        match self {
            McpServer::Local(l) => l.disabled,
            McpServer::Remote(r) => r.disabled,
        }
    }
}

impl Decode for McpServer {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        match o.get("type")?.as_str()? {
            "local" => Some(McpServer::Local(McpLocal {
                command: req(o, "command")?,
                cwd: opt(o, "cwd")?,
                environment: opt(o, "environment")?,
                disabled: opt(o, "disabled")?,
                codemode: opt(o, "codemode")?,
                timeout: opt(o, "timeout")?,
                protocol: opt(o, "protocol")?,
                pool: opt(o, "pool")?,
            })),
            "remote" => Some(McpServer::Remote(McpRemote {
                url: req(o, "url")?,
                headers: opt(o, "headers")?,
                oauth: opt(o, "oauth")?,
                disabled: opt(o, "disabled")?,
                codemode: opt(o, "codemode")?,
                timeout: opt(o, "timeout")?,
                protocol: opt(o, "protocol")?,
                pool: opt(o, "pool")?,
            })),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Mcp {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<McpTimeout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub servers: Option<IndexMap<String, McpServer>>,
}

impl Decode for Mcp {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Mcp { timeout: opt(o, "timeout")?, servers: opt(o, "servers")? })
    }
}

// ---------------------------------------------------------------------------------------------
// Compaction / Command / Reference / Plugin
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct CompactionKeep {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

impl Decode for CompactionKeep {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(CompactionKeep { tokens: opt_with(o, "tokens", non_negative_int)? })
    }
}

/// `compaction.buffer`: "Room kept free below the model's context window before automatic compaction, as a share of
/// the window from "1%" to "99%", such as "20%" to compact at 80% full. A token count is also accepted."
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(untagged)]
pub enum CompactionBuffer {
    /// `Config.Compaction.Percent`: `^([1-9]\d?(\.\d+)?)%$`, kept as written.
    Percent(String),
    Tokens(u64),
}

impl CompactionBuffer {
    /// `Schema.Union([Percent, NonNegativeInt])`.
    pub fn decode(value: &Value) -> Option<Self> {
        static PERCENT: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"^([1-9][0-9]?(\.[0-9]+)?)%$").expect("valid pattern"));
        match value {
            Value::String(s) if PERCENT.is_match(s) => Some(CompactionBuffer::Percent(s.clone())),
            _ => non_negative_int(value).map(CompactionBuffer::Tokens),
        }
    }

    /// The tokens kept free in a window of `window` tokens: a percentage is `Math.round(window * pct / 100)`.
    pub fn tokens(&self, window: i64) -> i64 {
        match self {
            CompactionBuffer::Tokens(t) => *t as i64,
            CompactionBuffer::Percent(p) => {
                let pct: f64 = p.trim_end_matches('%').parse().unwrap_or(0.0);
                (window as f64 * pct / 100.0 + 0.5).floor() as i64
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Compaction {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// Write the summary in the background as the session nears automatic compaction, so it does not wait for one
    /// (default: true). A summary that is never used still costs tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<CompactionKeep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer: Option<CompactionBuffer>,
    /// HO-14: use the structured checkpoint schema. Default true; `false` restores the legacy
    /// free-form summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_schema: Option<bool>,
    /// HO-16: re-attach the post-compaction reload contract. Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reload_contract: Option<bool>,
    /// HO-13: deterministic tool-result pruning before the summary. Default true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune_tool_results: Option<bool>,
    /// HO-18: background precompute policy. Default `guarded`; `legacy` skips the guards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precompute: Option<CompactionPrecompute>,
}

literal_enum! {
    /// `compaction.precompute`: the background-summary policy.
    CompactionPrecompute {
        Legacy = "legacy",
        Guarded = "guarded",
    }
}

impl Decode for Compaction {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Compaction {
            auto: opt(o, "auto")?,
            background: opt(o, "background")?,
            keep: opt(o, "keep")?,
            buffer: opt_with(o, "buffer", CompactionBuffer::decode)?,
            checkpoint_schema: opt(o, "checkpoint_schema")?,
            reload_contract: opt(o, "reload_contract")?,
            prune_tool_results: opt(o, "prune_tool_results")?,
            precompute: opt(o, "precompute")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Command {
    pub template: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent: Option<bool>,
    /// Deprecated alias for subagent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtask: Option<bool>,
}

impl Decode for Command {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Command {
            template: req(o, "template")?,
            description: opt(o, "description")?,
            agent: opt(o, "agent")?,
            model: opt(o, "model")?,
            subagent: opt(o, "subagent")?,
            subtask: opt(o, "subtask")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReferenceGit {
    pub repository: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReferenceLocal {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

/// `string | Git | Local`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Reference {
    Text(String),
    Git(ReferenceGit),
    Local(ReferenceLocal),
}

impl Decode for Reference {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(s) = value.as_str() {
            return Some(Reference::Text(s.to_string()));
        }
        let o = record(value)?;
        let git = (|| {
            Some(ReferenceGit {
                repository: req(o, "repository")?,
                branch: opt(o, "branch")?,
                description: opt(o, "description")?,
                hidden: opt(o, "hidden")?,
            })
        })();
        if let Some(git) = git {
            return Some(Reference::Git(git));
        }
        Some(Reference::Local(ReferenceLocal {
            path: req(o, "path")?,
            description: opt(o, "description")?,
            hidden: opt(o, "hidden")?,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginEntry {
    pub package: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonRecord>,
}

/// `string | { package, options? }`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Plugin {
    Spec(String),
    Entry(PluginEntry),
}

impl Decode for Plugin {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(s) = value.as_str() {
            return Some(Plugin::Spec(s.to_string()));
        }
        let o = record(value)?;
        Some(Plugin::Entry(PluginEntry { package: req(o, "package")?, options: opt(o, "options")? }))
    }
}

// ---------------------------------------------------------------------------------------------
// Provider (`config/provider.ts`)
// ---------------------------------------------------------------------------------------------

/// `Provider.Compaction`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ProviderCompaction {
    Summary,
    Native,
}

impl Decode for ProviderCompaction {
    fn decode(value: &Value) -> Option<Self> {
        match record(value)?.get("type")?.as_str()? {
            "summary" => Some(ProviderCompaction::Summary),
            "native" => Some(ProviderCompaction::Native),
            _ => None,
        }
    }
}

/// `number | false`
#[derive(Debug, Clone, PartialEq)]
pub enum TimeoutSetting {
    Disabled,
    Millis(Number),
}

impl Serialize for TimeoutSetting {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            TimeoutSetting::Disabled => s.serialize_bool(false),
            TimeoutSetting::Millis(n) => n.serialize(s),
        }
    }
}

impl Decode for TimeoutSetting {
    fn decode(value: &Value) -> Option<Self> {
        if value == &Value::Bool(false) {
            return Some(TimeoutSetting::Disabled);
        }
        finite(value).map(TimeoutSetting::Millis)
    }
}

/// `Config.Provider.Settings` (struct with JSON rest).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<TimeoutSetting>,
    #[serde(rename = "headerTimeout", skip_serializing_if = "Option::is_none")]
    pub header_timeout: Option<TimeoutSetting>,
    #[serde(rename = "chunkTimeout", skip_serializing_if = "Option::is_none")]
    pub chunk_timeout: Option<TimeoutSetting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<ProviderCompaction>,
    /// Prompt-cache settings (`Provider.Cache`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<Cache>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    /// Client certificate for gateways that require mutual TLS (`Provider.Tls`). Accepted and echoed; never a
    /// provider option.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
    #[serde(flatten)]
    pub rest: JsonRecord,
}

/// `Provider.Tls`: client certificate for gateways that require mutual TLS. Values are PEM text; use `{file:...}`
/// to read a file.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Tls {
    /// PEM client certificate, usually `{file:/path/to/client.pem}`.
    pub cert: String,
    /// PEM private key, usually `{file:/path/to/client.key}`.
    pub key: String,
    /// Passphrase for an encrypted private key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
}

impl Decode for Tls {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Tls { cert: req(o, "cert")?, key: req(o, "key")?, passphrase: opt(o, "passphrase")? })
    }
}

/// `Provider.Cache`: `ttl` is sent to the provider as given; each provider accepts its own set.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Cache {
    /// Prompt-cache lifetime such as "5m", "30m", "1h" or "24h" (`Provider.CacheTTL`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<String>,
    /// Keep-alive requests for this provider's or model's sessions; overrides the top-level `warming` (2.2.7; read
    /// by the warming plugin, `rally_core::warming`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warming: Option<CacheWarming>,
}

/// `Provider.CacheWarming`: `boolean | {interval?: "auto" | string, duration?: string}`; settings hold JSON, so the
/// durations stay strings.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CacheWarming {
    Enabled(bool),
    Settings {
        #[serde(skip_serializing_if = "Option::is_none")]
        interval: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration: Option<String>,
    },
}

impl Decode for CacheWarming {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(b) = value.as_bool() {
            return Some(CacheWarming::Enabled(b));
        }
        let o = record(value)?;
        Some(CacheWarming::Settings { interval: opt(o, "interval")?, duration: opt(o, "duration")? })
    }
}

/// `Provider.CacheTTL`: `^\d+(ms|s|m|h|d)$`.
fn cache_ttl(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && matches!(&s[digits..], "ms" | "s" | "m" | "h" | "d")).then(|| s.to_string())
}

impl Decode for Cache {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Cache { ttl: opt_with(o, "ttl", cache_ttl)?, warming: opt(o, "warming")? })
    }
}

const SETTINGS_FIELDS: &[&str] = &["timeout", "headerTimeout", "chunkTimeout", "compaction", "cache", "transport", "encoding", "tls"];

fn rest_of(o: &crate::decode::Object, known: &[&str]) -> JsonRecord {
    o.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

impl Decode for Settings {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Settings {
            timeout: opt(o, "timeout")?,
            header_timeout: opt(o, "headerTimeout")?,
            chunk_timeout: opt(o, "chunkTimeout")?,
            compaction: opt(o, "compaction")?,
            cache: opt(o, "cache")?,
            transport: opt(o, "transport")?,
            encoding: opt(o, "encoding")?,
            tls: opt(o, "tls")?,
            rest: rest_of(o, SETTINGS_FIELDS),
        })
    }
}

/// `Config.Model.Settings`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ModelSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<ProviderCompaction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<Cache>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    #[serde(flatten)]
    pub rest: JsonRecord,
}

impl Decode for ModelSettings {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(ModelSettings {
            compaction: opt(o, "compaction")?,
            cache: opt(o, "cache")?,
            encoding: opt(o, "encoding")?,
            rest: rest_of(o, &["compaction", "cache", "encoding"]),
        })
    }
}

/// `Config.Model.VariantSettings`: model settings without `cache` (the prompt cache belongs to the model, so a
/// variant can't change it; a `cache` key is just another provider option).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct VariantSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<ProviderCompaction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    #[serde(flatten)]
    pub rest: JsonRecord,
}

impl Decode for VariantSettings {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(VariantSettings {
            compaction: opt(o, "compaction")?,
            encoding: opt(o, "encoding")?,
            rest: rest_of(o, &["compaction", "encoding"]),
        })
    }
}

/// `Model.Compatibility`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Compatibility {
    #[serde(rename = "reasoningField", skip_serializing_if = "Option::is_none")]
    pub reasoning_field: Option<String>,
    #[serde(rename = "requireReasoning", skip_serializing_if = "Option::is_none")]
    pub require_reasoning: Option<bool>,
    #[serde(rename = "maxTokensField", skip_serializing_if = "Option::is_none")]
    pub max_tokens_field: Option<MaxTokensField>,
    #[serde(rename = "requireFinishReason", skip_serializing_if = "Option::is_none")]
    pub require_finish_reason: Option<bool>,
    #[serde(rename = "requireAssistantAfterTool", skip_serializing_if = "Option::is_none")]
    pub require_assistant_after_tool: Option<bool>,
    #[serde(rename = "supportsPromptCacheKey", skip_serializing_if = "Option::is_none")]
    pub supports_prompt_cache_key: Option<bool>,
    /// Request usage in the stream with `stream_options.include_usage`. Defaults to true.
    #[serde(rename = "streamUsage", skip_serializing_if = "Option::is_none")]
    pub stream_usage: Option<bool>,
    /// Prompt-cache marker syntax the endpoint accepts. Overrides the route default; both send
    /// `cache_control`, and `alibaba` skips tool definitions.
    #[serde(rename = "cacheFormat", skip_serializing_if = "Option::is_none")]
    pub cache_format: Option<CacheFormat>,
    #[serde(rename = "supportsThinkingBlockBinding", skip_serializing_if = "Option::is_none")]
    pub supports_thinking_block_binding: Option<bool>,
    #[serde(rename = "supportsEffortUpdates", skip_serializing_if = "Option::is_none")]
    pub supports_effort_updates: Option<bool>,
    /// Most inline images one request may carry. Endpoints with a hard per-request limit (many
    /// OpenAI-compatible gateways answer `400 too_many_images`) wedge a long session otherwise, so an
    /// unset value falls back to a conservative cap. Raise it for a provider that allows more.
    #[serde(rename = "maxImages", skip_serializing_if = "Option::is_none")]
    pub max_images: Option<u64>,
}

impl Decode for Compatibility {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Compatibility {
            reasoning_field: opt(o, "reasoningField")?,
            require_reasoning: opt(o, "requireReasoning")?,
            max_tokens_field: opt(o, "maxTokensField")?,
            require_finish_reason: opt(o, "requireFinishReason")?,
            require_assistant_after_tool: opt(o, "requireAssistantAfterTool")?,
            supports_prompt_cache_key: opt(o, "supportsPromptCacheKey")?,
            stream_usage: opt(o, "streamUsage")?,
            cache_format: opt(o, "cacheFormat")?,
            supports_thinking_block_binding: opt(o, "supportsThinkingBlockBinding")?,
            supports_effort_updates: opt(o, "supportsEffortUpdates")?,
            max_images: opt_with(o, "maxImages", non_negative_int)?,
        })
    }
}

/// `Provider.Compatibility`: provider defaults inherited by its models. Model-version features
/// (`supportsThinkingBlockBinding`, `supportsEffortUpdates`) stay model-only.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(transparent)]
pub struct ProviderCompatibility(pub Compatibility);

impl Decode for ProviderCompatibility {
    fn decode(value: &Value) -> Option<Self> {
        let mut decoded = Compatibility::decode(value)?;
        decoded.supports_thinking_block_binding = None;
        decoded.supports_effort_updates = None;
        Some(ProviderCompatibility(decoded))
    }
}

impl Compatibility {
    /// `{ ...self, ...other }` for defined fields.
    pub fn overlay(&mut self, other: &Compatibility) {
        macro_rules! o {
            ($($f:ident),*) => {$( if other.$f.is_some() { self.$f = other.$f.clone(); } )*};
        }
        o!(
            reasoning_field,
            require_reasoning,
            max_tokens_field,
            require_finish_reason,
            require_assistant_after_tool,
            supports_prompt_cache_key,
            stream_usage,
            cache_format,
            supports_thinking_block_binding,
            supports_effort_updates,
            max_images
        );
    }
}

/// Partial `Model.Capabilities` (`Config.Model.Capabilities`).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Capabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    /// Freeform tool input formats; unset falls back to the base model's, `[]` turns freeform off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freeform: Option<Vec<FreeformFormat>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Vec<String>>,
    /// Whether the model accepts a sampling temperature. Unknown when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Reasoning>,
}

impl Decode for Capabilities {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Capabilities {
            tools: opt(o, "tools")?,
            freeform: opt(o, "freeform")?,
            input: opt(o, "input")?,
            output: opt(o, "output")?,
            temperature: opt(o, "temperature")?,
            reasoning: opt(o, "reasoning")?,
        })
    }
}

/// `Config.Model.Reasoning.budget`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ReasoningBudget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
}

impl Decode for ReasoningBudget {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(ReasoningBudget { min: opt_with(o, "min", int)?, max: opt_with(o, "max", int)? })
    }
}

/// `Config.Model.Reasoning`: models.dev v2's `capabilities.reasoning`. OpenCode builds the model's
/// variants from it; no control means none.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Reasoning {
    Unsupported {
        supported: bool,
    },
    Supported {
        supported: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        toggle: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        effort: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        budget: Option<ReasoningBudget>,
    },
}

impl Decode for Reasoning {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        match o.get("supported")?.as_bool()? {
            false => Some(Reasoning::Unsupported { supported: false }),
            true => Some(Reasoning::Supported {
                supported: true,
                toggle: opt(o, "toggle")?,
                effort: opt(o, "effort")?,
                budget: opt(o, "budget")?,
            }),
        }
    }
}

/// `releaseDate`: `YYYY-MM-DD` or `YYYY-MM`.
fn release_date(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    let ok = match bytes.len() {
        7 => digits(0..4) && bytes[4] == b'-' && digits(5..7),
        10 => digits(0..4) && bytes[4] == b'-' && digits(5..7) && bytes[7] == b'-' && digits(8..10),
        _ => false,
    };
    ok.then(|| text.to_string())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Variant {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<VariantSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<JsonRecord>,
}

impl Decode for Variant {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Variant { id: req(o, "id")?, settings: opt(o, "settings")?, headers: opt(o, "headers")?, body: opt(o, "body")? })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CostTier {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub size: i64,
}

impl Decode for CostTier {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        literal(o.get("type")?, &["context"])?;
        Some(CostTier { kind: "context", size: req_with(o, "size", int)? })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct CostCache {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read: Option<Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write: Option<Number>,
}

impl Decode for CostCache {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(CostCache { read: opt_with(o, "read", finite)?, write: opt_with(o, "write", finite)? })
    }
}

/// USD per 1M tokens.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<CostTier>,
    pub input: Number,
    pub output: Number,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<CostCache>,
}

impl Decode for Cost {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Cost {
            tier: opt(o, "tier")?,
            input: req_with(o, "input", finite)?,
            output: req_with(o, "output", finite)?,
            cache: opt(o, "cache")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CostSetting {
    Single(Cost),
    Tiers(Vec<Cost>),
}

impl CostSetting {
    pub fn as_slice(&self) -> &[Cost] {
        match self {
            CostSetting::Single(c) => std::slice::from_ref(c),
            CostSetting::Tiers(c) => c,
        }
    }
}

impl Decode for CostSetting {
    fn decode(value: &Value) -> Option<Self> {
        if value.is_array() {
            return Decode::decode(value).map(CostSetting::Tiers);
        }
        Cost::decode(value).map(CostSetting::Single)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Limit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<i64>,
}

impl Decode for Limit {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Limit {
            context: opt_with(o, "context", int)?,
            input: opt_with(o, "input", int)?,
            output: opt_with(o, "output", int)?,
        })
    }
}

/// `Config.Model`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ProviderModel {
    #[serde(rename = "modelID", skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// `Model.Type`: `chat`, `decision`, `image`, `video` or any other string; unset means chat.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Release date as YYYY-MM-DD or YYYY-MM
    #[serde(rename = "releaseDate", skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<Compatibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<ModelSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<JsonRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variants: Option<Vec<Variant>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<CostSetting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limit>,
}

impl Decode for ProviderModel {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(ProviderModel {
            model_id: opt(o, "modelID")?,
            kind: opt(o, "type")?,
            family: opt(o, "family")?,
            name: opt(o, "name")?,
            release_date: opt_with(o, "releaseDate", release_date)?,
            compatibility: opt(o, "compatibility")?,
            package: opt(o, "package")?,
            settings: opt(o, "settings")?,
            headers: opt(o, "headers")?,
            body: opt(o, "body")?,
            capabilities: opt(o, "capabilities")?,
            variants: opt(o, "variants")?,
            cost: opt(o, "cost")?,
            disabled: opt(o, "disabled")?,
            limit: opt(o, "limit")?,
        })
    }
}

/// `Config.Provider`
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Provider {
    /// Provider ID to inherit the catalog definition from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Defaults for every model of this provider; model compatibility overrides individual fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<ProviderCompatibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<StringRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<JsonRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<IndexMap<String, ProviderModel>>,
}

impl Decode for Provider {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Provider {
            canonical: opt(o, "canonical")?,
            name: opt(o, "name")?,
            env: opt(o, "env")?,
            package: opt(o, "package")?,
            compatibility: opt(o, "compatibility")?,
            settings: opt(o, "settings")?,
            headers: opt(o, "headers")?,
            body: opt(o, "body")?,
            models: opt(o, "models")?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Experimental + policies
// ---------------------------------------------------------------------------------------------

/// `ConfigPolicy.Info`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Policy {
    pub action: PolicyAction,
    pub resource: String,
    pub effect: PolicyEffect,
}

impl Decode for Policy {
    /// `ConfigPolicy.Info`. Before `mcp.use`, `skill.use` and `plugin.use` existed, `integration.use` covered them
    /// with a resource prefix: every policy source decodes through here, so an `integration.use` statement whose
    /// resource is `mcp:…`, `skill:…` or `plugin:…` becomes the new action with the prefix stripped. A bare
    /// `integration.use` keeps its action.
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        let mut policy = Policy { action: req(o, "action")?, resource: req(o, "resource")?, effect: req(o, "effect")? };
        if policy.action == PolicyAction::IntegrationUse
            && let Some((prefix, rest)) = policy.resource.split_once(':')
        {
            let action = match prefix {
                "mcp" => Some(PolicyAction::McpUse),
                "skill" => Some(PolicyAction::SkillUse),
                "plugin" => Some(PolicyAction::PluginUse),
                _ => None,
            };
            if let Some(action) = action {
                policy = Policy { action, resource: rest.to_string(), effect: policy.effect };
            }
        }
        Some(policy)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Experimental {
    /// Deprecated: the built-in shell permission scanner is now always enabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portable_shell_scanner: Option<bool>,
    /// Deprecated: ignored because Code Mode always runs on the VM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codemode_vm: Option<bool>,
    /// Turn every feature flag on regardless of the build channel, like `RALLY_FLAGS=all`, except opt-in-only
    /// flags (see [`crate::flag`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_flags: Option<bool>,
    /// Flag: enable the experimental todowrite tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo: Option<bool>,
    /// Flag: store new session media once in a deduplicated blob table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_blob: Option<bool>,
    /// Flag: automations, prompts or Code Mode actions on a timer (accepted; not ported yet).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automations: Option<bool>,
    /// Flag: experimental artifacts backed by pluggable providers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<bool>,
    /// Flag: the experimental video generation API (accepted; not ported).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_generate: Option<bool>,
    /// Flag: OpenCode Console watches (`rally_core::console_watches`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub console_watches: Option<bool>,
    /// Flag: experimental MCP Events, a draft MCP extension (accepted; not ported).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_events: Option<bool>,
    /// Flag: load skills from MCP servers that offer the `io.modelcontextprotocol/skills` extension.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_skills: Option<bool>,
    /// Opt-in-only flag: the full Code Mode work in progress (accepted; not ported).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_codemode: Option<bool>,
    /// Deprecated: use experimental.automations (read as its old name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<bool>,
    /// Write each assistant part as its own session_part row instead of rewriting the whole message on every event.
    /// Defaults to false (read where an event projects: the session's location).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_rows: Option<bool>,
    /// Settings for the experimental_image_generate tool: `false` turns the tool off, `{model}` sets its preferred
    /// model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_generate: Option<ImageGenerate>,
    /// Maximum subagent nesting depth. Defaults to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_depth: Option<u64>,
    /// Maximum number of live subagents across one caller's whole tree. Defaults to 8.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_max_active: Option<u64>,
    /// Reject `write` / `edit` / `patch` on a path another subagent has claimed. Off by default:
    /// a claim is a published intention, not a lock, and a hard failure mid-rewrite is worse than a
    /// readable warning unless the user opts in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_claim_enforce: Option<bool>,
    /// Default TTL in milliseconds for a subagent path claim. Defaults to 600000 (10 minutes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_claim_ttl_ms: Option<u64>,
    /// Refuse a team spawn on a trivially small task: a second-or-later child of the same task is only
    /// spawned when triage says the task warrants helpers. On by default; a first child is never refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_triage: Option<bool>,
    /// HO-33: without measured data, pick the cheapest eligible ladder rung instead of the parent.
    /// Off by default. Maps to `ladder::SelectionPolicy::default_rung`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_default_rung: Option<bool>,
    /// Hard bound on the models a `subagent` may be spawned on. An entry is a model
    /// (`"providerID/modelID"`) or a provider prefix (`"providerID/"`, every model of that provider); a
    /// model outside the list is refused. Empty or unset means any model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_models: Option<Vec<String>>,
    /// Explicit per-parent ladder override: model strings keyed by the parent's `"providerID/modelID"`,
    /// each a cheapest-first list of models the children may take. Unset means the built-in ladder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_ladders: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// Parent directory for task worktrees (phase D). Takes precedence over `worktree.directory`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_parent: Option<String>,
    /// How long a location can go without session activity before its services are unloaded
    /// (accepted; rally never unloads idle locations).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location_idle_timeout: Option<IdleTimeout>,
    /// Deprecated: use top-level policies. Ordered policies controlling access to configured resources.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policies: Option<Vec<Policy>>,
}

/// `experimental.subagent_ladders`: a record of model lists keyed by the parent's `"providerID/modelID"`,
/// decoded through the record impl and kept sorted.
pub(crate) fn ladder_map(value: &Value) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    IndexMap::<String, Vec<String>>::decode(value)?.into_iter().collect::<std::collections::BTreeMap<_, _>>().into()
}

impl Experimental {
    /// The value of a flag of the registry, or of a flag's old name (`experimental.<key>`).
    pub fn flag(&self, key: &str) -> Option<bool> {
        match key {
            "todo" => self.todo,
            "media_blob" => self.media_blob,
            "automations" => self.automations,
            "artifacts" => self.artifacts,
            "video_generate" => self.video_generate,
            "console_watches" => self.console_watches,
            "mcp_events" => self.mcp_events,
            "mcp_skills" => self.mcp_skills,
            "full_codemode" => self.full_codemode,
            "schedules" => self.schedules,
            _ => None,
        }
    }
}

impl Decode for Experimental {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Experimental {
            portable_shell_scanner: opt(o, "portable_shell_scanner")?,
            codemode_vm: opt(o, "codemode_vm")?,
            all_flags: opt(o, "all_flags")?,
            todo: opt(o, "todo")?,
            media_blob: opt(o, "media_blob")?,
            automations: opt(o, "automations")?,
            artifacts: opt(o, "artifacts")?,
            video_generate: opt(o, "video_generate")?,
            console_watches: opt(o, "console_watches")?,
            mcp_events: opt(o, "mcp_events")?,
            mcp_skills: opt(o, "mcp_skills")?,
            full_codemode: opt(o, "full_codemode")?,
            schedules: opt(o, "schedules")?,
            part_rows: opt(o, "part_rows")?,
            image_generate: opt(o, "image_generate")?,
            subagent_depth: opt_with(o, "subagent_depth", non_negative_int)?,
            subagent_max_active: opt_with(o, "subagent_max_active", non_negative_int)?,
            subagent_claim_enforce: opt(o, "subagent_claim_enforce")?,
            subagent_claim_ttl_ms: opt_with(o, "subagent_claim_ttl_ms", non_negative_int)?,
            subagent_triage: opt(o, "subagent_triage")?,
            subagent_default_rung: opt(o, "subagent_default_rung")?,
            subagent_models: opt(o, "subagent_models")?,
            subagent_ladders: opt_with(o, "subagent_ladders", ladder_map)?,
            worktree_parent: opt(o, "worktree_parent")?,
            location_idle_timeout: opt(o, "location_idle_timeout")?,
            policies: opt(o, "policies")?,
        })
    }
}

/// `experimental.image_generate`: `boolean | {model?: Config.ModelSelection}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ImageGenerate {
    Enabled(bool),
    Settings {
        /// Default model for the tool when the agent doesn't choose one, as providerID/modelID.
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<ModelSelection>,
    },
}

impl Decode for ImageGenerate {
    fn decode(value: &Value) -> Option<Self> {
        if let Value::Bool(b) = value {
            return Some(ImageGenerate::Enabled(*b));
        }
        let o = record(value)?;
        Some(ImageGenerate::Settings { model: opt(o, "model")? })
    }
}

/// `Schema.Union([Schema.DurationFromString, Schema.Literal(false)])`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(untagged)]
pub enum IdleTimeout {
    Never(bool),
    After(Duration),
}

impl Decode for IdleTimeout {
    fn decode(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(false) => Some(IdleTimeout::Never(false)),
            _ => Duration::decode(value).map(IdleTimeout::After),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Info
// ---------------------------------------------------------------------------------------------

/// `Config.Info` — one canonical location configuration document.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Info {
    /// JSON schema reference for configuration validation
    #[serde(rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Default shell to use for terminal and shell tool execution
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Default model to use when no session or agent model is selected
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSelection>,
    /// Default primary agent to use when no session agent is selected
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
    /// Model choices that are not the session's own (`models.utility.<role>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Models>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdatePolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<Share>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enterprise: Option<Enterprise>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fleet: Option<Fleet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// IANA time zone for schedules, e.g. America/Los_Angeles. Defaults to the server's local zone
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Ruleset>,
    /// Ordered policies controlling access to providers, tools, and integrations
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policies: Option<Vec<Policy>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<IndexMap<String, Agent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watcher: Option<Watcher>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatter: Option<Formatter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lsp: Option<Lsp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_output: Option<ToolOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<Telemetry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<Team>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<Memory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub knowledge: Option<Knowledge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Mcp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<Compaction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Tools>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_lifecycle: Option<SkillLifecycle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Handoff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_map: Option<RepoMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<IndexMap<String, Command>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<InstructionsConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<IndexMap<String, Reference>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub websearch: Option<WebSearch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Vec<Plugin>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warming: Option<Warming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub providers: Option<IndexMap<String, Provider>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Experimental>,
}

impl Decode for Info {
    fn decode(value: &Value) -> Option<Self> {
        let o = record(value)?;
        Some(Info {
            schema: opt(o, "$schema")?,
            shell: opt(o, "shell")?,
            model: opt(o, "model")?,
            default_agent: opt(o, "default_agent")?,
            models: opt(o, "models")?,
            update: opt(o, "update")?,
            share: opt(o, "share")?,
            enterprise: opt(o, "enterprise")?,
            fleet: opt(o, "fleet")?,
            username: opt(o, "username")?,
            timezone: opt(o, "timezone")?,
            permissions: opt(o, "permissions")?,
            policies: opt(o, "policies")?,
            agents: opt(o, "agents")?,
            snapshots: opt(o, "snapshots")?,
            watcher: opt(o, "watcher")?,
            formatter: opt(o, "formatter")?,
            lsp: opt(o, "lsp")?,
            media: opt(o, "media")?,
            tool_output: opt(o, "tool_output")?,
            telemetry: opt(o, "telemetry")?,
            team: opt(o, "team")?,
            memory: opt(o, "memory")?,
            knowledge: opt(o, "knowledge")?,
            mcp: opt(o, "mcp")?,
            compaction: opt(o, "compaction")?,
            context: opt(o, "context")?,
            tools: opt(o, "tools")?,
            skills: opt(o, "skills")?,
            skill_lifecycle: opt(o, "skill_lifecycle")?,
            handoff: opt(o, "handoff")?,
            repo_map: opt(o, "repo_map")?,
            commands: opt(o, "commands")?,
            instructions: opt(o, "instructions")?,
            references: opt(o, "references")?,
            websearch: opt(o, "websearch")?,
            plugins: opt(o, "plugins")?,
            worktree: opt(o, "worktree")?,
            warming: opt(o, "warming")?,
            providers: opt(o, "providers")?,
            experimental: opt(o, "experimental")?,
        })
    }
}

impl Info {
    /// Decode a canonical document (`Schema.decodeUnknownOption(Info, …)`).
    pub fn from_value(value: &Value) -> Option<Info> {
        Info::decode(value)
    }
    /// Encode to canonical JSON (`Schema.encode(Info)`).
    pub fn to_value(&self) -> Value {
        crate::decode::encode(self)
    }
}

deserialize_via_decode!(
    Info,
    ModelSelection,
    Agent,
    Command,
    Provider,
    ProviderModel,
    McpServer,
    McpTimeout,
    Reference,
    Plugin,
    Policy,
    Warming,
    Duration,
    Formatter,
    Lsp,
    WebSearch,
    Compaction,
    Media,
    ToolOutput,
    Worktree,
    Experimental,
    IdleTimeout,
    Settings,
);

/// `Config.Patch`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Patch {
    pub shell: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------------------------

/// The integration connection that delivered a config document (`ConfigIntegration.Document`), such as the
/// OpenCode Console's workspace config. Its providers authenticate with, and only exist for, that connection,
/// and its policies are those of the organization behind it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IntegrationSource {
    #[serde(rename = "integrationID")]
    pub integration_id: String,
    /// `Connection.Info`: `{type: "credential", id, label, method}` or `{type: "env", name}`.
    pub connection: Value,
    /// Organization behind the connection, named in denials by the document's policies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    /// The account of the connection's stored credential (`ManagedPolicy.account`: `metadata.orgID`, else
    /// `metadata.accountID`), which `integration.use` names as `<integration>#<account>`. Not serialized.
    #[serde(skip)]
    pub account: Option<String>,
}

impl IntegrationSource {
    /// `IntegrationConnection.key(connection)`: `credential:<id>` or `env:<name>`.
    pub fn connection_key(&self) -> Option<String> {
        let c = self.connection.as_object()?;
        match c.get("type")?.as_str()? {
            "credential" => Some(format!("credential:{}", c.get("id")?.as_str()?)),
            "env" => Some(format!("env:{}", c.get("name")?.as_str()?)),
            _ => None,
        }
    }
}

/// `Config.Entry`: lowest priority first.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Entry {
    /// One parsed + normalized config document; `path` is absent for virtual sources.
    Document {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
        info: Info,
        /// Set on a document an integration connection contributes (`ConfigIntegration.Document`).
        #[serde(flatten)]
        integration: Option<IntegrationSource>,
        /// The well-known origin that delivered the document (`ConfigIntegration.WellKnownDocument`): its
        /// `integrationID`, which `integration.use` decides the providers it defines by.
        #[serde(rename = "integrationID", skip_serializing_if = "Option::is_none")]
        wellknown: Option<String>,
    },
    /// A config root directory scanned for Markdown agents/commands, plugins and skills.
    Directory { path: PathBuf },
}

impl Entry {
    pub fn document(path: Option<PathBuf>, info: Info) -> Entry {
        Entry::Document { path, info, integration: None, wellknown: None }
    }
    /// The origin of a well-known document.
    pub fn wellknown(&self) -> Option<&str> {
        match self {
            Entry::Document { wellknown, .. } => wellknown.as_deref(),
            Entry::Directory { .. } => None,
        }
    }
    /// The integration connection behind an integration document.
    pub fn integration(&self) -> Option<&IntegrationSource> {
        match self {
            Entry::Document { integration, .. } => integration.as_ref(),
            Entry::Directory { .. } => None,
        }
    }
    pub fn info(&self) -> Option<&Info> {
        match self {
            Entry::Document { info, .. } => Some(info),
            Entry::Directory { .. } => None,
        }
    }
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Entry::Document { path, .. } => path.as_ref(),
            Entry::Directory { path } => Some(path),
        }
    }
    pub fn directory(&self) -> Option<&PathBuf> {
        match self {
            Entry::Directory { path } => Some(path),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        let o = value.as_object().ok_or_else(|| serde::de::Error::custom("invalid Config.Entry"))?;
        match o.get("type").and_then(Value::as_str) {
            Some("document") => {
                let path = match o.get("path") {
                    None => None,
                    Some(Value::String(s)) => Some(PathBuf::from(s)),
                    Some(_) => return Err(serde::de::Error::custom("invalid Config.Document path")),
                };
                let info = o
                    .get("info")
                    .and_then(Info::decode)
                    .ok_or_else(|| serde::de::Error::custom("invalid Config.Info"))?;
                let integration = match (o.get("integrationID").and_then(Value::as_str), o.get("connection")) {
                    (Some(id), Some(connection)) => Some(IntegrationSource {
                        integration_id: id.to_string(),
                        connection: connection.clone(),
                        organization: o.get("organization").and_then(Value::as_str).map(String::from),
                        account: None,
                    }),
                    _ => None,
                };
                let wellknown = match (o.get("integrationID").and_then(Value::as_str), o.get("connection")) {
                    (Some(id), None) => Some(id.to_string()),
                    _ => None,
                };
                Ok(Entry::Document { path, info, integration, wellknown })
            }
            Some("directory") => {
                let path = o
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| serde::de::Error::custom("invalid Config.Directory path"))?;
                Ok(Entry::Directory { path: PathBuf::from(path) })
            }
            _ => Err(serde::de::Error::custom("invalid Config.Entry")),
        }
    }
}

/// `Config.Event.Updated` type string.
pub const EVENT_UPDATED: &str = "config.updated";

#[cfg(test)]
mod budget_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn instructions_accepts_the_legacy_list_and_the_budget_object() {
        let list = json!(["AGENTS.md", "docs/style.md"]);
        let decoded = InstructionsConfig::decode(&list).unwrap();
        assert_eq!(decoded.entries, vec!["AGENTS.md", "docs/style.md"]);
        assert!(decoded.budget.is_none());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), list, "the list form round-trips unchanged");

        let object = json!({
            "entries": ["AGENTS.md"],
            "budget": { "agents_md": { "limit": 4096, "unit": "chars", "strategy": "head_tail" } }
        });
        let decoded = InstructionsConfig::decode(&object).unwrap();
        assert_eq!(decoded.entries, vec!["AGENTS.md"]);
        let budget = decoded.budget.as_ref().unwrap().agents_md.as_ref().unwrap();
        assert_eq!((budget.limit, budget.unit(), budget.strategy()), (4096, InstructionBudgetUnit::Chars, InstructionBudgetStrategy::HeadTail));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), object);
    }

    #[test]
    fn a_declared_budget_is_required_to_be_positive_and_typed() {
        let budget = |v: Value| InstructionBudget::decode(&v);
        assert!(budget(json!({ "limit": 100 })).is_some());
        assert!(budget(json!({ "limit": 0 })).is_none(), "zero would erase the source");
        assert!(budget(json!({})).is_none(), "limit is required");
        assert!(budget(json!({ "limit": 10, "unit": "pages" })).is_none());
        assert!(budget(json!({ "limit": 10, "strategy": "drop_everything" })).is_none());
    }

    #[test]
    fn no_budget_means_no_cap() {
        let budgets = InstructionBudgetConfig::default();
        assert!(budgets.is_empty());
        assert!(budgets.get(INSTRUCTION_SOURCE_AGENTS_MD).is_none());
    }

    #[test]
    fn head_tail_is_bounded_marked_and_deterministic() {
        let budget = InstructionBudget {
            limit: 200,
            unit: Some(InstructionBudgetUnit::Chars),
            strategy: Some(InstructionBudgetStrategy::HeadTail),
        };
        let text = "abcdefghij".repeat(100);
        let out = budget.apply(INSTRUCTION_SOURCE_AGENTS_MD, "/p/AGENTS.md", &text, "Read the full file.");
        assert!(out.text.chars().count() <= 200, "{} chars", out.text.chars().count());
        assert!(out.text.contains("instructions.budget.agents_md"));
        assert!(out.text.contains("/p/AGENTS.md"));
        assert!(out.text.contains("chars omitted"));
        assert!(out.text.starts_with("abcd"), "keeps the head");
        assert!(out.text.ends_with("efghij"), "keeps a tail");
        let t = out.truncation.unwrap();
        assert_eq!((t.original, t.omitted, t.refused), (1000, 1000 - t.kept, false));
        let again = budget.apply(INSTRUCTION_SOURCE_AGENTS_MD, "/p/AGENTS.md", &text, "Read the full file.");
        assert_eq!(out.text, again.text);
    }

    #[test]
    fn the_error_strategy_refuses_instead_of_cutting() {
        let budget = InstructionBudget {
            limit: 10,
            unit: Some(InstructionBudgetUnit::Chars),
            strategy: Some(InstructionBudgetStrategy::Error),
        };
        let out = budget.apply(INSTRUCTION_SOURCE_SKILL_DESCRIPTION, "deploy", "0123456789abcdef", "Load the skill.");
        let t = out.truncation.unwrap();
        assert!(t.refused);
        assert!(out.text.contains("exceeds the 10 chars limit"));
        assert!(!out.text.contains("0123456789abcdef"));
    }

    #[test]
    fn a_token_budget_uses_the_harness_estimate() {
        let budget = InstructionBudget { limit: 10, unit: Some(InstructionBudgetUnit::Tokens), strategy: None };
        let out = budget.apply(INSTRUCTION_SOURCE_MCP_INSTRUCTIONS, "alpha", &"word ".repeat(500), "See the server.");
        assert!(instruction_units(&out.text, InstructionBudgetUnit::Tokens) <= 10);
    }

    #[test]
    fn skill_lifecycle_defaults_keep_todays_behaviour() {
        let lifecycle = SkillLifecycle::default();
        assert_eq!(lifecycle.trust(), SkillTrustPolicy::Ask);
        assert!(!lifecycle.effectiveness(), "no ledger unless the user opts in");
        assert!(lifecycle.trusted_dirs().is_empty());
        assert!(lifecycle.reattach.is_none());
        assert!(lifecycle.stale_after_days.is_none());
    }

    #[test]
    fn skill_lifecycle_decodes_and_reattach_uses_the_documented_defaults() {
        let lifecycle = SkillLifecycle::decode(&json!({
            "reattach": { "per_skill": 1000 },
            "trust": "deny",
            "trusted_dirs": ["/work/project"],
            "effectiveness": true,
            "stale_after_days": 30
        }))
        .unwrap();
        assert_eq!(lifecycle.trust(), SkillTrustPolicy::Deny);
        assert!(lifecycle.effectiveness());
        assert_eq!(lifecycle.trusted_dirs(), ["/work/project"]);
        assert_eq!(lifecycle.stale_after_days, Some(30));
        let reattach = lifecycle.reattach.unwrap();
        assert_eq!(reattach.per_skill(), 1000);
        assert_eq!(reattach.total(), ReattachBudget::DEFAULT_TOTAL);
        assert_eq!(reattach.unit(), InstructionBudgetUnit::Tokens);
        assert!(SkillLifecycle::decode(&json!({ "trust": "maybe" })).is_none());
    }
}

#[cfg(test)]
mod integration_key_tests {
    use super::*;
    use serde_json::json;

    /// The rollback keys that have delivered code behind them decode from the main config.
    #[test]
    fn compaction_handoff_and_rung_keys_decode() {
        let info = Info::decode(&json!({
            "compaction": {
                "checkpoint_schema": false,
                "reload_contract": false,
                "prune_tool_results": false,
                "precompute": "legacy"
            },
            "handoff": { "enabled": false },
            "experimental": { "subagent_default_rung": true }
        }))
        .unwrap();
        let c = info.compaction.unwrap();
        assert_eq!(c.checkpoint_schema, Some(false));
        assert_eq!(c.reload_contract, Some(false));
        assert_eq!(c.prune_tool_results, Some(false));
        assert_eq!(c.precompute, Some(CompactionPrecompute::Legacy));
        assert_eq!(info.handoff.unwrap().enabled, Some(false));
        assert_eq!(info.experimental.unwrap().subagent_default_rung, Some(true));
    }
}
