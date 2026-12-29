//! Runs the Matrix server (Tuwunel) as a child process. It only listens inside the app.
use crate::{App, store::Store};
use matrix_sdk::ruma::{OwnedRoomId, OwnedServerName};
use std::{collections::BTreeMap, process::Stdio, sync::Arc, time::Duration};
use tokio::{process::Command, sync::watch};

#[derive(Default)]
pub struct Homeserver {
    pid: std::sync::Mutex<Option<i32>>,
    ended: watch::Sender<Option<String>>,
}

impl Homeserver {
    fn signal(&self, signal: i32) {
        // The lock is held while the process is known to be ours: `pid` is cleared when it ends.
        if let Some(pid) = *self.pid.lock().unwrap_or_else(|e| e.into_inner()) {
            // SAFETY: a plain system call without pointers.
            unsafe { libc::kill(pid, signal) };
        }
    }

    pub async fn died(&self) -> String {
        let mut ended = self.ended.subscribe();
        let why = ended.wait_for(Option::is_some).await;
        why.ok().and_then(|w| w.clone()).unwrap_or_default()
    }

    pub async fn stop(&self) {
        if self.pid.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            return;
        }
        self.signal(libc::SIGTERM);
        let _ = tokio::time::timeout(Duration::from_secs(15), self.died()).await;
    }
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).expect("text")
}

/// Only connected servers and their guests get through. An empty list would mean everyone, so there is always at
/// least a pattern that fits nobody.
fn allowed(store: &Store) -> String {
    let mut patterns = vec![quote("^$")];
    let state = store.lock();
    for server in state.links.keys().chain(state.guests.keys()) {
        let (host, port) = server.split_once(':').unwrap_or((server, "443"));
        // The server compares the name both with and without the port.
        patterns.push(quote(&format!("^{}(:{port})?$", host.replace('.', "\\."))));
    }
    patterns.join(", ")
}

fn write_config(store: &Store, commands: &[String]) -> std::io::Result<()> {
    let c = &store.config;
    // One line each: a lock lasts until the end of its statement, and `format!` is one statement.
    let server = store.server();
    let login_key = store.lock().login_key.clone();
    let allowed = allowed(store);
    let commands: Vec<String> = commands.iter().map(|c| quote(c)).collect();
    let text = format!(
        r#"# Written by the app at every start and when a connection changes.
[global]
server_name = {server}
database_path = {database}
[global.http.listen]
address = ["127.0.0.1"]
port = {port}
[global.registration]
enable = false
grant_admin_to_first_user = false
[global.admin]
signal_execute = [{commands}]
[global.authentication.login]
with_password = false
[global.jwt]
enable = true
key = {key}
require_exp = true
[global.rate_limiting.login.address]
per_second = 10
burst_count = 100
[global.rate_limiting.login.account]
per_second = 1
burst_count = 20
[global.profile]
displayname_suffix = ""
[global.presence]
allow_local = false
allow_incoming = false
allow_outgoing = false
[global.federation]
allowed_remote_server_names_experimental = [{allowed}]
[global.federation.keys]
trusted_servers = []
[global.sending]
retry_backoff_limit = 300
[global.rooms.redaction]
save_unredacted_events = false
[global.rocksdb]
cache_capacity_mb = 32
write_buffer_capacity_mb = 16
[global.logging]
# Off: the check that finds our 127.0.0.1 odd in a container. It is meant to be closed.
filter = "error,tuwunel_core::config::check=off"
colors = false
journald = false
"#,
        server = quote(&server),
        database = quote(&c.dir.join("matrix").to_string_lossy()),
        port = c.matrix_port,
        key = quote(&login_key),
        commands = commands.join(", "),
    );
    crate::store::write(&c.dir.join("tuwunel.toml"), text.as_bytes())
}

/// Lets a new connection in, or an old one out, without a restart.
pub fn reload(app: &App) {
    if let Err(e) = write_config(&app.store, &[]) {
        eprintln!("ERROR: tuwunel.toml: {e}");
        return;
    }
    app.homeserver.signal(libc::SIGUSR1);
}

/// Gets the members of channels anew from another house in them. The events are signed by the
/// houses they come from, and the server checks that.
pub async fn refetch(app: &App, channels: &BTreeMap<OwnedRoomId, OwnedServerName>) {
    let commands: Vec<String> = channels
        .iter()
        .map(|(id, from)| format!("debug force-set-room-state-from-server {id} {from}"))
        .collect();
    if let Err(e) = write_config(&app.store, &commands) {
        eprintln!("ERROR: tuwunel.toml: {e}");
        return;
    }
    // First the signal to read the commands, then the one to run them.
    app.homeserver.signal(libc::SIGUSR1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    app.homeserver.signal(libc::SIGUSR2);
    tokio::time::sleep(Duration::from_secs(2)).await;
    reload(app);
    app.people.reread_members(channels.keys()).await;
}

pub async fn start(app: &Arc<App>) -> Result<(), String> {
    let c = &app.store.config;
    std::fs::create_dir_all(c.dir.join("matrix")).map_err(|e| e.to_string())?;
    write_config(&app.store, &[]).map_err(|e| format!("tuwunel.toml: {e}"))?;
    let mut child = Command::new(&c.tuwunel)
        .arg("-c")
        .arg(c.dir.join("tuwunel.toml"))
        // Its threads share two memory pools instead of having many each. Saves about a quarter of
        // the memory on a small box, more with many cores.
        .env("MALLOC_CONF", "narenas:2")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{}: {e}", c.tuwunel.display()))?;
    let pid = child.id().map(|id| id as i32);
    *app.homeserver.pid.lock().unwrap_or_else(|e| e.into_inner()) = pid;
    let own = app.clone();
    tokio::spawn(async move {
        let why = child.wait().await;
        *own.homeserver.pid.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let why = why.map_or_else(|e| e.to_string(), |s| s.to_string());
        own.homeserver.ended.send_replace(Some(why));
    });
    let url = format!("{}/_matrix/client/versions", url(app));
    for _ in 0..300 {
        if app.net.http.get(&url).send().await.is_ok() {
            return Ok(());
        }
        if app.homeserver.ended.borrow().is_some() {
            return Err("the Matrix server did not start".into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err("the Matrix server does not answer".into())
}

pub fn url(app: &App) -> String {
    format!("http://127.0.0.1:{}", app.store.config.matrix_port)
}
