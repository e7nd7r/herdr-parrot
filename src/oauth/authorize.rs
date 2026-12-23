//! Sign-in: the page shown to the user and the authorization codes it yields.

use std::{borrow::Cow, collections::HashMap, fmt::Write as _};

use super::{random_token, redirect::AllowedRedirect, sha256_hex};

/// Seconds an authorization code stays redeemable.
pub const AUTHORIZATION_CODE_TTL: u64 = 60;

/// Response headers of the sign-in page. Framing would let another site
/// trick the user into approving; caching would keep the request's parameters.
pub const CONSENT_HEADERS: [(&str, &str); 4] = [
    ("content-type", "text/html; charset=utf-8"),
    ("content-security-policy", "frame-ancestors 'none'"),
    ("x-frame-options", "DENY"),
    ("cache-control", "no-store"),
];

/// Parameters of an authorization request, posted back by the page's form.
#[derive(Clone)]
pub struct AuthorizeParams {
    /// `code`.
    pub response_type: String,
    /// URL of the client's metadata document.
    pub client_id: String,
    /// Where the result goes.
    pub redirect_uri: String,
    /// Opaque client value, returned unchanged.
    pub state: String,
    /// PKCE challenge.
    pub code_challenge: String,
    /// `S256`.
    pub code_challenge_method: String,
    /// Resource the token is for.
    pub resource: String,
}

/// The sign-in page. Static HTML without scripts; every value is escaped.
pub struct ConsentPage<'a> {
    /// Name from the client's document, if it has one.
    pub client_name: Option<&'a str>,
    /// Host of the client's document: the part of its identity that is verified.
    pub client_host: &'a str,
    /// This server's public URL.
    pub public_url: &'a str,
    /// Where the sign-in result goes.
    pub redirect: &'a AllowedRedirect,
    /// The request, repeated as hidden fields.
    pub params: &'a AuthorizeParams,
    /// Shown above the form, for example after a wrong code.
    pub message: Option<&'a str>,
}

impl ConsentPage<'_> {
    /// The complete HTML document.
    #[must_use]
    pub fn render(&self) -> String {
        let client_host = escape(self.client_host);
        // `bdi` keeps right-to-left characters in the name from reordering the
        // verified host next to it.
        let client = match self.client_name {
            Some(name) => format!("<bdi>{}</bdi> ({client_host})", escape(name)),
            None => client_host.into_owned(),
        };
        let mut html = format!(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>Sign in to herdr-parrot</title>\n</head>\n<body>\n\
             <h1>Sign in to herdr-parrot</h1>\n\
             <p>{client} wants access to herdr-parrot at {}.</p>\n\
             <p>The sign-in result goes to <strong>{}</strong>.</p>\n",
            escape(self.public_url),
            escape(self.redirect.host()),
        );
        if self.redirect.is_loopback() {
            html.push_str(
                "<p><strong>Warning:</strong> the result goes to a program on this computer. \
                 Any program on this computer can listen on that port, so approve \
                 only if you just started the sign-in from Claude Code.</p>\n",
            );
        }
        if let Some(message) = self.message {
            let _ = writeln!(html, "<p role=\"alert\">{}</p>", escape(message));
        }
        html.push_str("<form method=\"post\" action=\"/authorize\">\n");
        let params = self.params;
        for (name, value) in [
            ("response_type", &params.response_type),
            ("client_id", &params.client_id),
            ("redirect_uri", &params.redirect_uri),
            ("state", &params.state),
            ("code_challenge", &params.code_challenge),
            ("code_challenge_method", &params.code_challenge_method),
            ("resource", &params.resource),
        ] {
            let value = escape(value);
            let _ = writeln!(
                html,
                "<input type=\"hidden\" name=\"{name}\" value=\"{value}\">"
            );
        }
        html.push_str(
            "<p><label>Code from <code>herdr-parrot auth code</code> on your laptop:\n\
             <input type=\"text\" name=\"code\" required autofocus autocomplete=\"off\" \
             autocapitalize=\"characters\" spellcheck=\"false\"></label></p>\n\
             <button type=\"submit\">Approve</button>\n</form>\n</body>\n</html>\n",
        );
        html
    }
}

/// Escapes text for HTML content and quoted attribute values.
fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(['&', '<', '>', '"', '\'']) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// What an authorization code is bound to; redemption must present the same.
#[derive(Debug, Clone)]
pub struct CodeBinding {
    /// Client the code was issued to.
    pub client_id: String,
    /// Exact redirect URI, port included.
    pub redirect_uri: String,
    /// S256 challenge.
    pub code_challenge: String,
    /// Resource the token is for.
    pub resource: String,
}

pub(super) struct CodeRecord {
    pub(super) binding: CodeBinding,
    pub(super) expires_at: u64,
    /// Refresh-token family the code produced. Kept so that a second
    /// redemption, a sign that the code leaked, can revoke it.
    pub(super) redeemed_as: Option<String>,
}

/// Outstanding authorization codes, in memory only, keyed by hash.
#[derive(Default)]
pub(super) struct AuthorizationCodes(HashMap<String, CodeRecord>);

impl AuthorizationCodes {
    pub(super) fn issue(
        &mut self,
        binding: CodeBinding,
        now: u64,
    ) -> Result<String, getrandom::Error> {
        self.0.retain(|_, record| record.expires_at > now);
        let code = random_token()?;
        let expires_at = now + AUTHORIZATION_CODE_TTL;
        self.0.insert(
            sha256_hex(&code),
            CodeRecord {
                binding,
                expires_at,
                redeemed_as: None,
            },
        );
        Ok(code)
    }

    pub(super) fn get_mut(&mut self, code: &str) -> Option<&mut CodeRecord> {
        self.0.get_mut(&sha256_hex(code))
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
