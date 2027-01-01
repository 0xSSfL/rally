//! System prompt assembly (`session/system-prompt.ts`, `plugin/optimize.ts`, `plugin/identity.ts`)
//! and request shaping (`session/model-request.ts` output limit + media rules).

use rally_ai::types::{ContentPart, Message, ToolContent, ToolResultValue};

/// Upstream #65034: instruction updates are harness messages, wrapped so the model tells them apart
/// from user-authored text, in every prompt family.
pub fn system_update(text: &str) -> String {
    format!("<system-update>\n{text}\n</system-update>")
}

pub const SYSTEM: &str = include_str!("../../../assets/prompt/system/default.txt");
const GPT: &str = include_str!("../../../assets/prompt/system/gpt.txt");
const ASTRA: &str = include_str!("../../../assets/prompt/system/gpt-astra.txt");
const KIMI: &str = include_str!("../../../assets/prompt/system/kimi.txt");
const META: &str = include_str!("../../../assets/prompt/system/meta.txt");
const TRINITY: &str = include_str!("../../../assets/prompt/system/trinity.txt");
const ANTHROPIC: &str = include_str!("../../../assets/prompt/system/anthropic.txt");

/// `SessionSystemPrompt.render`: replaces the first `${OPENCODE_TOOL_GUIDANCE}`.
pub fn render(prompt: &str, tools: &[&str]) -> String {
    let mut lines: Vec<&str> = Vec::new();
    if tools.contains(&"shell") {
        lines.push("- Prefer dedicated tools over shell commands; fall back to the shell when a tool cannot do what you need.");
        lines.push("- Do not chain shell commands with separators like `echo \"====\";` or `printf '---'`; the output becomes noisy in a way that makes the user's side of the conversation worse.");
    }
    if tools.contains(&"write") {
        lines.push("- Use the write tool to create files or completely replace their content. Prefer using the edit tool for targeted changes.");
    }
    if tools.contains(&"edit") {
        lines.push("- Use the edit tool for targeted changes to existing text files. It replaces the exact text in `oldString` with `newString`, and the values must differ. By default, `oldString` must occur exactly once. If it occurs multiple times, include more surrounding context to make it unique or set `replaceAll` to true to replace every occurrence.");
    }
    prompt.replacen("${OPENCODE_TOOL_GUIDANCE}", &lines.join("\n"), 1)
}

pub struct ModelIdentity<'a> {
    /// Catalog model id (`Model.Info.id`).
    pub id: &'a str,
    pub name: &'a str,
    pub provider_id: &'a str,
}

impl<'a> ModelIdentity<'a> {
    /// The request's model as the prompt plugins see it (`OptimizePlugin.resolveModel`): its listed info, or
    /// `Model.Info.default` (named after its id) for a model hidden from the list, such as the one Copilot Auto
    /// picked.
    pub fn of(model: &'a rally_ai::catalog::types::ModelInfo) -> Self {
        let name = if model.enabled { model.name.as_str() } else { model.id.as_str() };
        ModelIdentity { id: &model.id, name, provider_id: &model.provider_id }
    }
}

