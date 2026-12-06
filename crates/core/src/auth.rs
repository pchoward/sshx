//! Authentication: password, private key (OpenSSH / PEM / PuTTY .ppk),
//! SSH agent (SSH_AUTH_SOCK, Windows OpenSSH agent pipe, Pageant) and
//! keyboard-interactive (MFA prompts go to the [`Prompter`]).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use russh::client::{Handle, Handler, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg};
use russh::{MethodKind, MethodSet};
use secrecy::{ExposeSecret, SecretString};

use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub enum AgentSource {
    /// `SSH_AUTH_SOCK` on Unix; on Windows the OpenSSH agent pipe, then Pageant.
    Default,
    #[cfg(unix)]
    UnixSocket(PathBuf),
    #[cfg(windows)]
    WindowsOpenSsh,
    #[cfg(windows)]
    Pageant,
}

#[derive(Debug, Clone)]
pub enum AuthMethod {
    Password(SecretString),
    PrivateKey {
        path: PathBuf,
        /// If `None` and the key is encrypted, the prompter is asked.
        passphrase: Option<SecretString>,
    },
    Agent(AgentSource),
    KeyboardInteractive,
}

impl AuthMethod {
    fn kind(&self) -> &'static str {
        match self {
            AuthMethod::Password(_) => "password",
            AuthMethod::PrivateKey { .. } | AuthMethod::Agent(_) => "publickey",
            AuthMethod::KeyboardInteractive => "keyboard-interactive",
        }
    }
}

#[derive(Debug, Clone)]
pub struct KbdInteractiveRequest {
    pub name: String,
    pub instructions: String,
    /// (prompt text, echo input)
    pub prompts: Vec<(String, bool)>,
}

/// Interactive questions during login. The UI implements this with dialogs.
/// Returning `None` cancels the login.
#[async_trait]
pub trait Prompter: Send + Sync {
    async fn keyboard_interactive(&self, req: &KbdInteractiveRequest) -> Option<Vec<SecretString>>;
    async fn key_passphrase(&self, key_path: &str, attempt: u32) -> Option<SecretString>;
}

/// A prompter that cancels everything; for non-interactive use.
pub struct NoPrompter;

#[async_trait]
impl Prompter for NoPrompter {
    async fn keyboard_interactive(&self, _: &KbdInteractiveRequest) -> Option<Vec<SecretString>> {
        None
    }
    async fn key_passphrase(&self, _: &str, _: u32) -> Option<SecretString> {
        None
    }
}

fn method_names(set: &MethodSet) -> Vec<String> {
    set.iter()
        .map(|m: &MethodKind| <&str>::from(m).to_owned())
        .collect()
}

enum Outcome {
    Success,
    /// Not accepted (or partially accepted); try the next method.
    Next(Vec<String>),
}

/// Try `methods` in order until the server accepts one (handles
/// `partial_success` chains such as `publickey,keyboard-interactive`).
pub async fn authenticate<H: Handler>(
    handle: &mut Handle<H>,
    user: &str,
    methods: &[AuthMethod],
    prompter: &Arc<dyn Prompter>,
) -> Result<()> {
    let saved_password = methods.iter().find_map(|m| match m {
        AuthMethod::Password(p) => Some(p.clone()),
        _ => None,
    });
    let mut remaining: Vec<String> = Vec::new();
    for method in methods {
        if !remaining.is_empty() && !remaining.iter().any(|r| r == method.kind()) {
            continue; // the server told us it won't take this kind
        }
        tracing::debug!(method = method.kind(), "trying auth method");
        let outcome = match method {
            AuthMethod::Password(pw) => {
                let res = handle
                    .authenticate_password(user, pw.expose_secret())
                    .await?;
                from_auth_result(res)
            }
            AuthMethod::PrivateKey { path, passphrase } => {
                auth_key_file(handle, user, path, passphrase.as_ref(), prompter).await?
            }
            AuthMethod::Agent(src) => auth_agent(handle, user, src).await?,
            AuthMethod::KeyboardInteractive => {
                auth_kbd_interactive(handle, user, saved_password.as_ref(), prompter).await?
            }
        };
        match outcome {
            Outcome::Success => return Ok(()),
            Outcome::Next(r) => remaining = r,
        }
    }
    Err(Error::AuthFailed { remaining })
}

fn from_auth_result(res: russh::client::AuthResult) -> Outcome {
    match res {
        russh::client::AuthResult::Success => Outcome::Success,
        russh::client::AuthResult::Failure {
            remaining_methods, ..
        } => Outcome::Next(method_names(&remaining_methods)),
    }
}

async fn rsa_hash<H: Handler>(handle: &Handle<H>) -> Result<Option<HashAlg>> {
    // None => server sent no server-sig-algs: fall back to ssh-rsa (SHA-1),
    // which is what legacy servers expect.
    Ok(handle.best_supported_rsa_hash().await?.flatten())
}

