//! `question` (`core/src/tool/plugin/question.ts`).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::host::{FormField, FormOption, FormRequest, FormResponse};
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};

pub const DESCRIPTION: &str = "Use this tool when you need to ask the user questions during execution. This allows you to:\n1. Gather user preferences or requirements\n2. Clarify ambiguous instructions\n3. Get decisions on implementation choices as you work\n4. Offer choices to the user about what direction to take.\n\nUsage notes:\n- A \"Type your own answer\" option is added automatically; don't include a separate option for free form answers\n- Set `multiple: true` to allow selecting more than one option
- Set `secret: true` for passwords/tokens: the answer is masked while typing and is never stored or logged; you receive a redacted placeholder, not the value itself, so only ask this way when you need confirmation the user has the secret, not the secret value\n- If you recommend a specific option, make that the first option in the list and add \"(Recommended)\" at the end of the label";

#[derive(Deserialize, Clone)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Deserialize, Clone)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<QuestionOption>,
    pub multiple: Option<bool>,
    /// Masked, never persisted/logged; the tool result carries a placeholder.
    pub secret: Option<bool>,
}

#[derive(Deserialize)]
struct Input {
    questions: Vec<Question>,
}

pub fn to_model_content(questions: &[Question], answers: &[Vec<String>]) -> String {
    let formatted = questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let answer = answers.get(i).filter(|a| !a.is_empty()).map(|a| a.join(", ")).unwrap_or_else(|| "Unanswered".into());
            format!("\"{}\"=\"{answer}\"", q.question)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("User has answered your questions: {formatted}. You can now continue with the user's answers in mind.")
}

fn to_field(question: &Question, index: usize) -> FormField {
    let secret = question.secret == Some(true);
    FormField {
        key: format!("q{index}"),
        title: Some(question.header.clone()),
        description: Some(question.question.clone()),
        // A secret is always one free-text value: no option list to pick
        // from (options would leak candidates) and no multiselect.
        kind: if !secret && question.multiple == Some(true) { "multiselect".into() } else { "string".into() },
        required: None,
        options: if secret {
            Vec::new()
        } else {
            question
                .options
                .iter()
                .map(|o| FormOption { value: o.label.clone(), label: o.label.clone(), description: Some(o.description.clone()) })
                .collect()
        },
        custom: true,
        secret,
    }
}

/// Placeholder that replaces a secret answer everywhere it would otherwise
/// be persisted (tool output/metadata, model content) or logged.
pub const REDACTED_SECRET: &str = "[redacted secret]";

/// Answers with secret values replaced by [`REDACTED_SECRET`]. The raw
/// secret exists only in the form reply in memory; nothing downstream of
/// this function may carry it.
pub fn redacted_answers(questions: &[Question], answers: &[Vec<String>]) -> Vec<Vec<String>> {
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let answer = answers.get(i).cloned().unwrap_or_default();
            if q.secret == Some(true) && !answer.is_empty() {
                vec![REDACTED_SECRET.into()]
            } else {
                answer
            }
        })
        .collect()
}

fn answer_list(value: Option<&Value>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect(),
        Some(Value::String(s)) => vec![s.clone()],
        Some(other) => vec![other.to_string()],
    }
}

pub struct QuestionTool;

#[async_trait]
impl Tool for QuestionTool {
    fn name(&self) -> &str {
        "question"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::ReadOnly }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("question", DESCRIPTION, include_str!("../../schemas/question.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        super::assert(&ctx, "question", vec!["*".into()], None, None).await.map_err(super::perm("Permission denied: question"))?;
        let request = FormRequest {
            session_id: ctx.session_id.clone(),
            title: "Questions".into(),
            metadata: meta(vec![("kind", json!("question")), ("tool", json!({"messageID": ctx.message_id, "id": ctx.call_id}))]),
            fields: input.questions.iter().enumerate().map(|(i, q)| to_field(q, i)).collect(),
        };
        let response = ctx
            .host
            .ask_form(request)
            .await
            .map_err(|m| ToolError::with_cause("Permission denied: question", ErrorCause::Error(m)))?;
        let answer = match response {
            FormResponse::Cancelled { message: Some(message) } => return Err(ToolError::new(message)),
            FormResponse::Cancelled { message: None } => return Err(ToolError::question_dismissed()),
            FormResponse::Answered(answer) => answer,
        };
        let answers: Vec<Vec<String>> = (0..input.questions.len()).map(|i| answer_list(answer.get(&format!("q{i}")))).collect();
        // Secret answers stop here: only the redacted form reaches the
        // model content, the persisted tool output and the metadata.
        let answers = redacted_answers(&input.questions, &answers);
        Ok(ToolResult::text(to_model_content(&input.questions, &answers))
            .with_output(json!({"answers": answers}))
            .with_metadata(meta(vec![("answers", json!(answers))])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_answers() {
        let q = |t: &str| Question { question: t.into(), header: "h".into(), options: vec![], multiple: None, secret: None };
        let text = to_model_content(&[q("A?"), q("B?")], &[vec!["x".into(), "y".into()], vec![]]);
        assert_eq!(text, "User has answered your questions: \"A?\"=\"x, y\", \"B?\"=\"Unanswered\". You can now continue with the user's answers in mind.");
        assert_eq!(answer_list(Some(&json!(true))), vec!["true"]);
    }

    #[test]
    fn secret_answers_are_redacted_and_masked_fields() {
        let secret_q = Question {
            question: "Paste the API token".into(),
            header: "Token".into(),
            options: vec![QuestionOption { label: "hunter2".into(), description: "d".into() }],
            multiple: Some(true),
            secret: Some(true),
        };
        let plain_q = Question { question: "Region?".into(), header: "Region".into(), options: vec![], multiple: None, secret: None };
        let answers = vec![vec!["sk-live-123".into()], vec!["eu".into()]];
        let redacted = redacted_answers(&[secret_q.clone(), plain_q], &answers);
        assert_eq!(redacted, vec![vec![REDACTED_SECRET.to_string()], vec!["eu".to_string()]]);
        assert!(!to_model_content(&[secret_q.clone()], &redacted[..1]).contains("sk-live-123"));
        // Unanswered secret stays unanswered, not a fake placeholder.
        assert_eq!(redacted_answers(&[secret_q.clone()], &[vec![]]), vec![Vec::<String>::new()]);
        let field = to_field(&secret_q, 0);
        assert!(field.secret);
        assert_eq!(field.kind, "string");
        assert!(field.options.is_empty());
        let wire = serde_json::to_value(&field).unwrap();
        assert_eq!(wire["secret"], json!(true));
    }
}
