//! The page in Home Assistant (ingress). Only reachable from inside.
//!
//! Home Assistant has already logged the user in, and the Supervisor says who it is in
//! `X-Remote-User-*`. Other apps on the box could write those headers too, so everything that does
//! not come from the Supervisor's address is refused.
use crate::{App, Fail, chat, homeserver, peers, store};
use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};

/// The logged-in Home Assistant user.
#[derive(Clone)]
struct User {
    id: String,
    login: String,
    name: String,
}

type Shared = State<Arc<App>>;
type Who = Extension<User>;
type Answer = Result<Json<Value>, Fail>;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/api/state", get(state))
        .route("/api/wait", get(wait))
        .route("/api/check", get(check))
        .route("/api/start", post(start))
        .route("/api/public", get(public))
        .route("/api/people", get(everyone))
        .route("/api/rooms", post(create))
        .route("/api/rooms/{id}", get(messages).post(send).delete(leave))
        .route("/api/rooms/{id}/join", post(join))
        .route("/api/rooms/{id}/invite", post(invite))
        .route("/api/rooms/{id}/read", post(read))
        .route("/api/code", post(code_make).delete(code_withdraw))
        .route("/api/links", post(connect))
        .route("/api/links/{server}", delete(disconnect))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), who))
        .with_state(app)
}

async fn who(
    State(app): Shared,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Result<Response, Fail> {
    let forbidden = |why: &str| Err(Fail(StatusCode::FORBIDDEN, why.into()));
    if peer.ip() != app.store.config.ui_peer {
        return forbidden("Open the page from Home Assistant");
    }
    let headers = request.headers();
    let text = |name: &str| {
        let value = headers.get(name).map(HeaderValue::as_bytes);
        store::clean(&String::from_utf8_lossy(value.unwrap_or_default()), 100)
    };
    let user = User {
        id: text("x-remote-user-id"),
        login: text("x-remote-user-name"),
        name: text("x-remote-user-display-name"),
    };
    if user.id.is_empty() {
        return forbidden("Home Assistant did not say who is logged in");
    }
    // A form on another web site cannot set this header.
    if request.method() != Method::GET && !headers.contains_key("x-fac") {
        return forbidden("Open the page from Home Assistant");
    }
    request.extensions_mut().insert(user);
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    Ok(response)
}

async fn page() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
                 connect-src 'self'; form-action 'none'; base-uri 'none'",
            ),
        ],
        include_str!("../www/index.html"),
    )
}

async fn person(app: &Arc<App>, user: &User) -> Result<Arc<chat::Person>, Fail> {
    if app.store.lock().server.is_none() {
        return Err(Fail(StatusCode::CONFLICT, "The chat is not started".into()));
    }
    app.people.get(app, &user.id, &user.login, &user.name).await
}

async fn state(State(app): Shared, Extension(user): Who) -> Answer {
    let config = &app.store.config;
    let server = app.store.lock().server.clone();
    let show = |s: &str| s.trim_end_matches(":443").to_string();
    let Some(server) = server else {
        let (address, problem) = match &config.address {
            None => (None, None),
            Some(Ok(a)) => (Some(show(a)), None),
            Some(Err(e)) => (None, Some(e)),
        };
        return Ok(Json(
            json!({ "started": false, "name": config.name, "address": address, "problem": problem }),
        ));
    };
    let person = person(&app, &user).await?;
    // Read before the rest: something that happens meanwhile gives one update too many, not one
    // too few.
    let version = *person.changed.borrow();
    let mut all = person.overview(&app).await;
    let state = app.store.lock();
    all["started"] = true.into();
    all["version"] = version.into();
    all["me"] = json!(person.id);
    all["name"] = json!(config.name);
    all["address"] = show(&server).into();
    all["address_changed"] = config
        .address
        .as_ref()
        .is_some_and(|a| a.as_ref() != Ok(&server))
        .into();
    all["code"] = state
        .code
        .as_ref()
        .filter(|c| c.expires > store::now())
        .map(|c| c.expires)
        .into();
    all["links"] = state
        .links
        .iter()
        .map(|(server, l)| json!({ "server": server, "address": show(server), "name": l.name }))
        .collect();
    all["guests"] = state
        .guests
        .iter()
        .map(|(server, g)| {
            let via = state.links.get(&g.via).map(|l| &l.name);
            json!({ "server": server, "address": show(server), "name": g.name, "via": via })
        })
        .collect();
    Ok(Json(all))
}

#[derive(Deserialize)]
struct Since {
    version: u64,
}