async fn auth_key_file<H: Handler>(
    handle: &mut Handle<H>,
    user: &str,
    path: &PathBuf,
    passphrase: Option<&SecretString>,
    prompter: &Arc<dyn Prompter>,
) -> Result<Outcome> {
    let shown = path.display().to_string();
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| Error::KeyLoad {
            path: shown.clone(),
            source: russh::keys::Error::IO(e),
        })?;
    let mut pass: Option<SecretString> = passphrase.cloned();
    let mut attempt = 0;
    let key = loop {
        match russh::keys::decode_secret_key(&text, pass.as_ref().map(|p| p.expose_secret())) {
            Ok(k) => break k,
            Err(e) if is_passphrase_error(&e) && attempt < 3 => {
                attempt += 1;
                pass = Some(
                    prompter
                        .key_passphrase(&shown, attempt)
                        .await
                        .ok_or(Error::Cancelled)?,
                );
            }
            Err(e) => {
                return Err(Error::KeyLoad {
                    path: shown,
                    source: e,
                });
            }
        }
    };
    let hash = if key.algorithm().is_rsa() {
        rsa_hash(handle).await?
    } else {
        None
    };
    let res = handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await?;
    Ok(from_auth_result(res))
}

fn is_passphrase_error(e: &russh::keys::Error) -> bool {
    use russh::keys::Error as E;
    match e {
        E::KeyIsEncrypted => true,
        // wrong passphrase surfaces as a decryption / integrity failure
        E::SshKey(inner) => {
            let s = inner.to_string().to_lowercase();
            s.contains("decrypt")
                || s.contains("crypto")
                || s.contains("mac")
                || s.contains("passphrase")
                || s.contains("encrypted")
        }
        _ => false,
    }
}

type DynAgent = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

async fn open_agent(src: &AgentSource) -> Result<DynAgent> {
    let err = |e: russh::keys::Error| Error::Agent(e.to_string());
    match src {
        #[cfg(unix)]
        AgentSource::Default => Ok(AgentClient::connect_env().await.map_err(err)?.dynamic()),
        #[cfg(windows)]
        AgentSource::Default => {
            match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
                Ok(a) => Ok(a.dynamic()),
                Err(_) => Ok(AgentClient::connect_pageant().await.map_err(err)?.dynamic()),
            }
        }
        #[cfg(unix)]
        AgentSource::UnixSocket(p) => Ok(AgentClient::connect_uds(p).await.map_err(err)?.dynamic()),
        #[cfg(windows)]
        AgentSource::WindowsOpenSsh => Ok(AgentClient::connect_named_pipe(
            r"\\.\pipe\openssh-ssh-agent",
        )
        .await
        .map_err(err)?
        .dynamic()),
        #[cfg(windows)]
        AgentSource::Pageant => Ok(AgentClient::connect_pageant().await.map_err(err)?.dynamic()),
    }
}

/// List the identities an agent holds (also used by the UI and the Windows CI check).
pub async fn agent_identities(src: &AgentSource) -> Result<Vec<AgentIdentity>> {
    let mut agent = open_agent(src).await?;
    agent
        .request_identities()
        .await
        .map_err(|e| Error::Agent(e.to_string()))
}

async fn auth_agent<H: Handler>(
    handle: &mut Handle<H>,
    user: &str,
    src: &AgentSource,
) -> Result<Outcome> {
    let mut agent = open_agent(src).await?;
    let ids = agent
        .request_identities()
        .await
        .map_err(|e| Error::Agent(e.to_string()))?;
    let mut remaining = Vec::new();
    for id in ids {
        let AgentIdentity::PublicKey { key, .. } = id else {
            continue; // certificates: later phase
        };
        let hash = if key.algorithm().is_rsa() {
            rsa_hash(handle).await?
        } else {
            None
        };
        let res = handle
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
            .map_err(|e| Error::Agent(e.to_string()))?;
        match from_auth_result(res) {
            Outcome::Success => return Ok(Outcome::Success),
            Outcome::Next(r) => remaining = r,
        }
    }
    Ok(Outcome::Next(remaining))
}

async fn auth_kbd_interactive<H: Handler>(
    handle: &mut Handle<H>,
    user: &str,
    saved_password: Option<&SecretString>,
    prompter: &Arc<dyn Prompter>,
) -> Result<Outcome> {
    let mut password_used = false;
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    loop {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(Outcome::Success),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods, ..
            } => return Ok(Outcome::Next(method_names(&remaining_methods))),
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let answers: Vec<String> = if prompts.is_empty() {
                    Vec::new()
                } else if let (Some(pw), false, [p]) =
                    (saved_password, password_used, prompts.as_slice())
                    && !p.echo
                    && p.prompt.to_lowercase().contains("password")
                {
                    // PAM-style "Password:" prompt: answer with the saved password once.
                    password_used = true;
                    vec![pw.expose_secret().to_owned()]
                } else {
                    let req = KbdInteractiveRequest {
                        name,
                        instructions,
                        prompts: prompts.iter().map(|p| (p.prompt.clone(), p.echo)).collect(),
                    };
                    prompter
                        .keyboard_interactive(&req)
                        .await
                        .ok_or(Error::Cancelled)?
                        .iter()
                        .map(|s| s.expose_secret().to_owned())
                        .collect()
                };
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
        }
    }
}
