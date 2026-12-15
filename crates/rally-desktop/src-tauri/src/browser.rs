//! On-demand, unprivileged browser surface.
//!
//! The guest is a child webview of the main window: it is created the first
//! time a page is opened, positioned from CSS-pixel bounds sent by the
//! frontend, and destroyed when the browser pane closes. Guest page content
//! receives no application IPC permissions and no initialization script, so a
//! page can never call back into rally.
//!
//! The frontend contract is:
//! - `browser_open { url, bounds, taskId? }` -> `BrowserStatus`
//! - `browser_bounds { bounds, visible }`
//! - `browser_action { action }` with `back`, `forward`, `reload` or `stop`
//! - `browser_close`
//! - event `browser-state` carrying [`BrowserStatus`] (camelCase fields:
//!   `url`, `title`, `loading`, `canGoBack`, `canGoForward`, `picking`).
//!
//! `bounds` is the frontend's `getBoundingClientRect()` in CSS pixels, so it is
//! scaled to window logical pixels before it reaches a native position: by the
//! optional `viewport` field when the frontend reports one, otherwise on Linux
//! by the main webview's native zoom level.

use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, Manager, Webview};

/// Label of the window that hosts the guest and receives its events.
const MAIN: &str = "main";
/// Label of the single child webview; Tauri resolves webviews by label.
const LABEL: &str = "browser-guest";

type Result<T> = std::result::Result<T, String>;

/// Rectangle of the guest in CSS pixels, relative to the main window viewport.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct BrowserBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Size of the page viewport in CSS pixels (`window.innerWidth/Height`).
    /// When present it maps CSS pixels onto window logical pixels under zoom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewport>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct BrowserViewport {
    pub width: f64,
    pub height: f64,
}

/// Toolbar state, emitted on every navigation or loading change.
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Reserved for the element picker; always false until one is wired up.
    pub picking: bool,
}

/// State shared by every browser command.
#[derive(Default)]
pub struct BrowserState {
    status: Mutex<BrowserStatus>,
    /// Serializes create/position/close so a late command cannot touch a
    /// webview that another command is replacing or destroying.
    lifecycle: Mutex<()>,
    /// Identity of the current guest; bumped when it is created or destroyed.
    view_generation: AtomicU64,
    /// Identity of the current navigation; bumped on every navigation so a
    /// stale loading watcher stops.
    load_generation: AtomicU64,
}

/// Only rally's main webview may drive the guest. The guest itself, and any
/// other webview, is refused before touching state.
fn guard(caller: &Webview) -> Result<()> {
    if caller.label() == MAIN {
        Ok(())
    } else {
        Err("Browser content has no application access.".into())
    }
}

fn normalize_url(input: &str) -> Result<tauri::Url> {
    if input.chars().any(char::is_control) {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    let input = input.trim();
    if input.is_empty() || input.len() > 4096 {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    if !input.contains("://") && !input.starts_with('[') {
        if let Some((_, tail)) = input.split_once(':') {
            let port = tail.split('/').next().unwrap_or_default();
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return Err("Only HTTP and HTTPS URLs can be opened.".into());
            }
        }
    }
    let candidate = if input.contains("://") {
        input.to_owned()
    } else if input.starts_with("localhost")
        || input.starts_with("127.")
        || input.starts_with("[::1]")
    {
        format!("http://{input}")
    } else {
        format!("https://{input}")
    };
    let url = tauri::Url::parse(&candidate).map_err(|_| "Enter a valid URL.".to_string())?;
    if !allowed_url(&url) {
        return Err("Only HTTP and HTTPS URLs without embedded credentials can be opened.".into());
    }
    Ok(url)
}

fn allowed_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn validate(bounds: BrowserBounds) -> Result<()> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
        || bounds.x < 0.0
        || bounds.y < 0.0
        || bounds.width < 1.0
        || bounds.height < 1.0
    {
        return Err("Browser bounds are invalid.".into());
    }
    Ok(())
}

