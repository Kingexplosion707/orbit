//! The part of Orbit both ends share: messages, framing, pinned TLS, files.
pub mod link;
pub mod msg;
pub mod tls;

pub use link::{safe_name, unique_path, Event, Link};
pub use msg::*;

pub const PORT: u16 = 47810;
pub const ALPN: &[u8] = b"orbit/1";

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// `n` random bytes as hex.
pub fn random_hex(n: usize) -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = vec![0u8; n];
    SystemRandom::new().fill(&mut b).expect("system random");
    hex(&b)
}

pub fn sha256_hex(b: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, b).as_ref())
}
