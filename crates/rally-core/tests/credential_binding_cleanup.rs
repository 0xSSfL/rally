//! Removing a credential also removes the session bindings that name it, in the same
//! transaction: a session must never keep a binding to an account that is gone.

use rally_ai::credentials::store::{CreateCredential, CredentialStore};
use rally_ai::credentials::CredentialValue;
use rally_core::bus::Bus;
use rally_core::models::DbCredentials;
use serde_json::{json, Value};

fn binding_key(session: &str, integration: &str) -> String {
    format!("credential-binding:{}", json!([session, integration]))
}

async fn create(store: &DbCredentials, integration: &str, label: &str, key: &str) -> rally_ai::credentials::Credential {
    let mut input = CreateCredential::new(integration, CredentialValue::key(key));
    input.label = Some(label.into());
    store.create(input).await.unwrap()
}

#[tokio::test]
async fn removing_a_credential_clears_its_bindings_and_leaves_other_integrations_alone() {
    let db = rally_storage::Database::memory().unwrap();
    let store = DbCredentials::new(db.clone(), Bus::new(db.clone()));
    let kh = create(&store, "hms", "OpenAI KH", "key-kh").await;
    let so = create(&store, "hms", "OpenAI So", "key-so").await;

    // The `{id,label}` form names the credential being removed.
    db.kv_set(&binding_key("ses_kh", "hms"), &json!({"id": kh.id, "label": "OpenAI KH"})).unwrap();
    // A binding to another credential of the same integration stays.
    db.kv_set(&binding_key("ses_so", "hms"), &json!({"id": so.id, "label": "OpenAI So"})).unwrap();
    // A legacy bare-label row of the same integration and label names the same account: removed too.
    db.kv_set(&binding_key("ses_legacy", "hms"), &Value::String("OpenAI KH".into())).unwrap();
    // The same label under another integration is a different account: kept.
    db.kv_set(&binding_key("ses_other", "anthropic"), &Value::String("OpenAI KH".into())).unwrap();
    // The migration marker shares the prefix but is not a binding.
    db.kv_set("credential-binding-migration:v1", &Value::Bool(true)).unwrap();

    store.remove(&kh.id).await.unwrap();

    assert_eq!(db.kv_get(&binding_key("ses_kh", "hms")).unwrap(), None, "the id binding is gone");
    assert_eq!(db.kv_get(&binding_key("ses_legacy", "hms")).unwrap(), None, "the legacy label binding is gone");
    assert_eq!(
        db.kv_get(&binding_key("ses_so", "hms")).unwrap(),
        Some(json!({"id": so.id, "label": "OpenAI So"})),
        "another credential's binding is untouched"
    );
    assert_eq!(
        db.kv_get(&binding_key("ses_other", "anthropic")).unwrap(),
        Some(Value::String("OpenAI KH".into())),
        "the same label under another integration is another account"
    );
    assert_eq!(db.kv_get("credential-binding-migration:v1").unwrap(), Some(Value::Bool(true)));
}