/// Answers as soon as something has happened, or after 25 seconds.
async fn wait(State(app): Shared, Extension(user): Who, Query(q): Query<Since>) -> Answer {
    let person = person(&app, &user).await?;
    let mut changed = person.changed.subscribe();
    let news = changed.wait_for(|v| *v != q.version);
    let news = tokio::time::timeout(Duration::from_secs(25), news).await;
    Ok(Json(json!({ "changed": news.is_ok() })))
}

/// Can others reach us?
async fn check(State(app): Shared) -> Answer {
    let server = match (&app.store.lock().server, &app.store.config.address) {
        (Some(server), _) | (None, Some(Ok(server))) => server.clone(),
        _ => {
            return Err(Fail::bad(
                "Set the external address in the app's configuration first",
            ));
        }
    };
    Ok(Json(json!({ "problem": app.net.check_own(&server).await })))
}

/// Chooses the address for good and starts the Matrix server.
async fn start(State(app): Shared) -> Answer {
    let Some(Ok(server)) = app.store.config.address.clone() else {
        return Err(Fail::bad(
            "Set the external address in the app's configuration first",
        ));
    };
    {
        let mut state = app.store.lock();
        if state.server.is_some() {
            return Ok(Json(json!({})));
        }
        state.server = Some(server);
        app.store.save(&state)?;
    }
    homeserver::start(&app)
        .await
        .map_err(|e| Fail::inside("starting", e))?;
    Ok(Json(json!({})))
}

async fn public(State(app): Shared, Extension(user): Who) -> Answer {
    Ok(Json(person(&app, &user).await?.public(&app).await))
}

async fn everyone(State(app): Shared, Extension(user): Who) -> Answer {
    person(&app, &user).await?;
    Ok(Json(peers::everyone(&app).await))
}

#[derive(Deserialize)]
struct NewRoom {
    name: String,
    public: bool,
}

async fn create(State(app): Shared, Extension(user): Who, Json(room): Json<NewRoom>) -> Answer {
    let person = person(&app, &user).await?;
    person.create(&room.name, room.public).await.map(Json)
}

#[derive(Deserialize)]
struct Older {
    from: Option<String>,
}

async fn messages(
    State(app): Shared,
    Extension(user): Who,
    Path(id): Path<String>,
    Query(older): Query<Older>,
) -> Answer {
    let person = person(&app, &user).await?;
    person.messages(&app, &id, older.from).await.map(Json)
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

async fn send(
    State(app): Shared,
    Extension(user): Who,
    Path(id): Path<String>,
    Json(t): Json<Text>,
) -> Answer {
    person(&app, &user)
        .await?
        .send(&id, &t.text)
        .await
        .map(Json)
}

async fn leave(State(app): Shared, Extension(user): Who, Path(id): Path<String>) -> Answer {
    person(&app, &user).await?.leave(&id).await.map(Json)
}

async fn join(
    State(app): Shared,
    Extension(user): Who,
    Path(id): Path<String>,
    Json(from): Json<Text>,
) -> Answer {
    let person = person(&app, &user).await?;
    person.join(&app, &id, &from.text).await.map(Json)
}

async fn invite(
    State(app): Shared,
    Extension(user): Who,
    Path(id): Path<String>,
    Json(t): Json<Text>,
) -> Answer {
    let person = person(&app, &user).await?;
    person.invite(&app, &id, &t.text).await.map(Json)
}

async fn read(
    State(app): Shared,
    Extension(user): Who,
    Path(id): Path<String>,
    Json(t): Json<Text>,
) -> Answer {
    person(&app, &user)
        .await?
        .read(&id, &t.text)
        .await
        .map(Json)
}

async fn code_make(State(app): Shared, Extension(user): Who) -> Answer {
    person(&app, &user).await?;
    // A code nobody can use is worse than a clear answer now.
    if let Some(why) = app.net.check_own(&app.store.server()).await {
        return Err(Fail::bad(format!(
            "Others cannot reach your box yet. {why}"
        )));
    }
    peers::make_code(&app)
}

async fn code_withdraw(State(app): Shared) -> Answer {
    peers::withdraw_code(&app)
}

async fn connect(State(app): Shared, Extension(user): Who, Json(t): Json<Text>) -> Answer {
    person(&app, &user).await?;
    peers::connect(&app, &t.text).await
}

async fn disconnect(State(app): Shared, Path(server): Path<String>) -> Answer {
    peers::disconnect(&app, &server).await
}
