//! Authenticated encryption for the session file. SSH credentials remain
//! in the platform keychain under their existing session IDs.

use std::io;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"SSHXENC\x01";
const SALT: usize = 16;
const NONCE: usize = 24;
const HEADER: usize = MAGIC.len() + SALT + NONCE;

pub(crate) struct SessionCipher {
    salt: [u8; SALT],
    key: Zeroizing<[u8; 32]>,
}

impl SessionCipher {
    pub(crate) fn random(password: &SecretString) -> io::Result<Self> {
        let mut salt = [0; SALT];
        getrandom::fill(&mut salt).map_err(io::Error::other)?;
        Self::derive(password, salt)
    }

    pub(crate) fn from_file(password: &SecretString, bytes: &[u8]) -> io::Result<Self> {
        Self::derive(password, salt(bytes)?)
    }

    fn derive(password: &SecretString, salt: [u8; SALT]) -> io::Result<Self> {
        let params = Params::new(64 * 1024, 3, 1, Some(32))
            .map_err(|_| io::Error::other("Invalid session encryption parameters"))?;
        let mut key = Zeroizing::new([0; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.expose_secret().as_bytes(), &salt, key.as_mut())
            .map_err(|_| io::Error::other("Could not derive the session encryption key"))?;
        Ok(Self { salt, key })
    }

    pub(crate) fn encrypt(&self, plaintext: &[u8]) -> io::Result<Vec<u8>> {
        let mut header = Vec::with_capacity(HEADER + plaintext.len() + 16);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&self.salt);
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        header.extend_from_slice(&nonce);
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let tag = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &header,
                },
            )
            .map_err(|_| io::Error::other("Could not encrypt the session file"))?;
        header.extend(tag);
        Ok(header)
    }

    pub(crate) fn decrypt(&self, bytes: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        if self.salt != salt(bytes)? {
            return Err(locked());
        }
        let (header, ciphertext) = bytes.split_at(HEADER);
        let nonce = XNonce::from_slice(&header[HEADER - NONCE..]);
        XChaCha20Poly1305::new((&*self.key).into())
            .decrypt(
                nonce,
                Payload {
                    msg: ciphertext,
                    aad: header,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Incorrect master password or damaged session file",
                )
            })
    }

    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        salt(bytes).is_ok_and(|salt| salt == self.salt)
    }
}

pub(crate) fn is_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(b"SSHXENC")
}

fn salt(bytes: &[u8]) -> io::Result<[u8; SALT]> {
    if !bytes.starts_with(MAGIC) || bytes.len() < HEADER + 16 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported or damaged encrypted session file",
        ));
    }
    Ok(bytes[MAGIC.len()..MAGIC.len() + SALT].try_into().unwrap())
}

pub(crate) fn locked() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Unlock saved sessions with your master password",
    )
}