/// System parts for primary/compaction/generate requests:
/// `[base (agent.system || system.txt, then model-family hooks), identity, baseline]`.
pub fn system_parts(agent_system: Option<&str>, tools: &[&str], model: &ModelIdentity, baseline: &str) -> Vec<String> {
    let mut base = match agent_system {
        Some(s) => s.to_string(),
        None => render(SYSTEM, tools),
    };
    if agent_system.is_none() {
        let id = model.id.to_lowercase();
        let hooks: [(bool, Option<String>, bool); 5] = [
            (id.contains("gpt"), Some(if id.contains("astra") { ASTRA } else { GPT }.to_string()), false),
            (id.contains("claude"), Some(ANTHROPIC.to_string()), true),
            (id.contains("kimi"), Some(KIMI.to_string()), false),
            (id.contains("trinity"), Some(TRINITY.to_string()), false),
            (id.contains("muse"), Some(META.replace("{{MODEL_NAME}}", model.name)), false),
        ];
        for (matched, template, append) in hooks {
            if !matched {
                continue;
            }
            let rendered = render(&template.unwrap(), tools);
            base = if append { format!("{base}\n\n{rendered}") } else { rendered };
        }
    }
    let identity = format!(
        "# Your Model\n- Name: {}\n- Provider ID: {}\n- Model ID: {}",
        model.name, model.provider_id, model.id
    );
    [base, NARRATION_GUIDANCE.to_string(), BROWSER_GUIDANCE.to_string(), identity, baseline.to_string(), SESSION_MOVE_GUIDANCE.to_string()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect()
}

/// The request's system parts: the instruction baseline carries its sources as
/// `metadata.experimental.instructions` (`[{key, text}]`, `model-request.ts` `baseTranscript`), for
/// request hooks; no protocol sends the metadata.
pub fn system_request(parts: Vec<String>, initial: &str, rendered: &[(String, String)]) -> Vec<rally_ai::types::SystemPart> {
    let mut tagged = false;
    parts
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let mut part = rally_ai::types::SystemPart::text(text);
            if i > 0 && !tagged && !initial.is_empty() && part.text == initial {
                tagged = true;
                let sources: Vec<serde_json::Value> = rendered.iter().map(|(key, text)| serde_json::json!({ "key": key, "text": text })).collect();
                part.metadata = serde_json::json!({ "experimental": { "instructions": sources } }).as_object().cloned();
            }
            part
        })
        .collect()
}

/// Visible narration and final-answer rule, appended for every model family: the default prompt
/// had no such rule and some family prompts tell the model to call tools silently, which left
/// action/browser turns with reasoning and tool calls but no visible reply. Reasoning is not
/// shown as the answer, so the model itself must write the narration and the final text.
pub const NARRATION_GUIDANCE: &str = "# Visible narration and final answer\n- Your reasoning is not visible to the user as your reply. Only your visible text and tool calls are.\n- When the user asks you to do, open, check, change or run something, first write one brief visible sentence saying what you are about to do, then call the tools. This overrides any guidance to call tools silently or without explanation.\n- After tool results come back, always end the turn with a visible final answer: what you did, what you found, and the result or next step. Never end a turn with only reasoning or only tool calls, and never assume a tool result speaks for itself.\n- Write links as named Markdown links, like [YouTube](https://www.youtube.com/). Never paste a raw URL in parentheses after a name, and avoid bare URLs when a named link reads cleaner.";

/// One short browser rule in every system prompt, whatever the model
/// family: the catalog namespace, shell description and browser skill
/// carry the detail, this only pins the interpretation so "open Chrome"
/// can never be read as the host app.
pub const BROWSER_GUIDANCE: &str = "Browser requests (\"open Chrome\", \"open the browser\", \"search in the browser\") always mean Rally's isolated in-app browser tab via the browser tools. Never launch or drive the host browser (Chrome/Chromium/Firefox/Brave, xdg-open/open/start URLs) from shell; if the Rally browser tools are unavailable, say so instead of substituting the host.";

/// System part the built-in `opencode.tools` plugin appends on every `context`, `compaction` and
/// `generate` hook (core/src/tool/plugin/opencode.ts).
pub const SESSION_MOVE_GUIDANCE: &str = "When you create a worktree outside the current working directory and intend to use it as your primary working directory, consider using `execute` to call `tools.opencode.session_move` and make the worktree the session's working directory.";

/// Share of the window a primary turn leaves unused when its output limit is fitted to the room left
/// (`WINDOW_HEADROOM`). Providers count a few tokens more than we do (chat template, tool schemas), and strict ones
/// reject input plus output past the window. Compaction sizes its summary against its own reserve instead.
pub const WINDOW_HEADROOM: f64 = 0.01;

