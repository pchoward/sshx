//! Parsers for saved sessions from other clients.

pub mod openssh;
pub mod putty;
mod registry;
pub mod winscp;

fn decode_name(name: &str) -> String {
    let mut input = name.as_bytes();
    let mut decoded = Vec::with_capacity(input.len());
    while let [first, rest @ ..] = input {
        if let [b'%', hi, lo, tail @ ..] = input
            && let (Some(hi), Some(lo)) =
                (char::from(*hi).to_digit(16), char::from(*lo).to_digit(16))
        {
            decoded.push((hi * 16 + lo) as u8);
            input = tail;
            continue;
        }
        decoded.push(*first);
        input = rest;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
