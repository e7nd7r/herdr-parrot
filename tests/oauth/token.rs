//! Both grants: PKCE, binding, rotation in families, reuse and revocation.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use herdr_parrot::oauth::{
    access::verify,
    authorize::CodeBinding,
    state::{StateStore, load_signing_key, load_tokens},
    token::{CodeGrant, GrantError, RefreshGrant, TokenResponse, TokenService},
};
use sha2::{Digest, Sha256};

use crate::support::{CLIENT, NOW, TempDir, identity};

const REDIRECT: &str = "http://localhost:49152/callback";
const DAY: u64 = 86_400;

struct Fixture {
    dir: TempDir,
    service: TokenService,
}

fn verifier() -> String {
    "v".repeat(43)
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new();
        let store = StateStore::open(dir.path()).unwrap();
        store.initialize(false).unwrap();
        Self {
            dir,
            service: TokenService::new(store, identity()),
        }
    }

    async fn code_for(&self, verifier: &str) -> String {
        self.code_at(verifier, NOW).await
    }

    async fn code_at(&self, verifier: &str, now: u64) -> String {
        let binding = CodeBinding {
            client_id: CLIENT.into(),
            redirect_uri: REDIRECT.into(),
            code_challenge: challenge(verifier),
            resource: identity().resource,
        };
        self.service.issue_code(binding, now).await.unwrap()
    }

    async fn grant(&self) -> CodeGrant {
        CodeGrant {
            code: self.code_for(&verifier()).await,
            client_id: CLIENT.into(),
            redirect_uri: REDIRECT.into(),
            resource: identity().resource,
            code_verifier: verifier(),
        }
    }

    async fn sign_in(&self) -> TokenResponse {
        self.service
            .exchange_code(self.grant().await, NOW)
            .await
            .unwrap()
    }

    async fn refresh(&self, token: &str, now: u64) -> Result<TokenResponse, GrantError> {
        self.service.refresh(refresh_grant(token), now).await
    }

    fn entries(&self) -> usize {
        load_tokens(self.dir.path()).unwrap().refresh_tokens.len()
    }

    fn access_ok(&self, response: &TokenResponse, now: u64) -> bool {
        let key = load_signing_key(self.dir.path()).unwrap();
        verify(&key, &response.access_token, &identity(), now).is_ok()
    }
}

fn refresh_grant(token: &str) -> RefreshGrant {
    RefreshGrant {
        refresh_token: token.into(),
        client_id: CLIENT.into(),
        resource: identity().resource,
    }
}

#[tokio::test]
async fn code_exchange_issues_a_working_pair_and_stores_only_a_hash() {
    let f = Fixture::new();
    let response = f.sign_in().await;
    assert!(f.access_ok(&response, NOW));
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["token_type"], "Bearer");
    assert_eq!(json["expires_in"], 3600);
    assert_eq!(json.as_object().unwrap().len(), 4);

    let tokens = load_tokens(f.dir.path()).unwrap().refresh_tokens;
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].expires_at, NOW + 30 * DAY);
    assert_eq!(tokens[0].client_id, CLIENT);
    let raw = f.dir.read("tokens.json");
    assert!(!raw.contains(&response.refresh_token));
    assert!(!raw.contains(&response.access_token));
    let shown = format!("{response:?}");
    assert!(!shown.contains(&response.refresh_token) && !shown.contains(&response.access_token));
}

#[tokio::test]
async fn malformed_verifiers_are_refused() {
    // Each verifier hashes to the stored challenge, so only the format check
    // can refuse it.
    for bad in [
        "v".repeat(42),
        "v".repeat(129),
        format!("{}!", "v".repeat(43)),
        String::new(),
    ] {
        let f = Fixture::new();
        let mut grant = f.grant().await;
        grant.code = f.code_for(&bad).await;
        grant.code_verifier = bad.clone();
        let result = f.service.exchange_code(grant, NOW).await;
        assert_eq!(result.unwrap_err(), GrantError::InvalidRequest, "{bad}");
    }
    for good in ["v".repeat(128), format!("{}-._~", "aZ09".repeat(10))] {
        let f = Fixture::new();
        let mut grant = f.grant().await;
        grant.code = f.code_for(&good).await;
        grant.code_verifier = good;
        f.service.exchange_code(grant, NOW).await.unwrap();
    }
}

