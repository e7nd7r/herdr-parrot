//! The sign-in page: what it names, what it escapes, and its headers.

use herdr_parrot::oauth::{
    authorize::{AuthorizeParams, CONSENT_HEADERS, ConsentPage},
    redirect::{AllowedRedirect, check},
};

use crate::support::CLIENT;

const PUBLIC_URL: &str = "https://laptop.example.ts.net";

fn redirect(uri: &str) -> AllowedRedirect {
    check(uri, &[uri.to_owned()]).unwrap()
}

fn params(redirect_uri: &str, state: &str) -> AuthorizeParams {
    AuthorizeParams {
        response_type: "code".into(),
        client_id: CLIENT.into(),
        redirect_uri: redirect_uri.into(),
        state: state.into(),
        code_challenge: "c".repeat(43),
        code_challenge_method: "S256".into(),
        resource: format!("{PUBLIC_URL}/mcp"),
    }
}

fn render(name: Option<&str>, redirect_uri: &str, state: &str) -> String {
    ConsentPage {
        client_name: name,
        client_host: "claude.ai",
        public_url: PUBLIC_URL,
        redirect: &redirect(redirect_uri),
        params: &params(redirect_uri, state),
        message: None,
    }
    .render()
}

const HOSTED: &str = "https://claude.ai/api/mcp/auth_callback";
const LOOPBACK: &str = "http://localhost:49152/callback";

#[test]
fn names_the_client_the_server_and_the_redirect_host() {
    let html = render(Some("Claude"), HOSTED, "s");
    assert!(html.contains("<bdi>Claude</bdi> (claude.ai) wants access to herdr-parrot at"));
    assert!(html.contains(PUBLIC_URL));
    assert!(html.contains("The sign-in result goes to <strong>claude.ai</strong>"));
    assert!(html.contains("herdr-parrot auth code"));
}

#[test]
fn a_client_without_a_name_is_shown_by_host() {
    assert!(render(None, HOSTED, "s").contains("claude.ai wants access to herdr-parrot at"));
}

#[test]
fn only_loopback_redirects_carry_the_warning() {
    let warning = "Any program on this computer can listen on that port";
    assert!(!render(Some("Claude"), HOSTED, "s").contains(warning));
    let html = render(Some("Claude Code"), LOOPBACK, "s");
    assert!(html.contains(warning));
    assert!(html.contains("only if you just started the sign-in from Claude Code"));
    assert!(html.contains("<strong>localhost:49152</strong>"));
}

#[test]
fn hostile_text_is_escaped_everywhere() {
    let hostile = r#""><script>alert('x')</script>&"#;
    let html = render(Some(hostile), HOSTED, hostile);
    assert!(!html.contains("<script"));
    assert!(!html.contains("alert('x')"));
    let escaped = "&quot;&gt;&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;&amp;";
    assert_eq!(html.matches(escaped).count(), 2);
}

#[test]
fn page_has_no_javascript_and_posts_every_parameter_back() {
    let html = render(Some("Claude"), LOOPBACK, "opaque-state");
    let lower = html.to_lowercase();
    for forbidden in ["<script", "javascript:", " onclick", " onload", " onsubmit"] {
        assert!(!lower.contains(forbidden), "{forbidden}");
    }
    assert!(html.contains(r#"<form method="post" action="/authorize">"#));
    for (name, value) in [
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", LOOPBACK),
        ("state", "opaque-state"),
        ("code_challenge", &"c".repeat(43)),
        ("code_challenge_method", "S256"),
        ("resource", "https://laptop.example.ts.net/mcp"),
    ] {
        let field = format!(r#"<input type="hidden" name="{name}" value="{value}">"#);
        assert!(html.contains(&field), "{field}");
    }
    assert!(html.contains(r#"name="code""#));
}

#[test]
fn headers_forbid_framing_and_caching() {
    for expected in [
        ("content-type", "text/html; charset=utf-8"),
        ("content-security-policy", "frame-ancestors 'none'"),
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
    ] {
        assert!(CONSENT_HEADERS.contains(&expected), "{expected:?}");
    }
}
