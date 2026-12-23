//! Access tokens: only unexpired tokens signed with the current key, for this
//! issuer and audience, are accepted.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use herdr_parrot::oauth::access::{
    AccessClaims, AccessError, ServerIdentity, SigningKey, sign, verify,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::support::{CLIENT, NOW, identity};

const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

fn key() -> SigningKey {
    SigningKey::from_hex(KEY_HEX).unwrap()
}

fn check(token: &str, now: u64) -> Result<AccessClaims, AccessError> {
    verify(&key(), token, &identity(), now)
}

fn token() -> String {
    sign(&key(), &AccessClaims::new(&identity(), CLIENT, NOW))
}

/// Signs arbitrary bytes independently of the code under test.
fn signed(payload: &[u8]) -> String {
    let payload = URL_SAFE_NO_PAD.encode(payload);
    let raw_key: Vec<u8> = (0..32).collect();
    let mut mac = Hmac::<Sha256>::new_from_slice(&raw_key).unwrap();
    mac.update(payload.as_bytes());
    format!(
        "{payload}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

#[test]
fn valid_token_round_trips_with_the_documented_claims() {
    let claims = check(&token(), NOW).unwrap();
    assert_eq!(claims.iss, "https://laptop.example.ts.net");
    assert_eq!(claims.aud, "https://laptop.example.ts.net/mcp");
    assert_eq!(claims.client_id, CLIENT);
    assert_eq!((claims.iat, claims.exp), (NOW, NOW + 3600));
}

#[test]
fn format_is_payload_dot_hmac_sha256_of_the_encoded_payload() {
    let token = token();
    let payload = token.split('.').next().unwrap();
    assert_eq!(signed(&URL_SAFE_NO_PAD.decode(payload).unwrap()), token);
}

#[test]
fn oversized_token_is_rejected_even_when_correctly_signed() {
    let mut claims = AccessClaims::new(&identity(), CLIENT, NOW);
    claims.client_id = "x".repeat(4096);
    assert_eq!(
        check(&sign(&key(), &claims), NOW),
        Err(AccessError::TooLarge)
    );
}

#[test]
fn token_must_have_exactly_two_non_empty_parts() {
    let token = token();
    for bad in ["", ".", "a", "a.", ".a", "a.b.c", &format!("{token}.x")] {
        assert_eq!(check(bad, NOW), Err(AccessError::Malformed), "{bad:?}");
    }
}

#[test]
fn bad_mac_is_rejected_before_the_payload_is_parsed() {
    let garbage = signed(b"not json");
    // Correctly signed garbage reaches the parser...
    assert_eq!(check(&garbage, NOW), Err(AccessError::Malformed));
    // ...while the same garbage with a wrong MAC stops at the MAC.
    let payload = garbage.split('.').next().unwrap();
    let forged = format!("{payload}.{}", URL_SAFE_NO_PAD.encode([0u8; 32]));
    assert_eq!(check(&forged, NOW), Err(AccessError::BadSignature));
}

#[test]
fn altered_payload_or_truncated_mac_is_rejected() {
    let token = token();
    let (_, mac) = token.split_once('.').unwrap();
    let mut claims = AccessClaims::new(&identity(), CLIENT, NOW);
    claims.exp += 1;
    let other = sign(&key(), &claims);
    let (payload, _) = other.split_once('.').unwrap();
    assert_eq!(
        check(&format!("{payload}.{mac}"), NOW),
        Err(AccessError::BadSignature)
    );

    let (payload, mac) = token.split_once('.').unwrap();
    let short = URL_SAFE_NO_PAD.encode(&URL_SAFE_NO_PAD.decode(mac).unwrap()[..16]);
    assert_eq!(
        check(&format!("{payload}.{short}"), NOW),
        Err(AccessError::BadSignature)
    );
}

#[test]
fn wrong_issuer_and_wrong_audience_are_rejected() {
    let mut claims = AccessClaims::new(&identity(), CLIENT, NOW);
    claims.iss = "https://other.example".into();
    assert_eq!(
        check(&sign(&key(), &claims), NOW),
        Err(AccessError::WrongIssuer)
    );

    let mut claims = AccessClaims::new(&identity(), CLIENT, NOW);
    claims.aud = "https://laptop.example.ts.net".into();
    assert_eq!(
        check(&sign(&key(), &claims), NOW),
        Err(AccessError::WrongAudience)
    );

    let moved = ServerIdentity::from_public_url("https://moved.example");
    assert!(verify(&key(), &token(), &moved, NOW).is_err());
}

#[test]
fn time_is_checked_without_skew() {
    let token = token();
    assert!(check(&token, NOW + 3599).is_ok());
    assert_eq!(check(&token, NOW + 3600), Err(AccessError::Expired));
    assert_eq!(check(&token, NOW - 1), Err(AccessError::IssuedInFuture));
}

#[test]
fn rotated_key_rejects_older_tokens() {
    let other = SigningKey::generate().unwrap();
    assert_eq!(
        verify(&other, &token(), &identity(), NOW),
        Err(AccessError::BadSignature)
    );
}

#[test]
fn debug_output_hides_the_key() {
    let shown = format!("{:?}", key());
    assert!(!shown.contains("0001"), "{shown}");
    assert!(!shown.contains("0, 1, 2"), "{shown}");
}
