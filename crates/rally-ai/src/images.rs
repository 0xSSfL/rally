//! Bounding the inline images one request may carry.
//!
//! Some endpoints enforce a hard limit on images per request: OpenAI-compatible gateways answer
//! `400 too_many_images` ("At most 8 images per request"). Because a session replays its whole
//! history every turn, a session that has read more screenshots than the limit is rejected before
//! any token is generated — and it stays rejected forever, since the next turn resends exactly the
//! same images. Nothing upstream has such a bound, so this is a deliberate difference (see
//! `docs/COMPATIBILITY.md`).

use crate::media::MediaKind;
use crate::types::{ContentPart, Message, ToolContent, ToolResultValue};

/// Images kept per request when a model declares no [`crate::types::Compatibility::max_images`].
///
/// Eight is the strictest limit seen in the wild (the `MAX_IMAGES` gateways). A session must never
/// be able to wedge itself on screenshots, so a model that says nothing gets a conservative bound
/// rather than none. A model that genuinely allows more raises it in config.
pub const DEFAULT_MAX_IMAGES: u32 = 8;

/// Text an elided image is replaced with. It names the file so the model knows what it lost and
/// that it can read it again; an image must never silently disappear.
pub fn omitted_image(filename: Option<&str>, media_type: &str) -> String {
    match filename {
        Some(name) => format!("[image omitted: {name}]"),
        None => format!("[image omitted: {media_type}]"),
    }
}

/// Whether a media part is an image. Non-image media (PDF, video, audio) is never counted or elided.
fn is_image(media_type: &str) -> bool {
    crate::media::kind_of(media_type) == MediaKind::Image
}

/// One image in the request: where it lives and what to call it in its stub.
struct ImageRef {
    /// Index of the message it belongs to.
    message: usize,
    /// Index of the part inside that message.
    part: usize,
    /// Index of the file item, for a tool-result image; `None` for a media part.
    item: Option<usize>,
    filename: Option<String>,
    media_type: String,
}

