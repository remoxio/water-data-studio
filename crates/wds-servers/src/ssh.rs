//! SSH tunnels: a database server reached through an SSH server, its port
//! forwarded from one on this computer. Connections to the same place
//! share a tunnel, which runs until the SSH connection drops.
//!
//! The SSH server's key must be in `~/.ssh/known_hosts` or in WDS's own
//! `known_hosts`; an unknown one is kept for [`unknown_key`] to tell of, and
//! [`trust`] adds it to WDS's file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use russh::client::{self, Handle, Handler};
use russh::keys::agent::client::AgentClient;
use russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};

pub const PASSWORD: &str = "Password";
pub const KEY_FILE: &str = "Key File";
pub const AGENT: &str = "SSH Agent";
pub const AUTHS: [&str; 3] = [PASSWORD, KEY_FILE, AGENT];

/// How a registration's connection goes through an SSH server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshTunnel {
    pub enabled: bool,
    pub host: String,
    /// 22 when `None`.
    pub port: Option<u16>,
    pub user: String,
    /// One of [`AUTHS`]; the password when empty.
    pub auth: String,
    /// The private key; the usual ones in `~/.ssh` when empty.
    pub key_file: String,
    /// The password, or the key's passphrase; sealed in the file.
    #[serde(skip)]
    pub secret: String,
}

impl SshTunnel {
    pub fn is_off(&self) -> bool {
        !self.enabled
    }

    fn port(&self) -> u16 {
        self.port.unwrap_or(22)
    }
}

/// An SSH server's key that is not known yet.
#[derive(Debug, Clone)]
pub struct HostKey {
    pub host: String,
    pub port: u16,
    pub key: PublicKey,
}

impl HostKey {
    /// "ssh-ed25519 SHA256:…"
    pub fn fingerprint(&self) -> String {
        format!(
            "{} {}",
            self.key.algorithm().as_str(),
            self.key.fingerprint(HashAlg::Sha256)
        )
    }
}

/// Where WDS keeps the keys it was told to trust.
fn own_known_hosts() -> PathBuf {
    crate::registry::config_dir().join("known_hosts")
}

fn user_known_hosts() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// Keys seen but not known, by host and port.
static UNKNOWN: LazyLock<Mutex<HashMap<(String, u16), PublicKey>>> = LazyLock::new(Mutex::default);

/// The key of the tunnel's SSH server, when the last try met one not known.
pub fn unknown_key(tunnel: &SshTunnel) -> Option<HostKey> {
    let host = tunnel.host.trim().to_owned();
    let port = tunnel.port();
    let key = UNKNOWN.lock().ok()?.get(&(host.clone(), port))?.clone();
    Some(HostKey { host, port, key })
}

/// Trusts `key` from now on, adding it to WDS's `known_hosts`.
pub fn trust(key: &HostKey) -> Result<(), String> {
    learn_known_hosts_path(&key.host, key.port, &key.key, own_known_hosts())
        .map_err(|err| err.to_string())?;
    if let Ok(mut unknown) = UNKNOWN.lock() {
        unknown.remove(&(key.host.clone(), key.port));
    }
    Ok(())
}

enum Known {
    Yes,
    No,
    Changed,
}

fn known(host: &str, port: u16, key: &PublicKey) -> Known {
    let files = user_known_hosts().into_iter().chain([own_known_hosts()]);
    let mut changed = false;
    for file in files.filter(|file| file.is_file()) {
        match check_known_hosts_path(host, port, key, &file) {
            Ok(true) => return Known::Yes,
            Ok(false) => {}
            Err(russh::keys::Error::KeyChanged { .. }) => changed = true,
            Err(_) => {}
        }
    }
    match changed {
        true => Known::Changed,
        false => Known::No,
    }
}

/// What the key check found, for the error to tell.
#[derive(Default)]
struct Seen {
    unknown: Option<PublicKey>,
    changed: bool,
}

struct Client {
    host: String,
    port: u16,
    seen: Arc<Mutex<Seen>>,
}

impl Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::new(cert.public_key().clone(), "")
            }
        };
        let mut seen = self.seen.lock().map_err(|_| russh::Error::Disconnect)?;
        Ok(match known(&self.host, self.port, &key) {
            Known::Yes => true,
            Known::No => {
                seen.unknown = Some(key);
                false
            }
            Known::Changed => {
                seen.changed = true;
                false
            }
        })
    }
}

/// A tunnel's place: the SSH server and login, and where it leads.
type Place = (String, u16, String, String, String, String, u16);

struct Tunnel {
    local_port: u16,
    session: Arc<Handle<Client>>,
}

static TUNNELS: LazyLock<Mutex<HashMap<Place, Tunnel>>> = LazyLock::new(Mutex::default);

static RUNTIME: LazyLock<Result<tokio::runtime::Runtime, String>> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("wds-ssh")
        .enable_all()
        .build()
        .map_err(|err| err.to_string())
});

/// The port of this computer that leads to `target_host:target_port`, as
/// the SSH server sees them, opening the tunnel unless it is open.
pub fn forward(tunnel: &SshTunnel, target_host: &str, target_port: u16) -> Result<u16, String> {
    let place: Place = (
        tunnel.host.trim().to_owned(),
        tunnel.port(),
        tunnel.user.trim().to_owned(),
        tunnel.auth.clone(),
        tunnel.key_file.trim().to_owned(),
        target_host.trim().to_owned(),
        target_port,
    );
    let mut tunnels = TUNNELS
        .lock()
        .map_err(|_| "The SSH tunnels are not usable.")?;
    if let Some(open) = tunnels.get(&place) {
        if !open.session.is_closed() {
            return Ok(open.local_port);
        }
        tunnels.remove(&place);
    }
    let runtime = RUNTIME.as_ref().map_err(Clone::clone)?;
    let opened = runtime.block_on(open(tunnel, place.5.clone(), target_port))?;
    let port = opened.local_port;
    tunnels.insert(place, opened);
    Ok(port)
}