/// Scale CSS pixels to window logical pixels and clamp the rectangle inside
/// `size`. The origin stays the window's top-left corner: y grows downwards,
/// exactly like the CSS viewport the rectangle was measured in.
///
/// `fallback_scale` is used when the frontend did not report its viewport; on
/// Linux it is the main webview's native zoom level.
fn fit(
    bounds: BrowserBounds,
    size: tauri::LogicalSize<f64>,
    fallback_scale: f64,
) -> Result<BrowserBounds> {
    validate(bounds)?;
    let scale = bounds
        .viewport
        .filter(|viewport| viewport.width.is_finite() && viewport.width > 1.0)
        .map(|viewport| size.width / viewport.width)
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(fallback_scale);
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut fitted = BrowserBounds {
        x: bounds.x * scale,
        y: bounds.y * scale,
        width: bounds.width * scale,
        height: bounds.height * scale,
        viewport: None,
    };
    fitted.x = fitted.x.min((size.width - 1.0).max(0.0));
    fitted.y = fitted.y.min((size.height - 1.0).max(0.0));
    fitted.width = fitted.width.min((size.width - fitted.x).max(1.0));
    fitted.height = fitted.height.min((size.height - fitted.y).max(1.0));
    Ok(fitted)
}

/// [`fit`] against the window's logical content size, for platforms whose
/// child webviews accept logical bounds directly.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn bounded(bounds: BrowserBounds, window: &tauri::Window) -> Result<BrowserBounds> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let size = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    fit(bounds, size, 1.0)
}

/// Update the cached status and push it to the main webview.
fn update(app: &tauri::AppHandle, f: impl FnOnce(&mut BrowserStatus)) {
    if let Ok(mut status) = app.state::<BrowserState>().status.lock() {
        f(&mut status);
        let _ = app.emit_to(MAIN, "browser-state", status.clone());
    }
}

fn guest(app: &tauri::AppHandle) -> Result<Webview> {
    app.get_webview(LABEL)
        .ok_or_else(|| "Open a page in the browser first.".into())
}

fn current_view(app: &tauri::AppHandle, generation: u64) -> bool {
    app.state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst)
        == generation
}

fn clip(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

/// Read the native view's URL, title and history flags into the status.
#[cfg(target_os = "linux")]
fn sync_status(view: &Webview, generation: u64) {
    use webkit2gtk::WebViewExt;
    let app = view.app_handle().clone();
    let _ = view.with_webview(move |platform| {
        if !current_view(&app, generation) {
            return;
        }
        let native = platform.inner();
        update(&app, |status| {
            if let Some(url) = native.uri() {
                status.url = url.to_string();
            }
            if let Some(title) = native.title() {
                status.title = clip(&title, 300);
            }
            status.loading = native.is_loading();
            status.can_go_back = native.can_go_back();
            status.can_go_forward = native.can_go_forward();
        });
    });
}

#[cfg(not(target_os = "linux"))]
fn sync_status(view: &Webview, generation: u64) {
    if !current_view(view.app_handle(), generation) {
        return;
    }
    if let Ok(url) = view.url() {
        update(view.app_handle(), |status| status.url = url.to_string());
    }
}

/// Tauri has no load-failure callback, so while a navigation is in flight,
/// read the native loading flag a bounded number of times. This settles the
/// toolbar after a failed request without an idle polling loop.
fn watch_loading(app: &tauri::AppHandle, generation: u64) {
    let watch = app
        .state::<BrowserState>()
        .load_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(500));
            let state = app.state::<BrowserState>();
            if !current_view(&app, generation)
                || state.load_generation.load(Ordering::SeqCst) != watch
            {
                return;
            }
            if !state.status.lock().map(|s| s.loading).unwrap_or(false) {
                return;
            }
            if let Ok(view) = guest(&app) {
                sync_status(&view, generation);
            } else {
                return;
            }
        }
    });
}