#[tokio::test]
async fn wrong_verifier_client_redirect_or_resource_is_refused() {
    type Change = fn(&mut CodeGrant);
    let cases: [(Change, GrantError); 5] = [
        (
            |g| g.code_verifier = "w".repeat(43),
            GrantError::InvalidGrant,
        ),
        (
            |g| g.client_id = "https://claude.ai/other".into(),
            GrantError::InvalidClient,
        ),
        (
            |g| g.redirect_uri = "http://localhost:49153/callback".into(),
            GrantError::InvalidGrant,
        ),
        (
            |g| g.resource = "https://other.example/mcp".into(),
            GrantError::InvalidRequest,
        ),
        (|g| g.code = "unknown".into(), GrantError::InvalidGrant),
    ];
    for (change, expected) in cases {
        let f = Fixture::new();
        let mut grant = f.grant().await;
        change(&mut grant);
        assert_eq!(
            f.service.exchange_code(grant, NOW).await.unwrap_err(),
            expected
        );
        assert_eq!(f.entries(), 0);
    }
}

#[tokio::test]
async fn authorization_code_expires_after_60_seconds() {
    let f = Fixture::new();
    let late = f.grant().await;
    let result = f.service.exchange_code(late, NOW + 60).await;
    assert_eq!(result.unwrap_err(), GrantError::InvalidGrant);
    let in_time = f.grant().await;
    f.service.exchange_code(in_time, NOW + 59).await.unwrap();
}

#[tokio::test]
async fn reused_authorization_code_revokes_only_its_family() {
    let f = Fixture::new();
    let bystander = f.sign_in().await;
    let grant = f.grant().await;
    let first = f.service.exchange_code(grant.clone(), NOW).await.unwrap();
    let second = f.refresh(&first.refresh_token, NOW).await.unwrap();
    let reuse = f.service.exchange_code(grant, NOW + 1).await;
    assert_eq!(reuse.unwrap_err(), GrantError::InvalidGrant);
    let after = f.refresh(&second.refresh_token, NOW + 1).await;
    assert_eq!(after.unwrap_err(), GrantError::InvalidGrant);
    f.refresh(&bystander.refresh_token, NOW + 1).await.unwrap();
}

#[tokio::test]
async fn refresh_rotates_within_the_family() {
    let f = Fixture::new();
    let first = f.sign_in().await;
    let second = f.refresh(&first.refresh_token, NOW + DAY).await.unwrap();
    assert_ne!(first.refresh_token, second.refresh_token);
    assert!(f.access_ok(&second, NOW + DAY));
    let tokens = load_tokens(f.dir.path()).unwrap().refresh_tokens;
    assert_eq!(tokens.len(), 2);
    assert_eq!(tokens[0].family, tokens[1].family);
    assert_eq!((tokens[0].rotated, tokens[1].rotated), (true, false));
    assert_eq!(tokens[1].expires_at, NOW + 31 * DAY);
}

#[tokio::test]
async fn refresh_reuse_revokes_only_its_family() {
    let f = Fixture::new();
    let bystander = f.sign_in().await;
    let first = f.sign_in().await;
    let second = f.refresh(&first.refresh_token, NOW).await.unwrap();
    let reuse = f.refresh(&first.refresh_token, NOW).await;
    assert_eq!(reuse.unwrap_err(), GrantError::InvalidGrant);
    let newest = f.refresh(&second.refresh_token, NOW).await;
    assert_eq!(newest.unwrap_err(), GrantError::InvalidGrant);
    f.refresh(&bystander.refresh_token, NOW).await.unwrap();
}

#[tokio::test]
async fn an_expired_rotated_token_does_not_revoke_its_family() {
    let f = Fixture::new();
    let first = f.sign_in().await;
    let day_20 = NOW + 20 * DAY;
    let second = f.refresh(&first.refresh_token, day_20).await.unwrap();
    // Nothing was written since, so the expired entry is still in the file.
    let day_30 = NOW + 30 * DAY;
    let late = f.refresh(&first.refresh_token, day_30).await;
    assert_eq!(late.unwrap_err(), GrantError::InvalidGrant);
    f.refresh(&second.refresh_token, day_30).await.unwrap();
}

#[tokio::test]
async fn refresh_refuses_expired_unknown_and_mismatched_requests() {
    let f = Fixture::new();
    let response = f.sign_in().await;
    let token = &response.refresh_token;
    let expired = f.refresh(token, NOW + 30 * DAY).await;
    assert_eq!(expired.unwrap_err(), GrantError::InvalidGrant);
    let unknown = f.refresh("unknown", NOW).await;
    assert_eq!(unknown.unwrap_err(), GrantError::InvalidGrant);

    let mut other_client = refresh_grant(token);
    other_client.client_id = "https://claude.ai/other".into();
    let result = f.service.refresh(other_client, NOW).await;
    assert_eq!(result.unwrap_err(), GrantError::InvalidClient);
    let mut other_resource = refresh_grant(token);
    other_resource.resource = "https://other.example/mcp".into();
    let result = f.service.refresh(other_resource, NOW).await;
    assert_eq!(result.unwrap_err(), GrantError::InvalidRequest);

    // None of the refusals consumed the token.
    f.refresh(token, NOW + 30 * DAY - 1).await.unwrap();
}