async fn open(tunnel: &SshTunnel, target_host: String, target_port: u16) -> Result<Tunnel, String> {
    let (host, port) = (tunnel.host.trim().to_owned(), tunnel.port());
    if host.is_empty() {
        return Err("Enter the SSH server's host on the SSH tab.".into());
    }
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        ..client::Config::default()
    });
    let seen = Arc::new(Mutex::new(Seen::default()));
    let handler = Client {
        host: host.clone(),
        port,
        seen: seen.clone(),
    };
    let connecting = client::connect(config, (host.as_str(), port), handler);
    let mut session = match tokio::time::timeout(Duration::from_secs(20), connecting).await {
        Ok(Ok(session)) => session,
        Ok(Err(err)) => {
            let seen = seen.lock().map_err(|_| err.to_string())?;
            if seen.changed {
                return Err(format!(
                    "The key of the SSH server {host} is not the one known for it: \
                     someone may be listening in. If the server's key was changed, \
                     remove its old key from known_hosts."
                ));
            }
            if let Some(key) = &seen.unknown {
                let found = HostKey {
                    host: host.clone(),
                    port,
                    key: key.clone(),
                };
                let told = format!(
                    "The key of the SSH server {host} is not known yet ({}). \
                     Connect from the Servers panel or Test Connection to check and trust it.",
                    found.fingerprint()
                );
                if let Ok(mut unknown) = UNKNOWN.lock() {
                    unknown.insert((host, port), found.key);
                }
                return Err(told);
            }
            return Err(format!("SSH server {host}:{port}: {err}"));
        }
        Err(_) => return Err(format!("SSH server {host}:{port} did not answer.")),
    };
    // A server that stalls after the handshake must not hang every tunnel.
    tokio::time::timeout(Duration::from_secs(30), authenticate(&mut session, tunnel))
        .await
        .map_err(|_| format!("SSH server {host}:{port} did not finish the login."))??;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|err| err.to_string())?;
    let local_port = listener.local_addr().map_err(|err| err.to_string())?.port();
    let session = Arc::new(session);
    let serving = session.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, peer)) = listener.accept().await {
            if serving.is_closed() {
                break;
            }
            let (session, target_host) = (serving.clone(), target_host.clone());
            tokio::spawn(async move {
                let channel = session
                    .channel_open_direct_tcpip(
                        target_host,
                        u32::from(target_port),
                        "127.0.0.1",
                        u32::from(peer.port()),
                    )
                    .await;
                if let Ok(channel) = channel {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                }
            });
        }
    });
    Ok(Tunnel {
        local_port,
        session,
    })
}

async fn authenticate(session: &mut Handle<Client>, tunnel: &SshTunnel) -> Result<(), String> {
    let user = tunnel.user.trim();
    if user.is_empty() {
        return Err("Enter the SSH user on the SSH tab.".into());
    }
    let failed = |err: russh::Error| format!("SSH: {err}");
    let refused = || format!("The SSH server turned down the login of {user}.");
    match tunnel.auth.as_str() {
        KEY_FILE => {
            let passphrase = Some(tunnel.secret.as_str()).filter(|s| !s.is_empty());
            let files: Vec<PathBuf> = match tunnel.key_file.trim() {
                "" => default_keys(),
                file => vec![expand_home(file)],
            };
            if files.is_empty() {
                return Err("No private key was found in ~/.ssh: choose the key file.".into());
            }
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(failed)?
                .flatten();
            let mut unreadable = None;
            for file in files {
                let key = match russh::keys::load_secret_key(&file, passphrase) {
                    Ok(key) => key,
                    // The default keys are tried on past one that does not load.
                    Err(err) => {
                        unreadable = Some(format!("{}: {err}", file.display()));
                        continue;
                    }
                };
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                if session
                    .authenticate_publickey(user, key)
                    .await
                    .map_err(failed)?
                    .success()
                {
                    return Ok(());
                }
            }
            Err(unreadable.unwrap_or_else(refused))
        }
        AGENT => {
            let mut agent = agent().await?;
            let identities = agent
                .request_identities()
                .await
                .map_err(|err| format!("SSH agent: {err}"))?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(failed)?
                .flatten();
            for identity in identities {
                let key = identity.public_key().into_owned();
                let done = session
                    .authenticate_publickey_with(user, key, hash, &mut agent)
                    .await
                    .map_err(|err| format!("SSH agent: {err}"))?;
                if done.success() {
                    return Ok(());
                }
            }
            Err(format!(
                "{} None of the SSH agent's keys were taken.",
                refused()
            ))
        }
        _ => {
            let done = session
                .authenticate_password(user, tunnel.secret.clone())
                .await
                .map_err(failed)?;
            match done.success() {
                true => Ok(()),
                false => Err(refused()),
            }
        }
    }
}

#[cfg(unix)]
async fn agent() -> Result<AgentClient<tokio::net::UnixStream>, String> {
    AgentClient::connect_env()
        .await
        .map_err(|err| format!("No SSH agent is reachable: {err}"))
}

/// Windows' own OpenSSH agent.
#[cfg(windows)]
async fn agent() -> Result<AgentClient<tokio::net::windows::named_pipe::NamedPipeClient>, String> {
    AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")
        .await
        .map_err(|err| format!("No SSH agent is reachable: {err}"))
}

fn expand_home(file: &str) -> PathBuf {
    match (file.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => Path::new(file).to_owned(),
    }
}

/// The private keys `ssh` tries by default.
fn default_keys() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|name| home.join(".ssh").join(name))
        .filter(|path| path.is_file())
        .collect()
}
