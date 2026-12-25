//! Deterministic old-vs-new websearch surface benchmark.
//! OLD = pre-fix format: all 8 provider results, full uncapped content.
//! NEW = shape(): dedupe + rerank + domain cap + query-relevant snippet cap.
//! Fixture: 4 tasks, each 8 results with long snippets, duplicates, SEO/wrong
//! pages and one answer-bearing sentence that must survive trimming.

use rally_tools::tools::websearch::{DEFAULT_LIMIT, shape, to_model_content};
use rally_tools::websearch::SearchResult;

fn filler(topic: &str, n: usize) -> String {
    (0..n)
        .map(|i| format!("This page also discusses {topic} in general terms, section {i}, with background, history, opinions and related links for readers."))
        .collect::<Vec<_>>()
        .join(" ")
}

fn r(url: &str, title: &str, content: String) -> SearchResult {
    SearchResult { url: url.into(), title: Some(title.into()), content: Some(content), published: None }
}

fn old_format(results: &[SearchResult]) -> String {
    results
        .iter()
        .map(|x| format!("## [{}]({})\n\n{}", x.title.clone().unwrap_or_default(), x.url, x.content.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn main() {
    let tasks: Vec<(&str, &str, Vec<SearchResult>)> = vec![
        (
            "tauri 2 webview zoom setZoom api",
            "setZoom",
            vec![
                r("https://blog.example.com/tauri-tips?utm_source=news", "10 Tauri tips you must know", filler("desktop apps", 18)),
                r("https://www.blog.example.com/tauri-tips/", "10 Tauri tips (copy)", filler("desktop apps", 18)),
                r("https://v2.tauri.app/reference/javascript/api/namespacewebviewwindow/", "WebviewWindow | Tauri", format!("{} The setZoom method sets the webview zoom factor for the window. {}", filler("windows", 8), filler("events", 8))),
                r("https://medium.com/@x/tauri-zoom", "Zooming in Tauri", filler("zoom", 14)),
                r("https://stackoverflow.com/questions/1", "tauri zoom not working", filler("tauri", 10)),
                r("https://docs.rs/tauri/latest/tauri/webview/struct.WebviewWindow.html", "WebviewWindow in tauri::webview", format!("{} pub fn set_zoom(&self, scale_factor: f64) sets the zoom level. {}", filler("structs", 6), filler("traits", 6))),
                r("https://blog.example.com/tauri-zoom-guide", "Tauri zoom guide", filler("tauri zoom", 12)),
                r("https://pinterest.com/pin/tauri", "Tauri screenshots", filler("images", 8)),
            ],
        ),
        (
            "bubblewrap sandbox no network allowlist proxy",
            "allowlist",
            vec![
                r("https://seo.example.net/best-sandbox-tools-2026", "Best sandbox tools 2026", filler("sandboxes", 20)),
                r("https://github.com/containers/bubblewrap", "containers/bubblewrap", format!("{} Bubblewrap creates unprivileged sandboxes; use --unshare-net to disable networking entirely. {}", filler("namespaces", 8), filler("mounts", 8))),
                r("https://github.com/containers/bubblewrap?utm_medium=x", "containers/bubblewrap mirror", filler("namespaces", 8)),
                r("https://wiki.archlinux.org/title/Bubblewrap", "Bubblewrap - ArchWiki", format!("{} Network access can be restricted and proxied through an allowlist proxy for approved hosts. {}", filler("arch", 7), filler("examples", 7))),
                r("https://quora.com/What-is-bubblewrap", "What is bubblewrap?", filler("questions", 10)),
                r("https://blog.example.com/sandboxing-agents", "Sandboxing agents", filler("agents", 14)),
                r("https://manpages.debian.org/bwrap", "bwrap(1) man page", format!("{} --unshare-net creates a new network namespace with only loopback. {}", filler("options", 9), filler("options", 9))),
                r("https://seo.example.net/bubblewrap-vs-firejail", "Bubblewrap vs Firejail", filler("comparison", 16)),
            ],
        ),
        (
            "openrouter free models rate limit 50 requests per day",
            "50 requests",
            vec![
                r("https://blog.example.com/free-llm-apis", "Free LLM APIs list", filler("free apis", 18)),
                r("https://openrouter.ai/docs/api-reference/limits", "Limits | OpenRouter", format!("{} Free models are rate limited to 50 requests per day for accounts without credits. {}", filler("limits", 6), filler("headers", 6))),
                r("https://medium.com/@y/openrouter-free", "OpenRouter free tier", filler("openrouter", 12)),
                r("https://blog.example.com/openrouter-guide", "OpenRouter guide", filler("routing", 14)),
                r("https://www.blog.example.com/openrouter-guide?fbclid=abc", "OpenRouter guide copy", filler("routing", 14)),
                r("https://reddit.com/r/LocalLLaMA/comments/x", "openrouter free limits?", filler("discussion", 10)),
                r("https://openrouter.ai/models", "Models | OpenRouter", filler("models", 10)),
                r("https://seo.example.net/openrouter-alternatives", "OpenRouter alternatives", filler("alternatives", 16)),
            ],
        ),
        (
            "whisper.cpp darija moroccan arabic transcription model",
            "Darija",
            vec![
                r("https://blog.example.com/whisper-languages", "Whisper languages", filler("languages", 16)),
                r("https://github.com/ggml-org/whisper.cpp", "ggml-org/whisper.cpp", format!("{} whisper.cpp supports multilingual models; Arabic is supported but Moroccan Darija dialect accuracy varies by model size. {}", filler("build", 8), filler("examples", 8))),
                r("https://huggingface.co/models?search=whisper-darija", "Models - Hugging Face", filler("models", 10)),
                r("https://medium.com/@z/darija-asr", "Darija ASR experiments", filler("asr", 12)),
                r("https://arxiv.org/abs/2212.04356", "Robust Speech Recognition via Large-Scale Weak Supervision", format!("{} Whisper is trained on 680k hours of multilingual data including Arabic. {}", filler("abstract", 7), filler("results", 7))),
                r("https://blog.example.com/whisper-languages-2", "Whisper languages again", filler("languages", 16)),
                r("https://quora.com/Does-whisper-support-arabic", "Does whisper support arabic?", filler("answers", 9)),
                r("https://seo.example.net/best-speech-to-text-2026", "Best speech to text 2026", filler("stt", 18)),
            ],
        ),
    ];

    let (mut old_total, mut new_total, mut answers, mut top_official) = (0usize, 0usize, 0usize, 0usize);
    for (query, needle, results) in &tasks {
        let old = old_format(results);
        let new = to_model_content(query, results, DEFAULT_LIMIT);
        let shaped = shape(query, results, DEFAULT_LIMIT);
        let kept = new.contains(needle);
        answers += kept as usize;
        let top = shaped.results.first().map(|x| x.url.clone()).unwrap_or_default();
        let official = ["tauri.app", "docs.rs", "github.com", "archlinux.org", "openrouter.ai/docs", "arxiv.org"]
            .iter()
            .any(|h| top.contains(h));
        top_official += official as usize;
        println!(
            "task={query:?} old_bytes={} new_bytes={} saved={:.1}% results={} dupes_removed={} answer_kept={kept} top={top}",
            old.len(),
            new.len(),
            100.0 * (1.0 - new.len() as f64 / old.len() as f64),
            shaped.results.len(),
            shaped.removed
        );
        old_total += old.len();
        new_total += new.len();
    }
    // Plain webfetch surface: 48 KB page, old cap 50 KB vs new 16 KB.
    let page = 48 * 1024usize;
    println!(
        "plain_fetch_page_bytes={page} old_inline={} new_inline={} saved={:.1}%",
        page.min(50 * 1024),
        page.min(16 * 1024),
        100.0 * (1.0 - (16.0 * 1024.0) / page as f64)
    );
    println!(
        "TOTAL old_bytes={old_total} new_bytes={new_total} saved={:.1}% approx_tokens_old={} approx_tokens_new={} answers_kept={answers}/{} top_official={top_official}/{}",
        100.0 * (1.0 - new_total as f64 / old_total as f64),
        old_total / 4,
        new_total / 4,
        tasks.len(),
        tasks.len()
    );
}
