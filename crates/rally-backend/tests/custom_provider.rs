//! A provider declared in rally's own global config becomes a connectable integration, and connecting
//! it stores a credential the catalog then resolves. This is the path a custom OpenAI-compatible
//! provider (for example `100milionseek`) takes: rally reads `<config>/opencode.json`, never
//! opencode's own directory.

mod common;

use common::*;
use serde_json::{Value, json};

/// Write `<config>/opencode.json` with one custom provider.
fn write_provider_config(h: &Harness) {
    let config = h.app.global.config.clone();
    std::fs::create_dir_all(&config).unwrap();
    let text = json!({
        "$schema": "https://opencode.ai/config.json",
        "providers": {
            "customseek": {
                "name": "CustomSeek",
                "env": ["CUSTOMSEEK_API_KEY"],
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": { "baseURL": "https://customseek.test/v1" },
                "models": { "chat-pro": { "name": "Chat Pro", "limit": { "context": 198000, "output": 65536 } } }
            }
        }
    });
    std::fs::write(config.join("opencode.json"), serde_json::to_string_pretty(&text).unwrap()).unwrap();
}

fn ids(list: &[Value]) -> Vec<String> {
    list.iter().map(|i| i["id"].as_str().unwrap_or_default().to_string()).collect()
}

#[tokio::test]
async fn a_configured_provider_is_listed_with_a_key_method_and_connects() {
    let h = harness();
    write_provider_config(&h);
    let r = h.get("/api/location/reload").await;
    assert!(r.status.is_client_error() || r.status.is_success(), "{:?}", String::from_utf8_lossy(&r.body));
    let r = h.req("POST", "/api/location/reload", None).await;
    assert_eq!(r.status, 204, "{:?}", String::from_utf8_lossy(&r.body));

    let list = h.get("/api/integration").await;
    assert_eq!(list.status, 200, "{:?}", String::from_utf8_lossy(&list.body));
    let data = list.json()["data"].as_array().cloned().unwrap_or_default();
    assert!(ids(&data).contains(&"customseek".to_string()), "integrations: {:?}", ids(&data));
    let info = data.iter().find(|i| i["id"] == "customseek").unwrap();
    assert_eq!(info["name"], json!("CustomSeek"));
    let types: Vec<String> = info["methods"].as_array().unwrap().iter().map(|m| m["type"].as_str().unwrap_or_default().to_string()).collect();
    assert!(types.contains(&"key".to_string()), "methods: {types:?}");

    // Connecting the key stores a credential and makes the provider usable.
    let r = h.post("/api/integration/customseek/connect/key", json!({"key": "sk-test"})).await;
    assert_eq!(r.status, 204, "{:?}", String::from_utf8_lossy(&r.body));
    let creds = h.get("/api/credential").await.json();
    let stored = creds["data"].as_array().unwrap().iter().find(|c| c["integrationID"] == "customseek");
    assert!(stored.is_some(), "{creds}");
    let providers = h.get("/api/provider").await.json();
    let providers: Vec<String> = providers["data"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap_or_default().to_string()).collect();
    assert!(providers.contains(&"customseek".to_string()), "{providers:?}");
}