#[tokio::test]
async fn every_write_drops_expired_entries() {
    let f = Fixture::new();
    let stale = f.sign_in().await;
    let later = NOW + 20 * DAY;
    let grant = CodeGrant {
        code: f.code_at(&verifier(), later).await,
        ..f.grant().await
    };
    let live = f.service.exchange_code(grant.clone(), later).await.unwrap();
    assert_eq!(f.entries(), 2, "nothing has expired yet");

    // The first token expires; a refresh of the second one drops it.
    let after = NOW + 30 * DAY;
    f.refresh(&live.refresh_token, after).await.unwrap();
    assert_eq!(f.entries(), 2, "the rotated token and its successor");
    let unknown = f.refresh(&stale.refresh_token, after).await;
    assert_eq!(unknown.unwrap_err(), GrantError::InvalidGrant);

    // Issuing a new family drops the rotated token once it has expired too.
    let much_later = later + 30 * DAY;
    let grant = CodeGrant {
        code: f.code_at(&verifier(), much_later).await,
        ..grant
    };
    let newest = f.service.exchange_code(grant, much_later).await.unwrap();
    assert_eq!(f.entries(), 2);

    // Revoking a family drops expired entries of the others.
    let end = after + 30 * DAY;
    f.refresh(&newest.refresh_token, end - 1).await.unwrap();
    assert_eq!(f.entries(), 3);
    let reuse = f.refresh(&newest.refresh_token, end).await;
    assert_eq!(reuse.unwrap_err(), GrantError::InvalidGrant);
    assert_eq!(f.entries(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_refreshes_of_one_token_succeed_at_most_once() {
    let f = Fixture::new();
    let first = f.sign_in().await;
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let service = f.service.clone();
        let grant = refresh_grant(&first.refresh_token);
        tasks.spawn(async move { service.refresh(grant, NOW).await.is_ok() });
    }
    let results = tasks.join_all().await;
    assert_eq!(results.into_iter().filter(|ok| *ok).count(), 1);
    assert_eq!(
        f.entries(),
        0,
        "the losers were reuses, so the family is gone"
    );
}

#[tokio::test]
async fn revoke_fails_every_token_and_pending_code_at_once() {
    let f = Fixture::new();
    let response = f.sign_in().await;
    let pending = f.grant().await;
    f.service.revoke_all().await.unwrap();
    assert!(!f.access_ok(&response, NOW));
    let refresh = f.refresh(&response.refresh_token, NOW).await;
    assert_eq!(refresh.unwrap_err(), GrantError::InvalidGrant);
    let exchange = f.service.exchange_code(pending, NOW).await;
    assert_eq!(exchange.unwrap_err(), GrantError::InvalidGrant);
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_racing_a_refresh_stays_revoked() {
    for round in 0..20 {
        let f = Fixture::new();
        let response = f.sign_in().await;
        let service = f.service.clone();
        let grant = refresh_grant(&response.refresh_token);
        let refresh = tokio::spawn(async move { service.refresh(grant, NOW).await });
        // Half the rounds drop the request mid-flight, as a disconnecting
        // client does; its write must not land after the revoke.
        if round % 2 == 0 {
            tokio::task::yield_now().await;
            refresh.abort();
        }
        f.service.revoke_all().await.unwrap();
        if let Ok(Ok(raced)) = refresh.await {
            assert!(!f.access_ok(&raced, NOW));
            assert!(f.refresh(&raced.refresh_token, NOW).await.is_err());
        }
        assert_eq!(f.entries(), 0);
    }
}

#[tokio::test]
async fn an_unwritable_state_file_never_yields_tokens() {
    let f = Fixture::new();
    let first = f.sign_in().await;
    std::fs::write(f.dir.file("tokens.json"), "broken").unwrap();
    let refresh = f.refresh(&first.refresh_token, NOW).await;
    assert_eq!(refresh.unwrap_err(), GrantError::Internal);
    let grant = f.grant().await;
    let exchange = f.service.exchange_code(grant, NOW).await;
    assert_eq!(exchange.unwrap_err(), GrantError::Internal);
}

#[test]
fn error_codes_are_the_registered_ones() {
    for (error, code) in [
        (GrantError::InvalidRequest, Some("invalid_request")),
        (GrantError::InvalidGrant, Some("invalid_grant")),
        (GrantError::InvalidClient, Some("invalid_client")),
        (
            GrantError::UnsupportedGrantType,
            Some("unsupported_grant_type"),
        ),
        (GrantError::Internal, None),
    ] {
        assert_eq!(error.code(), code);
    }
}
