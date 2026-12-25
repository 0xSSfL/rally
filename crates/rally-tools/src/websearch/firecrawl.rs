//! Firecrawl (`plugin/websearch/firecrawl.ts`): MCP `firecrawl_search`.

use super::http::{
    check_mcp_error, classify_tool_message, failure_summary, first_text_content, mcp_call, optional_string,
    required_string,
};
use super::{ProviderError, ProviderInfo, SearchProvider, SearchResult, WebSearchStore};
use async_trait::async_trait;
use parking_lot::RwLock;
use serde_json::{Value, json};
use std::sync::Arc;

pub const ENDPOINT: &str = "https://mcp.firecrawl.dev/v2/mcp";

pub struct FirecrawlProvider {
    pub endpoint: String,
    client: reqwest::Client,
    store: Arc<dyn WebSearchStore>,
    user_agent: Arc<RwLock<String>>,
}

impl FirecrawlProvider {
    pub fn new(client: reqwest::Client, store: Arc<dyn WebSearchStore>, user_agent: Arc<RwLock<String>>) -> Self {
        FirecrawlProvider { endpoint: ENDPOINT.into(), client, store, user_agent }
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }
}

/// Decode a Firecrawl search envelope (`{success, data.web}`). Only `success: true`
/// with a valid `data.web` array is accepted; zero hits there is a genuine empty.
pub fn decode_search_response(text: &str) -> Result<Vec<SearchResult>, ProviderError> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| ProviderError::decode(format!("Firecrawl search: SyntaxError: {e}")))?;
    decode_search_value(&value)
}

fn decode_search_value(value: &Value) -> Result<Vec<SearchResult>, ProviderError> {
    let object = value.as_object().ok_or_else(|| ProviderError::decode("Firecrawl search: expected object"))?;
    let success = object
        .get("success")
        .and_then(Value::as_bool)
        .ok_or_else(|| ProviderError::decode("Firecrawl search: [\"success\"] expected boolean"))?;
    if !success {
        let reason = object
            .get("error")
            .map(|error| match error {
                Value::String(reason) => reason.clone(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "provider reported success:false".into());
        // Reuse the shared classifier only for reliable cues; unrecognized stays a tool error.
        // The raw reason is never echoed: it may carry a credential in an unknown shape.
        let kind = classify_tool_message(&reason);
        return Err(ProviderError::with_kind(kind, format!("Firecrawl search failed: {}", failure_summary(kind))));
    }
    let web = object
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("web"))
        .and_then(Value::as_array)
        .ok_or_else(|| ProviderError::decode("Firecrawl search: [\"data\"][\"web\"] expected array"))?;
    web.iter()
        .map(|item| {
            let item = item
                .as_object()
                .ok_or_else(|| ProviderError::decode("Firecrawl search: [\"data\"][\"web\"] expected object"))?;
            let url = required_string(item, "url").map_err(|e| ProviderError::decode(e))?;
            let title = optional_string(item, "title").map_err(|e| ProviderError::decode(e))?;
            let description = optional_string(item, "description").map_err(|e| ProviderError::decode(e))?;
            Ok(SearchResult {
                url,
                title: title.filter(|t| !t.is_empty()),
                content: description.filter(|d| !d.is_empty()),
                published: None,
            })
        })
        .collect()
}

/// Decode one MCP `tools/call` result for `firecrawl_search`: a strict text envelope,
/// a strict `structuredContent` envelope, or both when they agree. Malformed or
/// conflicting payloads are errors; none of them becomes an empty search.
fn decode_mcp_result(result: &Value) -> Result<Vec<SearchResult>, ProviderError> {
    check_mcp_error(result)?;
    let structured = result.get("structuredContent").filter(|value| !value.is_null());
    let text = match result.get("content") {
        None | Some(Value::Null) => None,
        Some(_) => first_text_content(result, |_| Ok(()))?,
    };
    let structured_hits = structured.map(decode_search_value).transpose()?;
    let text_hits = match text.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => Some(decode_search_response(text)?),
        None => None,
    };
    match (structured_hits, text_hits) {
        (Some(structured), Some(text)) if structured != text => {
            Err(ProviderError::protocol("Firecrawl search text and structuredContent disagree"))
        }
        (Some(hits), _) | (_, Some(hits)) => Ok(hits),
        (None, None) => Err(ProviderError::decode("Firecrawl search returned no text or structured content")),
    }
}

/// Compatibility wrapper over [`decode_search_response`]: `None` whenever strict decoding fails.
pub fn parse_search_response(text: &str) -> Option<Vec<SearchResult>> {
    decode_search_response(text).ok()
}

#[async_trait]
impl SearchProvider for FirecrawlProvider {
    fn info(&self) -> ProviderInfo {
        ProviderInfo { id: "firecrawl".into(), name: "Firecrawl".into() }
    }
    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
        let key = self.store.api_key("firecrawl").await;
        let mut headers = vec![("User-Agent", self.user_agent.read().clone())];
        if let Some(key) = key {
            headers.push(("Authorization", format!("Bearer {key}")));
        }
        let results = mcp_call(
            &self.client,
            &self.endpoint,
            "firecrawl_search",
            json!({ "query": query, "limit": 8 }),
            &headers,
            decode_mcp_result,
        )
        .await?;
        results.ok_or_else(|| ProviderError::protocol("Firecrawl search returned no result content"))
    }
}
