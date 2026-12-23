//! Redirect URI rules: the two hosted callbacks exactly, or loopback on any port.

use herdr_parrot::oauth::redirect::check;

const HOSTED: &str = "https://claude.ai/api/mcp/auth_callback";

fn listed(uris: &[&str]) -> Vec<String> {
    uris.iter().map(ToString::to_string).collect()
}

#[test]
fn hosted_callbacks_match_exactly() {
    for uri in [HOSTED, "https://claude.com/api/mcp/auth_callback"] {
        let allowed = check(uri, &listed(&[uri])).unwrap();
        assert_eq!(allowed.uri(), uri);
        assert!(!allowed.is_loopback());
    }
    assert_eq!(
        check(HOSTED, &listed(&[HOSTED])).unwrap().host(),
        "claude.ai"
    );
}

#[test]
fn hosted_variants_are_refused_even_when_the_client_lists_them() {
    for uri in [
        "https://claude.ai/api/mcp/auth_callback/",
        "https://claude.ai/api/mcp/auth_callback?x=1",
        "https://claude.ai/api/mcp/auth_callback#f",
        "https://claude.ai:443/api/mcp/auth_callback",
        "https://user@claude.ai/api/mcp/auth_callback",
        "https://CLAUDE.ai/api/mcp/auth_callback",
        "http://claude.ai/api/mcp/auth_callback",
        "https://claude.ai.evil.example/api/mcp/auth_callback",
    ] {
        assert!(check(uri, &listed(&[uri])).is_none(), "{uri}");
    }
}

#[test]
fn a_redirect_the_client_does_not_list_is_refused() {
    assert!(check(HOSTED, &listed(&["http://localhost/callback"])).is_none());
    assert!(check("http://localhost:4000/callback", &listed(&[HOSTED])).is_none());
    assert!(check(HOSTED, &[]).is_none());
}

#[test]
fn loopback_ignores_the_port() {
    for host in ["localhost", "127.0.0.1", "[::1]"] {
        let entry = listed(&[&format!("http://{host}/callback")]);
        for port in ["", ":1", ":49152", ":65535"] {
            let uri = format!("http://{host}{port}/callback");
            let allowed = check(&uri, &entry).unwrap_or_else(|| panic!("{uri}"));
            assert_eq!(allowed.uri(), uri);
            assert_eq!(allowed.host(), format!("{host}{port}"));
            assert!(allowed.is_loopback());
        }
    }
    let with_port = listed(&["http://localhost:3118/callback"]);
    assert!(check("http://localhost:4000/callback", &with_port).is_some());
}

#[test]
fn loopback_host_and_path_must_match_the_listed_entry() {
    let entry = listed(&["http://localhost/callback"]);
    for uri in [
        "http://127.0.0.1:4000/callback",
        "http://localhost:4000/other",
        "http://localhost:4000/callback/",
        "http://localhost:4000/callback?x=1",
        "http://localhost:4000/x/../callback",
        "http://localhost:4000",
    ] {
        assert!(check(uri, &entry).is_none(), "{uri}");
    }
}

#[test]
fn lookalikes_are_refused_even_when_the_client_lists_them() {
    for uri in [
        "http://evil.example/callback",
        "http://10.0.0.1/callback",
        "http://localhost.evil.example/callback",
        "http://127.0.0.1.evil.example/callback",
        "https://evil/127.0.0.1/callback",
        "https://localhost/callback",
        "http://localhost@evil.example/callback",
        "http://user@localhost/callback",
        "http://localhost:pw@evil.example/callback",
        "http://localhost:80@evil.example/callback",
        "http://localhost\\@evil.example/callback",
        "http://evil.example#@localhost/callback",
        "http://localhost/callback#fragment",
        "http://localhost/call\r\nback",
        "http://localhost/call back",
        "http://localhost/call\\back",
        "http://localhost:/callback",
        "http://localhost:0/callback",
        "http://localhost:65536/callback",
        "http://localhost:+80/callback",
        "http://LOCALHOST/callback",
        "http://127.1/callback",
        "http://2130706433/callback",
        "http://127.0.0.2/callback",
        "http://0.0.0.0/callback",
        "http://[::]/callback",
        "http://::1/callback",
        "http://localhost./callback",
        "javascript:alert(1)",
        "claude://callback",
        "",
    ] {
        assert!(check(uri, &listed(&[uri])).is_none(), "{uri:?}");
    }
}