/// Place the guest at `bounds`.
///
/// On Linux Tauri builds child webviews with `build_gtk(default_vbox)`, so wry
/// packs them into the window's `GtkBox` below the app webview and
/// `set_bounds` is a no-op (the parent is not a `GtkFixed`). The guest is
/// reparented into a `GtkOverlay` covering the window and its geometry is
/// driven directly, which is the only way the frontend's rectangle is honored.
#[cfg(target_os = "linux")]
fn position(view: &Webview, bounds: BrowserBounds) -> Result<()> {
    view.with_webview(move |platform| {
        linux::place(&platform.inner(), bounds);
    })
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
fn position(view: &Webview, bounds: BrowserBounds) -> Result<()> {
    let bounds = bounded(bounds, &view.window())?;
    view.set_bounds(tauri::Rect {
        position: tauri::LogicalPosition::new(bounds.x, bounds.y).into(),
        size: tauri::LogicalSize::new(bounds.width, bounds.height).into(),
    })
    .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
mod linux {
    //! GTK geometry for the guest, on the main thread.
    use gtk::prelude::*;
    use webkit2gtk::{WebView, WebViewExt};

    use super::BrowserBounds;

    /// Name of the overlay wrapping the window's content.
    const OVERLAY: &str = "rally-browser-overlay";

    fn ancestor<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
        let mut node = widget.parent();
        while let Some(current) = node {
            if let Ok(found) = current.clone().downcast::<T>() {
                return Some(found);
            }
            node = current.parent();
        }
        None
    }

    /// Wrap the window's content in a `GtkOverlay` once, so the guest can
    /// float above the app instead of sharing the vertical box with it.
    fn overlay(window: &gtk::Window) -> gtk::Overlay {
        if let Some(child) = window.child() {
            if let Ok(existing) = child.clone().downcast::<gtk::Overlay>() {
                if existing.widget_name() == OVERLAY {
                    return existing;
                }
            }
            window.remove(&child);
            let overlay = gtk::Overlay::new();
            overlay.set_widget_name(OVERLAY);
            overlay.add(&child);
            window.add(&overlay);
            overlay.show();
            return overlay;
        }
        let overlay = gtk::Overlay::new();
        overlay.set_widget_name(OVERLAY);
        window.add(&overlay);
        overlay.show();
        overlay
    }

    /// The app's own webview, i.e. the first `WebView` that is not the guest.
    fn app_webview(window: &gtk::Window, guest: &gtk::Widget) -> Option<WebView> {
        fn walk(widget: &gtk::Widget, guest: &gtk::Widget) -> Option<WebView> {
            if widget != guest {
                if let Ok(view) = widget.clone().downcast::<WebView>() {
                    return Some(view);
                }
            }
            let container = widget.clone().downcast::<gtk::Container>().ok()?;
            container
                .children()
                .into_iter()
                .find_map(|child| walk(&child, guest))
        }
        walk(window.upcast_ref(), guest)
    }

    pub(super) fn place(guest: &WebView, bounds: BrowserBounds) {
        let widget = guest.upcast_ref::<gtk::Widget>();
        let Some(window) = ancestor::<gtk::Window>(widget) else {
            return;
        };
        let overlay = overlay(&window);
        let app = app_webview(&window, widget);
        // CSS pixels belong to the app webview's zoomed viewport.
        let width = app
            .as_ref()
            .map(|view| view.allocated_width() as f64)
            .unwrap_or_else(|| window.allocated_width() as f64)
            .max(1.0);
        let height = app
            .as_ref()
            .map(|view| view.allocated_height() as f64)
            .unwrap_or_else(|| window.allocated_height() as f64)
            .max(1.0);
        let zoom = app.as_ref().map(WebViewExt::zoom_level).unwrap_or(1.0);
        let Ok(bounds) = super::fit(bounds, tauri::LogicalSize::new(width, height), zoom) else {
            return;
        };
        if !matches!(widget.parent(), Some(parent) if parent.is::<gtk::Overlay>()) {
            if let Some(parent) = widget
                .parent()
                .and_then(|parent| parent.downcast::<gtk::Container>().ok())
            {
                parent.remove(widget);
            }
            overlay.add_overlay(widget);
        }
        widget.set_halign(gtk::Align::Start);
        widget.set_valign(gtk::Align::Start);
        widget.set_hexpand(false);
        widget.set_vexpand(false);
        widget.set_margin_start(bounds.x.round() as i32);
        widget.set_margin_top(bounds.y.round() as i32);
        widget.set_size_request(
            bounds.width.round().max(1.0) as i32,
            bounds.height.round().max(1.0) as i32,
        );
        widget.show();
    }
}

/// Open a URL in the guest, creating the child webview on first use.
#[tauri::command]
pub async fn browser_open(
    caller: Webview,
    app: tauri::AppHandle,
    url: String,
    bounds: BrowserBounds,
    task_id: Option<String>,
) -> Result<BrowserStatus> {
    guard(&caller)?;
    let url = normalize_url(&url)?;
    validate(bounds)?;
    let window = caller.window();
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    // Accepted for the frontend contract; the guest is shared by the window
    // and never receives the calling task's identifier.
    let _ = task_id;
    update(&app, |s| {
        s.url = url.to_string();
        s.title = url.host_str().unwrap_or_default().into();
        s.loading = true;
        s.can_go_back = false;
        s.can_go_forward = false;
    });
    if let Some(view) = app.get_webview(LABEL) {
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        view.navigate(url).map_err(|e| e.to_string())?;
    } else {
        let generation = state.view_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let nav_app = app.clone();
        let builder = tauri::webview::WebviewBuilder::new(LABEL, tauri::WebviewUrl::External(url))
            .incognito(true)
            .devtools(false)
            .on_navigation(move |url| {
                if !current_view(&nav_app, generation) || !allowed_url(url) {
                    return false;
                }
                update(&nav_app, |s| {
                    s.url = url.to_string();
                    s.loading = true;
                });
                watch_loading(&nav_app, generation);
                true
            })
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_document_title_changed(move |view, title| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                update(view.app_handle(), |s| s.title = clip(&title, 300));
                sync_status(&view, generation);
            })
            .on_page_load(move |view, payload| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                update(view.app_handle(), |s| {
                    s.url = payload.url().to_string();
                    s.loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
                });
                sync_status(&view, generation);
            });
        let view = window
            .add_child(
                builder,
                tauri::LogicalPosition::new(bounds.x, bounds.y),
                tauri::LogicalSize::new(bounds.width, bounds.height),
            )
            .map_err(|e| {
                state.view_generation.fetch_add(1, Ordering::SeqCst);
                update(&app, |s| s.loading = false);
                format!("Could not open the browser: {e}")
            })?;
        view.show().map_err(|e| e.to_string())?;
        // The position passed to add_child is ignored on Linux; place once the
        // widget exists so every platform ends up at the same rectangle.
        position(&view, bounds)?;
    }
    state
        .status
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}

