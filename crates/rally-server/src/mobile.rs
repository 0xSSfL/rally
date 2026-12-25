//! Built-in phone client (PWA), embedded in every binary.
//!
//! Pairing already existed (`rally pair` → `/auth/connect/<code>` → HttpOnly
//! cookie → redirect `/`), but `/` only rendered when the optional upstream
//! web-UI archive was embedded; otherwise the phone landed on a 404. This
//! module serves a small same-origin mobile client at `/mobile/` always, and
//! at `/` when no web-UI archive is present, so a phone can reach the PC's
//! sessions with zero extra installs. Provider credentials never leave the
//! PC: the phone only holds the pairing session cookie.

use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

const INDEX: &str = include_str!("mobile/index.html");
const APP_JS: &str = include_str!("mobile/app.js");
const STYLE: &str = include_str!("mobile/style.css");
const MANIFEST: &str = include_str!("mobile/manifest.webmanifest");
const SW: &str = include_str!("mobile/sw.js");
const ICON: &str = include_str!("mobile/icon.svg");

/// Whether `path` is one of the mobile client's own routes.
pub(crate) fn is_mobile_path(path: &str) -> bool {
    path == "/mobile" || path.starts_with("/mobile/")
}

/// Serve a mobile asset. `root_fallback` is true when no web-UI archive is
/// embedded, in which case `/` (where pairing redirects) is the phone UI.
pub(crate) fn serve(method: &Method, path: &str, root_fallback: bool) -> Option<Response> {
    let (body, mime): (&str, &str) = match path {
        "/mobile" | "/mobile/" | "/mobile/index.html" => (INDEX, "text/html; charset=utf-8"),
        "/mobile/app.js" => (APP_JS, "text/javascript; charset=utf-8"),
        "/mobile/style.css" => (STYLE, "text/css; charset=utf-8"),
        "/mobile/manifest.webmanifest" => (MANIFEST, "application/manifest+json"),
        "/mobile/sw.js" => (SW, "text/javascript; charset=utf-8"),
        "/mobile/icon.svg" => (ICON, "image/svg+xml"),
        "/" if root_fallback => (INDEX, "text/html; charset=utf-8"),
        _ => return None,
    };
    if method != Method::GET && method != Method::HEAD {
        return Some(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    let mut res = if method == Method::HEAD {
        StatusCode::OK.into_response()
    } else {
        (StatusCode::OK, body).into_response()
    };
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Same-origin only: the client talks to /api on this origin and renders
    // agent text via textContent, so a strict CSP costs nothing.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_shell_and_assets() {
        for path in ["/mobile/", "/mobile/app.js", "/mobile/style.css", "/mobile/manifest.webmanifest", "/mobile/sw.js", "/mobile/icon.svg"] {
            let res = serve(&Method::GET, path, false).expect(path);
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert!(res.headers().contains_key(header::CONTENT_SECURITY_POLICY));
        }
        assert!(serve(&Method::GET, "/mobile/nope", false).is_none());
        assert!(serve(&Method::GET, "/api/session", true).is_none());
    }

    #[test]
    fn root_is_phone_ui_only_without_web_archive() {
        assert!(serve(&Method::GET, "/", true).is_some());
        assert!(serve(&Method::GET, "/", false).is_none());
        assert_eq!(serve(&Method::POST, "/mobile/", false).unwrap().status(), StatusCode::METHOD_NOT_ALLOWED);
    }
}
