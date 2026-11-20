mod app_context;
pub mod environment;
pub mod keybind;
mod session_context;

pub use app_context::{
    AppContext, LspConnectionStatus, LspStatus, McpConnectionStatus, McpServerStatus,
    MessageDensity, ModelInfo, ProviderInfo, SidebarMode,
};
pub use environment::{local_machine, parse_ssh_config, EnvironmentContext, Machine};
pub use keybind::{Keybind, KeybindRegistry};
pub use session_context::{
    DiffEntry, Message, MessagePart, MessageRole, RevertInfo, Session, SessionContext,
    SessionStatus, TodoItem, TodoStatus, TokenUsage,
};