/// Move, show or hide the guest as the frontend layout changes.
#[tauri::command]
pub async fn browser_bounds(
    caller: Webview,
    app: tauri::AppHandle,
    bounds: BrowserBounds,
    visible: bool,
) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    // A layout pass can run before the guest exists or after it closed.
    // There is nothing to place: ignore the stale rectangle.
    let Some(view) = app.get_webview(LABEL) else {
        return Ok(());
    };
    if visible {
        // A hidden or collapsed pane measures 0x0; that is stale, not fatal.
        if validate(bounds).is_err() {
            return Ok(());
        }
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        let generation = state.view_generation.load(Ordering::SeqCst);
        sync_status(&view, generation);
    } else {
        view.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Toolbar history and reload operations.
#[tauri::command]
pub async fn browser_action(caller: Webview, app: tauri::AppHandle, action: String) -> Result<()> {
    guard(&caller)?;
    if !matches!(action.as_str(), "back" | "forward" | "reload" | "stop") {
        return Err("Unknown browser action.".into());
    }
    let generation = app
        .state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst);
    let view = guest(&app)?;
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::WebViewExt;
        let action = action.clone();
        view.with_webview(move |platform| {
            let native = platform.inner();
            match action.as_str() {
                "back" => native.go_back(),
                "forward" => native.go_forward(),
                "reload" => native.reload(),
                _ => native.stop_loading(),
            }
        })
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "linux"))]
    view.eval(match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => "window.stop()",
    })
    .map_err(|e| e.to_string())?;
    sync_status(&view, generation);
    Ok(())
}

/// Destroy the guest and reset the toolbar state.
#[tauri::command]
pub async fn browser_close(caller: Webview, app: tauri::AppHandle) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    state.view_generation.fetch_add(1, Ordering::SeqCst);
    if let Some(view) = app.get_webview(LABEL) {
        view.close().map_err(|e| e.to_string())?;
    }
    update(&app, |s| *s = BrowserStatus::default());
    Ok(())
}

// ---------------------------------------------------------------------------
// Agent control
// ---------------------------------------------------------------------------

/// The finite page interface handed to the agent tools.
const AGENT_SCRIPT: &str = include_str!("browser_agent.js");

/// Run a script in the guest and wait for the value the page returns.
///
/// The guest lives on the GTK main thread, so the script is queued there and
/// the answer comes back through a channel with a hard deadline: a page that
/// never returns must not hang the caller.
fn evaluate(app: &tauri::AppHandle, script: String) -> Result<String> {
    if app.get_webview(LABEL).is_none() {
        return Err("Open a page in the browser first.".into());
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let sender = Mutex::new(Some(sender));
    let host = app.clone();
    app.run_on_main_thread(move || {
        let Some(view) = host.get_webview(LABEL) else {
            return;
        };
        let _ = view.eval_with_callback(script, move |value| {
            if let Ok(mut sender) = sender.lock() {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(value);
                }
            }
        });
    })
    .map_err(|error| error.to_string())?;
    receiver
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "The browser did not answer in time.".to_string())
}

