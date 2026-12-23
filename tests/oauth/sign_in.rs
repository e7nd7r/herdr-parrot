//! The one-time sign-in code, its limits, and the limit per client address.

use std::{
    collections::HashSet,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use herdr_parrot::oauth::authorize::{MAX_ADDRESSES, RateLimiter, SignInCheck, SignInCode};
use tokio::task::JoinSet;

const MINUTE: Duration = Duration::from_mins(1);
const WRONG: &str = "AAAA-AAAA";

#[tokio::test]
async fn code_is_8_unambiguous_characters_and_differs_each_time() {
    let codes = SignInCode::default();
    let mut seen = HashSet::new();
    for _ in 0..200 {
        let code = codes.issue(Instant::now()).await.unwrap();
        let (left, right) = code.split_once('-').unwrap();
        assert_eq!((left.len(), right.len()), (4, 4), "{code}");
        assert!(!code.contains(['0', '1', 'I', 'L', 'O']), "{code}");
        assert!(seen.insert(code));
    }
}

#[tokio::test]
async fn code_works_once_however_it_is_typed() {
    let codes = SignInCode::default();
    let now = Instant::now();
    for retype in [
        |code: &str| code.to_owned(),
        |code: &str| code.to_lowercase(),
        |code: &str| format!(" {} ", code.replace('-', " ")),
        |code: &str| code.replace('-', ""),
    ] {
        let typed = retype(&codes.issue(now).await.unwrap());
        assert_eq!(codes.redeem(&typed, now).await, SignInCheck::Accepted);
        assert_eq!(codes.redeem(&typed, now).await, SignInCheck::NoCode);
    }
}

#[tokio::test]
async fn code_expires_after_5_minutes() {
    let codes = SignInCode::default();
    let now = Instant::now();
    let code = codes.issue(now).await.unwrap();
    let late = now + 5 * MINUTE;
    assert_eq!(codes.redeem(&code, late).await, SignInCheck::NoCode);
    let code = codes.issue(now).await.unwrap();
    let in_time = now + Duration::from_secs(299);
    assert_eq!(codes.redeem(&code, in_time).await, SignInCheck::Accepted);
}

#[tokio::test]
async fn a_new_code_replaces_the_old_one_and_clearing_forgets_it() {
    let codes = SignInCode::default();
    let now = Instant::now();
    let old = codes.issue(now).await.unwrap();
    let new = codes.issue(now).await.unwrap();
    assert_eq!(codes.redeem(&old, now).await, SignInCheck::Wrong);
    assert_eq!(codes.redeem(&new, now).await, SignInCheck::Accepted);
    let cleared = codes.issue(now).await.unwrap();
    codes.clear().await;
    assert_eq!(codes.redeem(&cleared, now).await, SignInCheck::NoCode);
}

#[tokio::test]
async fn the_fifth_guess_may_be_right_and_a_sixth_is_refused() {
    let codes = SignInCode::default();
    let now = Instant::now();
    for (wrong_guesses, expected) in [(4, SignInCheck::Accepted), (5, SignInCheck::NoCode)] {
        let code = codes.issue(now).await.unwrap();
        for _ in 0..wrong_guesses {
            assert_eq!(codes.redeem(WRONG, now).await, SignInCheck::Wrong);
        }
        assert_eq!(codes.redeem(&code, now).await, expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn twenty_parallel_wrong_guesses_check_at_most_five() {
    let codes = Arc::new(SignInCode::default());
    let now = Instant::now();
    let code = codes.issue(now).await.unwrap();
    let mut guesses = JoinSet::new();
    for _ in 0..20 {
        let codes = Arc::clone(&codes);
        guesses.spawn(async move { codes.redeem(WRONG, now).await });
    }
    let results = guesses.join_all().await;
    let checked = results.iter().filter(|r| **r == SignInCheck::Wrong).count();
    assert_eq!(checked, 5);
    assert_eq!(codes.redeem(&code, now).await, SignInCheck::NoCode);
}

#[test]
fn five_attempts_per_address_in_any_ten_minutes() {
    let limiter = RateLimiter::new(5);
    let start = Instant::now();
    let ip: IpAddr = "203.0.113.7".parse().unwrap();
    for minute in 0..5 {
        assert!(limiter.allow(ip, start + minute * MINUTE));
    }
    assert!(!limiter.allow(ip, start + 9 * MINUTE));
    assert!(limiter.allow("203.0.113.8".parse().unwrap(), start + 9 * MINUTE));
    // The first attempt has left the window; refused ones never entered it.
    assert!(limiter.allow(ip, start + 10 * MINUTE));
    assert!(!limiter.allow(ip, start + 10 * MINUTE));
}

#[test]
fn the_limiter_remembers_a_bounded_number_of_addresses() {
    let limiter = RateLimiter::new(5);
    let start = Instant::now();
    let address = |n: usize| IpAddr::from(u32::try_from(n).unwrap().to_be_bytes());
    for n in 0..MAX_ADDRESSES {
        assert!(limiter.allow(address(n), start));
    }
    // Full: strangers are refused, known addresses keep their allowance.
    assert!(!limiter.allow(address(MAX_ADDRESSES), start + 9 * MINUTE));
    assert!(limiter.allow(address(0), start + 9 * MINUTE));
    // Addresses whose attempts have all left the window make room again.
    assert!(limiter.allow(address(MAX_ADDRESSES), start + 11 * MINUTE));
}

#[test]
fn an_ipv6_network_counts_as_one_address() {
    let limiter = RateLimiter::new(5);
    let now = Instant::now();
    let allow = |address: &str| limiter.allow(address.parse().unwrap(), now);
    for n in 0..5 {
        assert!(allow(&format!("2001:db8:1:2:{n}::{n}")));
    }
    assert!(!allow("2001:db8:1:2:ffff:ffff:ffff:ffff"));
    assert!(allow("2001:db8:1:3::1"));
    // IPv4 addresses written as IPv6 stay apart from each other.
    for n in 0..6 {
        assert!(allow(&format!("::ffff:203.0.113.{n}")));
    }
}
