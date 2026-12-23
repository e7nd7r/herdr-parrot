//! Which redirect URIs may receive an authorization code.

/// Callbacks of the hosted Claude apps, matched as exact strings.
const HOSTED: [(&str, &str); 2] = [
    ("https://claude.ai/api/mcp/auth_callback", "claude.ai"),
    ("https://claude.com/api/mcp/auth_callback", "claude.com"),
];

const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// A redirect URI that passed [`check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedRedirect {
    uri: String,
    host: String,
    loopback: bool,
}

impl AllowedRedirect {
    /// The URI exactly as requested, port included.
    #[must_use]
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Host, with the port if there is one, for showing to the user.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether the result goes to a program on the user's own computer.
    #[must_use]
    pub fn is_loopback(&self) -> bool {
        self.loopback
    }
}

/// Accepts `requested` only if the client lists it and it is one of the hosted
/// callbacks or an `http` loopback URI. A native app listens on whatever port
/// is free, so the port is ignored for loopback and nothing else is.
#[must_use]
pub fn check(requested: &str, listed: &[String]) -> Option<AllowedRedirect> {
    if let Some((uri, host)) = HOSTED.iter().find(|(uri, _)| *uri == requested) {
        return listed
            .iter()
            .any(|entry| entry == uri)
            .then(|| AllowedRedirect {
                uri: requested.to_owned(),
                host: (*host).to_owned(),
                loopback: false,
            });
    }
    let target = Loopback::parse(requested)?;
    listed
        .iter()
        .filter_map(|entry| Loopback::parse(entry))
        .any(|entry| entry.host == target.host && entry.path == target.path)
        .then(|| AllowedRedirect {
            uri: requested.to_owned(),
            host: target.authority.to_owned(),
            loopback: true,
        })
}

/// An `http` loopback URI, split without normalizing. A URL parser would turn
/// spellings such as `127.1` or `LOCALHOST` into an allowed host, and the
/// browser that follows the redirect may read them differently.
struct Loopback<'a> {
    authority: &'a str,
    host: &'a str,
    path: &'a str,
}

impl<'a> Loopback<'a> {
    fn parse(uri: &'a str) -> Option<Self> {
        let suspicious = |b: u8| !b.is_ascii_graphic() || matches!(b, b'\\' | b'#');
        if uri.bytes().any(suspicious) {
            return None;
        }
        let rest = uri.strip_prefix("http://")?;
        let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let host = LOOPBACK_HOSTS.into_iter().find_map(|host| {
            let port = authority.strip_prefix(host)?;
            (port.is_empty() || is_port(port.strip_prefix(':')?)).then(|| &authority[..host.len()])
        })?;
        Some(Self {
            authority,
            host,
            path,
        })
    }
}

fn is_port(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u16>().is_ok_and(|port| port != 0)
}