/// `outputLimit` (`model-request.ts`): the catalog limit, fitted to the room the prompt leaves in the context
/// window less `headroom`. `input` is `(measured, estimated)`.
pub fn output_limit(limit_output: u64, limit_context: u64, input: Option<(u64, u64)>, headroom: f64) -> u64 {
    let requested = (if limit_output > 0 { limit_output } else { 32_000 }).min(256_000);
    let Some((measured, estimated)) = input else { return requested };
    if limit_context == 0 {
        return requested;
    }
    let window = (limit_context as f64 * (1.0 - headroom)).floor() as i64;
    let room = window - measured as i64 - (estimated as f64 * 1.15).ceil() as i64;
    requested.min(room.max(1_024) as u64)
}

/// A mime type without parameters, lower-cased (`Image/PNG; charset=x` → `image/png`): media
/// types are case-insensitive, and a capitalised one must not slip past the modality gate into a
/// provider request for a model that cannot read it.
fn normalize_mime(mime: &str) -> String {
    mime.split(';').next().unwrap_or("").trim().to_lowercase()
}

fn modality(mime: &str) -> Option<&'static str> {
    let mime = normalize_mime(mime);
    if mime.starts_with("image/") {
        Some("image")
    } else if mime.starts_with("audio/") {
        Some("audio")
    } else if mime.starts_with("video/") {
        Some("video")
    } else if mime == "application/pdf" {
        Some("pdf")
    } else {
        None
    }
}

/// Whether one `capabilities.input` entry admits `mime` (already normalized) of modality `md`:
/// the bare modality (`image`), a wildcard (`image/*`), or that exact type (`image/png` — which
/// admits PNG only, not every image).
fn admits(entry: &str, md: &str, mime: &str) -> bool {
    let entry = normalize_mime(entry);
    entry == md || entry == format!("{md}/*") || entry == mime
}

/// xAI rejects any other image type (e.g. GIF) with invalid_image, and the stored image would fail every later turn.
const XAI_IMAGE_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// `unsupportedMedia`
fn unsupported_media(mime: &str, name: Option<&str>, capabilities_input: &[String], provider: &str) -> Option<String> {
    let md = modality(mime)?;
    let normalized = normalize_mime(mime);
    // Audio native encoding is protocol+format limited: OpenAI Chat and
    // Responses input_audio carry mp3/wav only, Anthropic/Bedrock/Cohere/
    // Mistral protocols cannot encode audio at all, and catalog modality
    // collapse ("audio") hides per-format limits. Degrade those to the
    // file reference instead of failing every later turn at lowering.
    // Google/Gemini inlineData carries every audio format.
    let audio_native_blocked = md == "audio"
        && !matches!(provider, "google" | "gemini" | "vertex" | "google-vertex")
        && (!matches!(normalized.as_str(), "audio/mpeg" | "audio/wav" | "audio/x-wav")
            || ["anthropic", "bedrock", "cohere", "mistral"]
                .iter()
                .any(|p| provider.contains(p)));
    let input = if !capabilities_input.iter().any(|c| admits(c, md, &normalized)) || audio_native_blocked {
        md.to_string()
    } else if provider == "xai" && md == "image" && !XAI_IMAGE_MIMES.contains(&normalized.as_str()) {
        mime.to_string()
    } else {
        return None;
    };
    let what = name.map(|n| format!("\"{n}\"")).unwrap_or_else(|| md.to_string());
    if md == "audio" {
        // Audio attachments also carry a file reference the agent can
        // process with tools; do not tell it the file is unreadable.
        return Some(format!(
            "Note: {what} was not sent as audio because this model/provider cannot consume it directly. If this message carries an attached audio file reference, process that file with your tools (for example transcribe or probe it); otherwise tell the user the audio could not be read."
        ));
    }
    Some(format!("ERROR: Cannot read {what} (this model does not support {input} input). Inform the user."))
}

/// A media item as `replaceMedia` hands it to its callback.
struct MediaItem<'a> {
    mime: String,
    name: Option<&'a str>,
}