/// Agent-facing browser control: `read` the visible page, `click` an element,
/// `type` into a field, or navigate (`back`, `forward`, `reload`, `stop`).
///
/// This is the only way an agent touches the guest. Inputs are bounded and the
/// page, not the agent, decides what each selector resolves to; no agent text
/// is ever evaluated as code.
pub fn agent_control(
    app: &tauri::AppHandle,
    action: &str,
    selector: &str,
    text: &str,
) -> Result<serde_json::Value> {
    if !matches!(
        action,
        "read" | "click" | "type" | "back" | "forward" | "reload" | "stop"
    ) {
        return Err("Unknown browser operation.".into());
    }
    if selector.len() > 2048 || text.len() > 8192 {
        return Err("Browser input is too large.".into());
    }
    let args = serde_json::json!({ "action": action, "selector": selector, "text": text });
    let raw = evaluate(app, AGENT_SCRIPT.replace("__RALLY_ARGS__", &args.to_string()))?;
    if raw.len() > 128 * 1024 {
        return Err("Browser result is too large.".into());
    }
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "Could not read the browser page.".to_string())?;
    // Platform evaluate callbacks may encode the returned JSON string once.
    let value = match value.as_str() {
        Some(inner) => {
            serde_json::from_str(inner).map_err(|_| "Invalid browser result.".to_string())?
        }
        None => value,
    };
    if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> BrowserBounds {
        BrowserBounds {
            x,
            y,
            width,
            height,
            viewport: None,
        }
    }

    #[test]
    fn accepts_web_urls_and_local_servers_only() {
        assert_eq!(
            normalize_url("localhost:3000/page").unwrap().as_str(),
            "http://localhost:3000/page"
        );
        assert_eq!(
            normalize_url("example.com").unwrap().as_str(),
            "https://example.com/"
        );
        for input in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "file:/etc/passwd",
            "tauri://localhost",
            "https://user:pass@example.com",
            "data:text/html,hi",
            "https://example.com\n",
        ] {
            assert!(normalize_url(input).is_err(), "{input}");
        }
    }

    #[test]
    fn status_serializes_the_frontend_contract() {
        let status = BrowserStatus {
            url: "https://example.test/".into(),
            title: "Example".into(),
            loading: true,
            can_go_back: true,
            can_go_forward: false,
            picking: false,
        };
        let value = serde_json::to_value(status).unwrap();
        assert_eq!(value["url"], "https://example.test/");
        assert_eq!(value["canGoBack"], true);
        assert_eq!(value["canGoForward"], false);
        assert_eq!(value["picking"], false);
    }

    #[test]
    fn a_top_right_rectangle_stays_top_right() {
        let size = tauri::LogicalSize::new(1280.0, 800.0);
        let fitted = fit(bounds(880.0, 64.0, 360.0, 500.0), size, 1.0).unwrap();
        // No y flip and no clamp to the bottom: the rectangle is unchanged and
        // its bottom edge is still in the top half of the window.
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (880.0, 64.0, 360.0, 500.0)
        );
        assert!(fitted.y + fitted.height < size.height);
    }

    #[test]
    fn oversized_bounds_clamp_at_the_top_left() {
        let size = tauri::LogicalSize::new(1280.0, 800.0);
        let fitted = fit(bounds(1200.0, 700.0, 500.0, 500.0), size, 1.0).unwrap();
        assert_eq!((fitted.x, fitted.y), (1200.0, 700.0));
        assert_eq!((fitted.width, fitted.height), (80.0, 100.0));
    }

    #[test]
    fn viewport_size_converts_css_pixels_to_logical_pixels() {
        let mut rect = bounds(100.0, 40.0, 200.0, 120.0);
        rect.viewport = Some(BrowserViewport {
            width: 640.0,
            height: 400.0,
        });
        let fitted = fit(rect, tauri::LogicalSize::new(1280.0, 800.0), 1.0).unwrap();
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (200.0, 80.0, 400.0, 240.0)
        );
    }

    #[test]
    fn native_zoom_scales_bounds_without_a_reported_viewport() {
        let fitted = fit(
            bounds(100.0, 40.0, 200.0, 120.0),
            tauri::LogicalSize::new(1280.0, 800.0),
            1.25,
        )
        .unwrap();
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (125.0, 50.0, 250.0, 150.0)
        );
    }
}