/// `limitImages`: keep the newest `max` images in `messages` and replace every older one with a
/// text stub. The order of messages and parts is preserved, and nothing but images is touched, so a
/// text-only request comes back unchanged.
pub fn limit_images(messages: &mut [Message], max: u32) {
    let mut images: Vec<ImageRef> = Vec::new();
    for (m, message) in messages.iter().enumerate() {
        for (p, part) in message.content.iter().enumerate() {
            match part {
                ContentPart::Media(media) => {
                    let media_type = media.media.media_type_ref();
                    if is_image(media_type) {
                        images.push(ImageRef {
                            message: m,
                            part: p,
                            item: None,
                            filename: media.filename.clone(),
                            media_type: media_type.to_string(),
                        });
                    }
                }
                ContentPart::ToolResult(result) => {
                    let ToolResultValue::Content(items) = &result.result else { continue };
                    for (i, item) in items.iter().enumerate() {
                        let ToolContent::File { mime, name, .. } = item else { continue };
                        if is_image(mime) {
                            images.push(ImageRef {
                                message: m,
                                part: p,
                                item: Some(i),
                                filename: name.clone(),
                                media_type: mime.clone(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Compare through `TryFrom` rather than an `as` cast: a `u32` cap always fits, and the count is
    // never narrowed.
    let keep = usize::try_from(max).unwrap_or(usize::MAX);
    let Some(excess) = images.len().checked_sub(keep).filter(|n| *n > 0) else { return };
    for image in &images[..excess] {
        let stub = omitted_image(image.filename.as_deref(), &image.media_type);
        let Some(part) = messages[image.message].content.get_mut(image.part) else { continue };
        match (image.item, part) {
            (Some(item), ContentPart::ToolResult(result)) => {
                if let ToolResultValue::Content(items) = &mut result.result
                    && let Some(slot) = items.get_mut(item)
                {
                    *slot = ToolContent::Text { text: stub };
                }
            }
            (None, slot @ ContentPart::Media(_)) => *slot = ContentPart::text(stub),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaAsset;
    use crate::types::{MediaPart, ToolResultPart};

    fn image_part(name: Option<&str>, media_type: &str) -> ContentPart {
        ContentPart::Media(MediaPart {
            media: MediaAsset::base64("AAAA", media_type.to_string()),
            filename: name.map(String::from),
            cache: None,
            metadata: None,
            provider_metadata: None,
        })
    }

    fn tool_image(name: Option<&str>, mime: &str) -> ContentPart {
        ContentPart::ToolResult(ToolResultPart {
            id: "call".into(),
            name: "read".into(),
            namespace: None,
            result: ToolResultValue::Content(vec![
                ToolContent::Text { text: "Image read successfully".into() },
                ToolContent::File { uri: "data:image/png;base64,AAAA".into(), mime: mime.into(), name: name.map(String::from) },
            ]),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })
    }

    /// Every image stub in the transcript, in order.
    fn stubs(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|m| m.content.iter())
            .flat_map(|part| match part {
                ContentPart::Text(t) if t.text.starts_with("[image omitted: ") => vec![t.text.clone()],
                ContentPart::ToolResult(r) => match &r.result {
                    ToolResultValue::Content(items) => items
                        .iter()
                        .filter_map(|i| match i {
                            ToolContent::Text { text } if text.starts_with("[image omitted: ") => Some(text.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => vec![],
                },
                _ => vec![],
            })
            .collect()
    }

    fn image_count(messages: &[Message]) -> usize {
        messages
            .iter()
            .flat_map(|m| m.content.iter())
            .map(|part| match part {
                ContentPart::Media(m) if is_image(m.media.media_type_ref()) => 1,
                ContentPart::ToolResult(r) => match &r.result {
                    ToolResultValue::Content(items) => {
                        items.iter().filter(|i| matches!(i, ToolContent::File { mime, .. } if is_image(mime))).count()
                    }
                    _ => 0,
                },
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn under_the_cap_is_unchanged() {
        let before = vec![Message::user(vec![image_part(Some("a.png"), "image/png")]), Message::user(vec![image_part(Some("b.png"), "image/png")])];
        let mut messages = before.clone();
        limit_images(&mut messages, 8);
        assert_eq!(messages, before);
        assert!(stubs(&messages).is_empty());
    }

    #[test]
    fn over_the_cap_keeps_the_newest_and_names_the_oldest() {
        let mut messages: Vec<Message> =
            (0..10).map(|i| Message::user(vec![image_part(Some(&format!("shot-{i}.png")), "image/png")])).collect();
        limit_images(&mut messages, 8);
        assert_eq!(image_count(&messages), 8);
        assert_eq!(stubs(&messages), vec!["[image omitted: shot-0.png]", "[image omitted: shot-1.png]"]);
        // The newest survive, in place.
        assert_eq!(messages[9].content[0], image_part(Some("shot-9.png"), "image/png"));
        assert_eq!(messages[8].content[0], image_part(Some("shot-8.png"), "image/png"));
    }

    #[test]
    fn zero_images_is_a_no_op() {
        let before = vec![Message::user_text("hi"), Message::system("update")];
        let mut messages = before.clone();
        limit_images(&mut messages, DEFAULT_MAX_IMAGES);
        assert_eq!(messages, before);
    }

    #[test]
    fn a_mixed_message_keeps_its_text() {
        let mut messages = vec![Message::user(vec![
            ContentPart::text("look at these"),
            image_part(Some("old.png"), "image/png"),
            ContentPart::text("and this one"),
            image_part(Some("new.png"), "image/png"),
        ])];
        limit_images(&mut messages, 1);
        let content = &messages[0].content;
        assert_eq!(content.len(), 4);
        assert_eq!(content[0], ContentPart::text("look at these"));
        assert_eq!(content[1], ContentPart::text("[image omitted: old.png]"));
        assert_eq!(content[2], ContentPart::text("and this one"));
        assert_eq!(content[3], image_part(Some("new.png"), "image/png"));
    }

    #[test]
    fn count_never_exceeds_the_cap() {
        for n in [0usize, 1, 7, 8, 9, 20] {
            for cap in [1u32, 8, 32] {
                let mut messages: Vec<Message> =
                    (0..n).map(|i| Message::user(vec![image_part(Some(&format!("{i}.png")), "image/png")])).collect();
                limit_images(&mut messages, cap);
                assert!(image_count(&messages) <= cap as usize, "{n} images, cap {cap}");
            }
        }
    }

    #[test]
    fn tool_result_images_are_counted_and_stubbed_in_place() {
        let mut messages: Vec<Message> =
            (0..9).map(|i| Message::user(vec![tool_image(Some(&format!("before-light-{i}.png")), "image/png")])).collect();
        limit_images(&mut messages, 8);
        assert_eq!(image_count(&messages), 8);
        assert_eq!(stubs(&messages), vec!["[image omitted: before-light-0.png]"]);
        // The message and its text item stay; only the file item becomes a stub.
        let ContentPart::ToolResult(result) = &messages[0].content[0] else { panic!("tool result kept") };
        let ToolResultValue::Content(items) = &result.result else { panic!("content kept") };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], ToolContent::Text { text: "Image read successfully".into() });
        assert_eq!(items[1], ToolContent::Text { text: "[image omitted: before-light-0.png]".into() });
    }

    #[test]
    fn a_stub_falls_back_to_the_media_type_without_a_filename() {
        let mut messages = vec![Message::user(vec![image_part(None, "image/png")]), Message::user(vec![image_part(None, "image/webp")])];
        limit_images(&mut messages, 1);
        assert_eq!(stubs(&messages), vec!["[image omitted: image/png]"]);
    }

    #[test]
    fn non_image_media_is_left_alone() {
        let mut messages = vec![
            Message::user(vec![image_part(None, "application/pdf"), image_part(None, "video/mp4")]),
            Message::user(vec![image_part(Some("a.png"), "image/png"), image_part(Some("b.png"), "image/png")]),
        ];
        limit_images(&mut messages, 1);
        assert_eq!(messages[0].content.len(), 2);
        assert!(matches!(messages[0].content[0], ContentPart::Media(_)));
        assert!(matches!(messages[0].content[1], ContentPart::Media(_)));
        assert_eq!(stubs(&messages), vec!["[image omitted: a.png]"]);
    }

    #[test]
    fn zero_cap_elides_every_image() {
        let mut messages = vec![Message::user(vec![image_part(Some("a.png"), "image/png")])];
        limit_images(&mut messages, 0);
        assert_eq!(image_count(&messages), 0);
        assert_eq!(stubs(&messages), vec!["[image omitted: a.png]"]);
    }
}
