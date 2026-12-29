//! Fleet Assistant Chat: channels in your own house and with other houses, on the Matrix standard.
#![recursion_limit = "256"]
mod chat;
mod guests;
mod homeserver;
mod peers;
mod store;
mod ui;

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};

/// An error the user can read.
#[derive(Debug)]
pub struct Fail(pub StatusCode, pub String);

impl Fail {
    pub fn bad(text: impl Into<String>) -> Self {
        Fail(StatusCode::BAD_REQUEST, text.into())
    }
    /// Something inside failed. The details go to the log, not to the page.
    pub fn inside(what: &str, why: impl std::fmt::Display) -> Self {
        eprintln!("ERROR: {what}: {why}");
        Fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("That did not work ({what}). Try again."),
        )
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

pub struct App {
    pub store: store::Store,
    pub homeserver: homeserver::Homeserver,
    pub people: chat::People,
    pub net: peers::Net,
}

fn stop(why: impl std::fmt::Display) -> ! {
    eprintln!("ERROR: {why}");
    std::process::exit(1)
}

async fn listen(address: SocketAddr, router: axum::Router) {
    let listener = TcpListener::bind(address)
        .await
        .unwrap_or_else(|e| stop(format!("port {address}: {e}")));
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, service).await {
            stop(format!("port {address}: {e}"));
        }
    });
}

#[tokio::main(worker_threads = 2)]
async fn main() {
    let data = std::env::var_os("FAC_DATA").map_or_else(|| PathBuf::from("/data"), PathBuf::from);
    let config = store::Config::load(&data).unwrap_or_else(|e| stop(e));
    let (ui_addr, peer_addr) = (config.ui_addr, config.peer_addr);
    let app = Arc::new(App {
        store: store::Store::open(config).unwrap_or_else(|e| stop(e)),
        homeserver: homeserver::Homeserver::default(),
        people: chat::People::default(),
        net: peers::Net::new().unwrap_or_else(|e| stop(e)),
    });
    listen(ui_addr, ui::router(app.clone())).await;
    listen(peer_addr, peers::router(app.clone())).await;
    if app.store.lock().server.is_some() {
        // First, so that nothing from a house that came while we were away is turned down.
        guests::catch_up(&app, std::time::Duration::from_secs(4)).await;
        homeserver::start(&app).await.unwrap_or_else(|e| stop(e));
        // Everyone is connected all the time, so that messages and keys arrive while the page is
        // closed too.
        tokio::spawn(chat::connect_all(app.clone()));
    }
    tokio::spawn(guests::look_after(app.clone()));
    let mut term = signal(SignalKind::terminate()).expect("signals");
    let mut int = signal(SignalKind::interrupt()).expect("signals");
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
        why = app.homeserver.died() => stop(format!("the Matrix server stopped: {why}")),
    }
    app.homeserver.stop().await;
    std::process::exit(0);
}