/// `replaceMedia`: replaces media parts, and the file items of tool results, with the returned text.
fn replace_media(messages: &mut [Message], mut replace: impl FnMut(&MediaItem) -> Option<String>) {
    for msg in messages.iter_mut() {
        for part in msg.content.iter_mut() {
            match part {
                ContentPart::Media(m) => {
                    let item = MediaItem { mime: m.media.media_type(), name: m.filename.as_deref() };
                    if let Some(text) = replace(&item) {
                        *part = ContentPart::text(text);
                    }
                }
                ContentPart::ToolResult(r) => match &mut r.result {
                    ToolResultValue::Content(items) => {
                        for item in items.iter_mut() {
                            let ToolContent::File { mime, name, .. } = item else { continue };
                            let media = MediaItem { mime: mime.clone(), name: name.as_deref() };
                            if let Some(text) = replace(&media) {
                                *item = ToolContent::Text { text };
                            }
                        }
                    }
                    // A failed tool's result carries its content as raw JSON
                    // (`{"error": …, "content": [{"type": "file", …}]}`); a file item there is
                    // media too, and left alone it would reach the provider as a raw data URI.
                    ToolResultValue::Error(value) | ToolResultValue::Json(value) => {
                        replace_file_items(value, &mut replace);
                    }
                    ToolResultValue::Text(_) => {}
                },
                _ => {}
            }
        }
    }
}

/// File items (`{"type": "file", "uri": …, "mime": …, "name": …}`) nested anywhere in a raw-JSON
/// tool result, replaced in place by a text item when `replace` says so.
fn replace_file_items(value: &mut serde_json::Value, replace: &mut impl FnMut(&MediaItem) -> Option<String>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                replace_file_items(item, replace);
            }
        }
        serde_json::Value::Object(map) => {
            let is_file = map.get("type").and_then(serde_json::Value::as_str) == Some("file") && map.contains_key("mime");
            if is_file {
                let mime = map.get("mime").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
                let name = map.get("name").and_then(serde_json::Value::as_str).map(str::to_string);
                let media = MediaItem { mime, name: name.as_deref() };
                if let Some(text) = replace(&media) {
                    *value = serde_json::json!({ "type": "text", "text": text });
                    return;
                }
            }
            for item in map.values_mut() {
                replace_file_items(item, replace);
            }
        }
        _ => {}
    }
}

/// `unsupportedParts`: replace media the model cannot read, with an honest placeholder, so a
/// text-only model continues the turn instead of erroring on (or silently losing) an image.
pub fn unsupported_parts(messages: &mut [Message], capabilities_input: &[String], provider: &str) {
    replace_media(messages, |m| unsupported_media(&m.mime, m.name, capabilities_input, provider));
}

/// Remote and provider-referenced media carry no local payload and never count toward the inline budget.
fn encoded_len(m: &rally_ai::media::MediaAsset) -> usize {
    match &m.source {
        rally_ai::media::MediaSource::Base64 { data, .. } => data.len(),
        rally_ai::media::MediaSource::Bytes { data, .. } => data.len().div_ceil(3) * 4,
        _ => 0,
    }
}

pub const REMOVED_IMAGE: &str = "[This image was removed to reduce the request size and is no longer visible. Do not make claims about its contents from memory. If needed, retrieve it again with an available tool or ask the user to attach it again.]";
const IMAGE_BYTES_TRIGGER: usize = 25 * 1024 * 1024;
const IMAGE_BYTES_TARGET: usize = 15 * 1024 * 1024;

fn is_image(mime: &str) -> bool {
    mime.to_lowercase().starts_with("image/")
}

