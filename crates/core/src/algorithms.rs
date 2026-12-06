//! Per-session algorithm preferences.
//!
//! `Modern` is russh's safe default. `Legacy` keeps every modern algorithm
//! first and *appends* the old ones that network appliances often need, so a
//! modern server still negotiates a modern algorithm. The UI must show a
//! warning when a session has legacy algorithms enabled.

use std::borrow::Cow;

use russh::keys::Algorithm;
use russh::{Preferred, cipher, kex, mac};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlgorithmProfile {
    #[default]
    Modern,
    /// Opt-in: adds SHA-1 key exchange, `ssh-rsa` (SHA-1) host keys,
    /// CBC ciphers and `hmac-sha1`.
    Legacy,
}

pub const LEGACY_KEX: &[kex::Name] = &[kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

pub const LEGACY_CIPHERS: &[cipher::Name] = &[
    cipher::AES_128_CBC,
    cipher::AES_192_CBC,
    cipher::AES_256_CBC,
    cipher::TRIPLE_DES_CBC,
];

pub const LEGACY_MACS: &[mac::Name] = &[mac::HMAC_SHA1];

impl AlgorithmProfile {
    pub fn preferred(self) -> Preferred {
        let base = Preferred::default();
        match self {
            AlgorithmProfile::Modern => base,
            AlgorithmProfile::Legacy => {
                let mut kex_list = base.kex.to_vec();
                kex_list.extend_from_slice(LEGACY_KEX);
                let mut key = base.key.to_vec();
                let sha1_rsa = Algorithm::Rsa { hash: None };
                if !key.contains(&sha1_rsa) {
                    key.push(sha1_rsa);
                }
                // keep SHA-2 RSA variants ahead of plain ssh-rsa
                key.sort_by_key(|a| matches!(a, Algorithm::Rsa { hash: None }));
                let mut ciphers = base.cipher.to_vec();
                ciphers.extend_from_slice(LEGACY_CIPHERS);
                let mut macs = base.mac.to_vec();
                for m in LEGACY_MACS {
                    if !macs.contains(m) {
                        macs.push(*m);
                    }
                }
                Preferred {
                    kex: Cow::Owned(kex_list),
                    key: Cow::Owned(key),
                    cipher: Cow::Owned(ciphers),
                    mac: Cow::Owned(macs),
                    ..base
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_appends_after_modern() {
        let p = AlgorithmProfile::Legacy.preferred();
        let modern = Preferred::default();
        assert_eq!(&p.kex[..modern.kex.len()], &modern.kex[..]);
        assert!(p.kex.contains(&kex::DH_G14_SHA1));
        assert!(p.cipher.contains(&cipher::AES_128_CBC));
        assert!(p.mac.contains(&mac::HMAC_SHA1));
        assert_eq!(p.key.last(), Some(&Algorithm::Rsa { hash: None }));
    }

    #[test]
    fn modern_has_no_legacy() {
        let p = AlgorithmProfile::Modern.preferred();
        assert!(!p.kex.contains(&kex::DH_G14_SHA1));
        assert!(!p.cipher.contains(&cipher::AES_128_CBC));
    }
}
