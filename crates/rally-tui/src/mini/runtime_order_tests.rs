//! The footer's account label must not depend on message order. In the real boot the model catalog
//! (`Msg::Models`, which rebuilds the label) can arrive before the session (`Msg::Session`, which
//! carries `SessionInfo.account`); with neither order may the rendered label lose the account.

use super::*;
use super::test_support::runtime;

fn provider() -> RunProvider {
    let mut models = indexmap::IndexMap::new();
    models.insert(
        "gpt-5".into(),
        RunProviderModel { name: Some("GPT-5".into()), variants: vec!["high".into()], ..Default::default() },
    );
    RunProvider {
        id: "openai".into(),
        name: "OpenAI".into(),
        models,
        accounts: vec![
            RunAccount { id: "cred_so".into(), label: "OpenAI So".into(), active: true },
            RunAccount { id: "cred_kh".into(), label: "OpenAI KH".into(), active: false },
        ],
    }
}

fn resolved(account: Option<&str>, model: bool) -> Resolved {
    Resolved {
        session: crate::api::types::SessionInfo {
            id: "ses_order".into(),
            account: account.map(|label| crate::api::types::SessionAccount {
                integration: "openai".into(),
                label: label.into(),
                credential_id: Some("cred_kh".into()),
                missing: false,
            }),
            ..Default::default()
        },
        location: "/work/proj".into(),
        model: model.then(|| ModelSel { provider_id: "openai".into(), model_id: "gpt-5".into() }),
        variant: model.then(|| "high".into()),
        agent: Some("build".into()),
        resume: false,
    }
}

/// The footer's model-label state after `f` ran.
fn label(f: impl FnOnce(&mut Runtime)) -> String {
    let (mut rt, _rx) = runtime();
    f(&mut rt);
    rt.footer.state.model.clone()
}

#[test]
fn the_account_survives_the_models_arriving_before_the_session() {
    // The order seen in a real boot: the catalog is cached, so `Msg::Models` lands first and renders
    // the label account-less; `Msg::Session` must then put the account back.
    let models_first = label(|rt| {
        rt.on_msg(Msg::Models(vec![provider()]));
        rt.on_msg(Msg::Session(Ok(resolved(Some("OpenAI KH"), true))));
    });
    assert!(models_first.contains(" · OpenAI KH"), "models before session: {models_first:?}");

    // A cold boot may deliver the session first; the catalog refresh must keep the account.
    let session_first = label(|rt| {
        rt.on_msg(Msg::Session(Ok(resolved(Some("OpenAI KH"), true))));
        rt.on_msg(Msg::Models(vec![provider()]));
    });
    assert!(session_first.contains(" · OpenAI KH"), "session before models: {session_first:?}");

    // The exact shape, account between the provider and the variant.
    assert_eq!(models_first, "GPT-5 · OpenAI · OpenAI KH · high");
    assert_eq!(session_first, models_first);
}

#[test]
fn the_label_refreshes_without_a_catalog_and_stays_account_less_when_unbound() {
    // No `Msg::Models`: the label is rebuilt from the session's model alone.
    let no_catalog = label(|rt| rt.on_msg(Msg::Session(Ok(resolved(Some("OpenAI KH"), true)))));
    assert!(no_catalog.contains(" · OpenAI KH"), "{no_catalog:?}");

    // A session message that clears the account clears the label segment too.
    let cleared = label(|rt| {
        rt.on_msg(Msg::Session(Ok(resolved(Some("OpenAI KH"), true))));
        rt.on_msg(Msg::Session(Ok(resolved(None, true))));
    });
    assert!(!cleared.contains("OpenAI KH"), "unbound after a bound session: {cleared:?}");
    assert!(cleared.ends_with(" · high"), "{cleared:?}");

    // An unbound session renders exactly the pre-account label.
    let unbound = label(|rt| {
        rt.on_msg(Msg::Models(vec![provider()]));
        rt.on_msg(Msg::Session(Ok(resolved(None, true))));
    });
    assert_eq!(unbound, "GPT-5 · OpenAI · high");
}

#[test]
fn a_new_session_takes_its_account_and_keeps_the_model_and_variant_it_was_given() {
    let (mut rt, _rx) = runtime();
    rt.on_msg(Msg::Models(vec![provider()]));
    // `/new` carries the current model and variant; the account comes from the created row.
    let mut r = resolved(Some("OpenAI So"), true);
    r.variant = Some("high".into());
    rt.on_msg(Msg::NewSession(Ok(r)));
    assert!(rt.footer.state.model.contains(" · OpenAI So"), "new session label: {:?}", rt.footer.state.model);
    assert!(rt.footer.state.model.ends_with(" · high"), "new session keeps its variant: {:?}", rt.footer.state.model);
    assert_eq!(rt.variant.as_deref(), Some("high"));
}
