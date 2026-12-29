//! Settings (`/data/options.json`) and what the app must remember (`/data/state.json`).
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

/// The Supervisor's address on the internal network. Only it may say who the user is.
const INGRESS_GATEWAY: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 30, 32, 2));

pub struct Config {
    pub dir: PathBuf,
    pub name: String,
    /// `host:443`. The port is part of the name on purpose: other servers then go straight to it.
    pub address: Option<Result<String, String>>,
    pub ui_addr: SocketAddr,
    pub ui_peer: IpAddr,
    pub peer_addr: SocketAddr,
    pub matrix_port: u16,
    pub tuwunel: PathBuf,
}

#[derive(Deserialize)]
struct Options {
    #[serde(default)]
    name: String,
    #[serde(default)]
    external_address: String,
    /// What the two were called before 0.4.0. Used when the new ones are empty.
    #[serde(default)]
    navn: String,
    #[serde(default)]
    ekstern_adresse: String,
}

impl Options {
    fn name(&self) -> String {
        let name = clean(&self.name, 40);
        if name.is_empty() {
            clean(&self.navn, 40)
        } else {
            name
        }
    }

    fn address(&self) -> &str {
        match self.external_address.trim() {
            "" => self.ekstern_adresse.trim(),
            address => address,
        }
    }
}

/// Turns what people paste into `host:port`.
fn server_name(address: &str, any_port: bool) -> Result<String, String> {
    let wrong = || "The external address must look like this: https://home.example.com".to_string();
    let rest = address.trim().trim_end_matches('/');
    let rest = rest.strip_prefix("https://").unwrap_or(rest);
    let (host, port) = rest.split_once(':').unwrap_or((rest, "443"));
    let host = host.to_ascii_lowercase();
    let good = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    if !host.contains('.') && !any_port
        || host.is_empty()
        || host.len() > 200
        || !host.chars().all(good)
        || host.starts_with(['.', '-'])
        || host.ends_with(['.', '-'])
        || host.contains("..")
        || port.parse::<u16>().is_err()
    {
        return Err(wrong());
    }
    if !any_port && (port != "443" || host.parse::<IpAddr>().is_ok()) {
        return Err(
            "The external address must be an ordinary name on port 443, without a port number"
                .to_string(),
        );
    }
    Ok(format!("{host}:{port}"))
}

/// Checks a server name that came from another installation.
pub fn check_name(name: &str, config: &Config) -> bool {
    server_name(name, config.dev()).is_ok_and(|n| n == name)
}

impl Config {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("options.json");
        let text = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let o: Options =
            serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        // For running outside Home Assistant while developing. The app never sets it.
        let dev = std::env::var("FAC_DEV_PORT")
            .ok()
            .and_then(|p| p.parse::<u16>().ok());
        let any = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let name = o.name();
        Ok(Config {
            dir: dir.into(),
            name: if name.is_empty() { "Home".into() } else { name },
            address: Some(o.address())
                .filter(|a| !a.is_empty())
                .map(|a| server_name(a, dev.is_some())),
            ui_addr: dev.map_or((any, 8099), |p| (local, p)).into(),
            ui_peer: dev.map_or(INGRESS_GATEWAY, |_| local),
            peer_addr: dev.map_or((any, 8326), |p| (local, p + 1)).into(),
            matrix_port: dev.map_or(8008, |p| p + 2),
            tuwunel: std::env::var_os("FAC_TUWUNEL")
                .map_or_else(|| "/tuwunel".into(), PathBuf::from),
        })
    }

    pub fn dev(&self) -> bool {
        self.ui_peer != INGRESS_GATEWAY
    }
}

/// One line of readable text of limited length.
pub fn clean(text: &str, max: usize) -> String {
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    one_line.trim().chars().take(max).collect()
}