/// `boundImages`: images are replayed in order, and whenever the kept payload passes 25 MiB the oldest are
/// dropped down to 15 MiB. A new image then moves the cut only every 10 MiB instead of on every request, so the
/// replaced prefix, and with it the provider's prompt cache, stays the same between cuts. Image files in tool
/// results count and are dropped like attached images.
pub fn bound_images(messages: &mut [Message]) {
    let mut sizes: Vec<usize> = Vec::new();
    for part in messages.iter().flat_map(|m| m.content.iter()) {
        match part {
            ContentPart::Media(m) if is_image(&m.media.media_type()) => sizes.push(encoded_len(&m.media)),
            ContentPart::ToolResult(r) => match &r.result {
                ToolResultValue::Content(items) => {
                    for item in items {
                        if let ToolContent::File { uri, mime, .. } = item
                            && is_image(mime)
                        {
                            sizes.push(uri.len());
                        }
                    }
                }
                // Same raw-JSON file items `replace_media` visits, in the same order, so the
                // cut index lines up with the images it replaces.
                ToolResultValue::Error(value) | ToolResultValue::Json(value) => {
                    fn collect(value: &serde_json::Value, sizes: &mut Vec<usize>) {
                        match value {
                            serde_json::Value::Array(items) => items.iter().for_each(|i| collect(i, sizes)),
                            serde_json::Value::Object(map) => {
                                let mime = map.get("mime").and_then(serde_json::Value::as_str).unwrap_or_default();
                                if map.get("type").and_then(serde_json::Value::as_str) == Some("file") && is_image(mime) {
                                    sizes.push(map.get("uri").and_then(serde_json::Value::as_str).map_or(0, str::len));
                                    return;
                                }
                                map.values().for_each(|i| collect(i, sizes));
                            }
                            _ => {}
                        }
                    }
                    collect(value, &mut sizes);
                }
                ToolResultValue::Text(_) => {}
            },
            _ => {}
        }
    }
    let mut cut = 0usize;
    let mut kept = 0usize;
    for size in &sizes {
        kept += size;
        if kept <= IMAGE_BYTES_TRIGGER {
            continue;
        }
        while kept > IMAGE_BYTES_TARGET {
            kept -= sizes[cut];
            cut += 1;
        }
    }
    if cut == 0 {
        return;
    }
    let mut index = 0usize;
    replace_media(messages, |m| {
        if !is_image(&m.mime) {
            return None;
        }
        let removed = index < cut;
        index += 1;
        removed.then(|| REMOVED_IMAGE.to_string())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instruction_updates_are_tagged_as_harness_messages() {
        assert_eq!(system_update("Do the thing."), "<system-update>\nDo the thing.\n</system-update>");
    }

    #[test]
    fn limits() {
        assert_eq!(output_limit(0, 0, None, 0.0), 32_000);
        assert_eq!(output_limit(400_000, 0, None, 0.0), 256_000);
        // Summaries no longer have their own 32k cap.
        assert_eq!(output_limit(64_000, 200_000, None, 0.0), 64_000);
        assert_eq!(output_limit(64_000, 100_000, Some((90_000, 10_000)), 0.0), 1_024);
        // Primary requests leave 1% of the window unused (#59934).
        assert_eq!(output_limit(64_000, 200_000, Some((150_000, 0)), 0.0), 50_000);
        assert_eq!(output_limit(64_000, 200_000, Some((150_000, 0)), WINDOW_HEADROOM), 48_000);
        assert_eq!(output_limit(64_000, 200_000, Some((140_000, 1_000)), WINDOW_HEADROOM), 56_850);
    }

    fn image(bytes: usize) -> ContentPart {
        ContentPart::Media(rally_ai::types::MediaPart {
            media: rally_ai::MediaAsset::base64("a".repeat(bytes), "image/png".to_string()),
            filename: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })
    }

    fn tool_image(bytes: usize) -> ContentPart {
        ContentPart::ToolResult(rally_ai::types::ToolResultPart {
            id: "call".into(),
            name: "read".into(),
            namespace: None,
            result: ToolResultValue::Content(vec![
                ToolContent::Text { text: "Image read successfully".into() },
                ToolContent::File { uri: "u".repeat(bytes), mime: "image/png".into(), name: None },
            ]),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })
    }

    fn removed(messages: &[Message]) -> Vec<bool> {
        messages
            .iter()
            .flat_map(|m| m.content.iter())
            .map(|p| match p {
                ContentPart::Text(t) => t.text == REMOVED_IMAGE,
                ContentPart::ToolResult(r) => matches!(&r.result, ToolResultValue::Content(items) if items.iter().any(|i| matches!(i, ToolContent::Text { text } if text == REMOVED_IMAGE))),
                _ => false,
            })
            .collect()
    }

    // session-model-request.test.ts "image budget": the cut is stable as images are added, and tool-result
    // images count and are removed too.
    #[test]
    fn bound_images_cut_is_stable() {
        const MIB: usize = 1024 * 1024;
        let build = |n: usize| -> Vec<Message> { (0..n).map(|i| Message::user(vec![if i % 2 == 0 { image(4 * MIB) } else { tool_image(4 * MIB) }])).collect() };
        // 6 × 4 MiB = 24 MiB: under the trigger, nothing removed.
        let mut six = build(6);
        bound_images(&mut six);
        assert_eq!(removed(&six), vec![false; 6]);
        // The 7th passes 25 MiB: the oldest go until at most 15 MiB is kept (28 → 12 MiB: 4 dropped).
        let mut seven = build(7);
        bound_images(&mut seven);
        assert_eq!(removed(&seven), vec![true, true, true, true, false, false, false]);
        // Adding more keeps the same cut until the kept payload passes the trigger again.
        for n in 8..=9 {
            let mut more = build(n);
            bound_images(&mut more);
            let mut expected = vec![true; 4];
            expected.extend(vec![false; n - 4]);
            assert_eq!(removed(&more), expected, "{n} images");
        }
        // 10 images: kept 12 + 3 × 4 = 24, still ≤ 25; 11: 28 → cut moves.
        let mut eleven = build(11);
        bound_images(&mut eleven);
        assert_eq!(removed(&eleven).iter().filter(|r| **r).count(), 8);
    }

    // Upstream: "keeps the replaced prefix stable as new images arrive, so the prompt cache survives".
    #[test]
    fn bound_images_keeps_replaced_prefix_stable() {
        let count = |n: usize| {
            let mut history: Vec<Message> = (0..n).map(|_| Message::user(vec![image(3 * 1024 * 1024)])).collect();
            bound_images(&mut history);
            history.iter().filter(|m| matches!(m.content[0], ContentPart::Text(_))).count()
        };
        assert_eq!(count(9), 4);
        assert_eq!(count(10), 4);
        assert_eq!(count(12), 4);
        assert_eq!(count(13), 8);
    }

    #[test]
    fn unsupported_tool_result_media() {
        let mut messages = vec![Message::user(vec![tool_image(10)])];
        unsupported_parts(&mut messages, &["text".to_string()], "");
        let ContentPart::ToolResult(r) = &messages[0].content[0] else { panic!() };
        assert_eq!(
            r.result,
            ToolResultValue::Content(vec![
                ToolContent::Text { text: "Image read successfully".into() },
                ToolContent::Text { text: "ERROR: Cannot read image (this model does not support image input). Inform the user.".into() },
            ])
        );
        // xAI: a supported modality with an unsupported image type names the type.
        let mut gif = vec![Message::user(vec![ContentPart::Media(rally_ai::types::MediaPart {
            media: rally_ai::MediaAsset::base64("aa".to_string(), "image/gif".to_string()),
            filename: Some("a.gif".into()),
            cache: None,
            metadata: None,
            provider_metadata: None,
        })])];
        unsupported_parts(&mut gif, &["image".to_string()], "xai");
        assert_eq!(
            gif[0].content[0],
            ContentPart::text("ERROR: Cannot read \"a.gif\" (this model does not support image/gif input). Inform the user.")
        );
    }
    // A text-only model: an attached image becomes an honest placeholder and the turn continues;
    // a model that lists image input keeps the native part.
    #[test]
    fn text_only_model_gets_image_placeholder() {
        let named = |mime: &str| {
            vec![Message::user(vec![
                ContentPart::text("what is in this?"),
                ContentPart::Media(rally_ai::types::MediaPart {
                    media: rally_ai::MediaAsset::base64("aa".to_string(), mime.to_string()),
                    filename: Some("shot.png".into()),
                    cache: None,
                    metadata: None,
                    provider_metadata: None,
                }),
            ])]
        };
        let mut messages = named("image/png");
        unsupported_parts(&mut messages, &["text".to_string()], "");
        assert_eq!(
            messages[0].content[1],
            ContentPart::text("ERROR: Cannot read \"shot.png\" (this model does not support image input). Inform the user.")
        );
        // Case and parameters do not smuggle an image past the gate.
        let mut messages = named("Image/PNG; charset=binary");
        unsupported_parts(&mut messages, &["text".to_string()], "");
        assert!(matches!(messages[0].content[1], ContentPart::Text(_)), "{:?}", messages[0].content[1]);
        // Image-capable models keep the image; a PNG-only capability does not admit a GIF.
        let mut messages = named("image/png");
        unsupported_parts(&mut messages, &["text".to_string(), "image".to_string()], "");
        assert!(matches!(messages[0].content[1], ContentPart::Media(_)));
        let mut messages = named("image/gif");
        unsupported_parts(&mut messages, &["text".to_string(), "image/png".to_string()], "");
        assert!(matches!(messages[0].content[1], ContentPart::Text(_)), "{:?}", messages[0].content[1]);
        let mut messages = named("image/png");
        unsupported_parts(&mut messages, &["text".to_string(), "image/png".to_string()], "");
        assert!(matches!(messages[0].content[1], ContentPart::Media(_)));
    }

    // A failed tool result's raw-JSON content: its image file item is placeholdered too, not
    // sent to a text-only model as a data URI.
    #[test]
    fn unsupported_error_tool_result_media() {
        let mut messages = vec![Message::user(vec![ContentPart::ToolResult(rally_ai::types::ToolResultPart {
            id: "call".into(),
            name: "read".into(),
            namespace: None,
            result: ToolResultValue::Error(serde_json::json!({
                "error": {"message": "boom"},
                "content": [
                    {"type": "text", "text": "partial"},
                    {"type": "file", "uri": "data:image/png;base64,aa", "mime": "image/png", "name": "shot.png"},
                ],
            })),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })])];
        unsupported_parts(&mut messages, &["text".to_string()], "");
        let ContentPart::ToolResult(r) = &messages[0].content[0] else { panic!() };
        assert_eq!(
            r.result,
            ToolResultValue::Error(serde_json::json!({
                "error": {"message": "boom"},
                "content": [
                    {"type": "text", "text": "partial"},
                    {"type": "text", "text": "ERROR: Cannot read \"shot.png\" (this model does not support image input). Inform the user."},
                ],
            }))
        );
    }

    #[test]
    fn family_prompts() {
        let m = ModelIdentity { id: "claude-sonnet", name: "Claude", provider_id: "anthropic" };
        let parts = system_parts(None, &["shell", "edit"], &m, "");
        assert_eq!(parts.len(), 5);
        assert!(parts[0].ends_with(&format!("\n\n{ANTHROPIC}")));
        assert_eq!(parts[1], NARRATION_GUIDANCE);
        assert_eq!(parts[2], BROWSER_GUIDANCE);
        assert!(parts[3].starts_with("# Your Model\n- Name: Claude"));
        assert_eq!(parts[4], SESSION_MOVE_GUIDANCE);

        // The narration/final rule reaches the default prompt (DeepSeek and friends) and the
        // family prompts that replace it, including ones that say to call tools silently.
        for id in ["deepseek-chat", "gpt-5", "kimi-k2", "some-model"] {
            let m = ModelIdentity { id, name: id, provider_id: "p" };
            let parts = system_parts(None, &["shell"], &m, "");
            assert!(parts.iter().any(|p| p.contains("always end the turn with a visible final answer")), "{id}");
            assert!(parts.iter().any(|p| p.contains("one brief visible sentence")), "{id}");
        }
    }
}