#[derive(Serialize, Deserialize, Default)]
pub struct State {
    /// Set once. It is part of every user's name, so it can never change.
    pub server: Option<String>,
    /// Signs the logins at our own Matrix server.
    pub login_key: String,
    /// Home Assistant user id -> Matrix user.
    pub users: BTreeMap<String, User>,
    pub links: BTreeMap<String, Link>,
    /// Houses in our channels that a connected house vouches for.
    #[serde(default)]
    pub guests: BTreeMap<String, Guest>,
    /// Disconnected on purpose. Nobody can vouch for these; only a new code helps.
    #[serde(default)]
    pub blocked: BTreeSet<String>,
    pub code: Option<Code>,
}

impl State {
    /// May this server send us Matrix traffic?
    pub fn lets_in(&self, server: &str) -> bool {
        self.links.contains_key(server) || self.guests.contains_key(server)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct User {
    pub local: String,
    pub name: String,
}

/// Another installation we are connected to. The key is its server name.
#[derive(Serialize, Deserialize, Clone)]
pub struct Link {
    pub name: String,
    /// What we show them.
    pub ours: String,
    /// Checksum of what they show us.
    pub theirs: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Guest {
    pub name: String,
    /// The server of the house that vouched for it.
    pub via: String,
    pub since: u64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Code {
    pub hash: String,
    pub expires: u64,
}

pub struct Store {
    pub config: Config,
    state: Mutex<State>,
}

impl Store {
    pub fn open(config: Config) -> Result<Self, String> {
        let path = config.dir.join("state.json");
        let state = match fs::read(&path) {
            Ok(text) => {
                serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State {
                login_key: secret(),
                ..State::default()
            },
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Store {
            config,
            state: Mutex::new(state),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn save(&self, state: &State) -> Result<(), crate::Fail> {
        let text = serde_json::to_vec_pretty(state).expect("state is plain data");
        write(&self.config.dir.join("state.json"), &text)
            .map_err(|e| crate::Fail::inside("saving", e))
    }

    /// What the page calls a house, from its server name.
    pub fn house(&self, server: &str) -> String {
        let state = self.lock();
        if state.server.as_deref() == Some(server) {
            return self.config.name.clone();
        }
        let link = state.links.get(server).map(|l| &l.name);
        let name = link.or_else(|| state.guests.get(server).map(|g| &g.name));
        name.map_or_else(|| server.trim_end_matches(":443").into(), String::clone)
    }

    /// Our own server name. Only called when the chat is started.
    pub fn server(&self) -> String {
        self.lock().server.clone().unwrap_or_default()
    }
}

/// Writes the whole file or nothing, readable only by the app.
pub fn write(path: &Path, text: &[u8]) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(&new, path)
}

/// 256 random bits.
pub fn secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    b64(&bytes)
}

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn un_b64(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// Secrets others show us are stored and compared as checksums only.
pub fn sum(text: &str) -> String {
    b64(&Sha256::digest(text.as_bytes()))
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_new_options() {
        let read = |text: &str| {
            let o: Options = serde_json::from_str(text).unwrap();
            (o.name(), o.address().to_string())
        };
        let old = r#"{"name":"","external_address":"","navn":"Old","ekstern_adresse":"old.no"}"#;
        assert_eq!(read(old), ("Old".into(), "old.no".into()));
        let both =
            r#"{"name":"New","external_address":"new.no","navn":"Old","ekstern_adresse":"old.no"}"#;
        assert_eq!(read(both), ("New".into(), "new.no".into()));
        assert_eq!(read("{}"), (String::new(), String::new()));
    }

    #[test]
    fn addresses() {
        for ok in [
            "https://Home.Example.com/",
            "home.example.com",
            "home.example.com:443",
        ] {
            assert_eq!(server_name(ok, false).unwrap(), "home.example.com:443");
        }
        for bad in [
            "http://a.no",
            "a.no:8123",
            "a.no/path",
            "192.168.1.2",
            "homeassistant",
            "a..no",
            "",
            "a.no\"\nx=1",
            "ola@a.no",
            "[::1]",
            "-a.no",
            "a.no:",
        ] {
            assert!(server_name(bad, false).is_err(), "{bad}");
        }
    }
}
