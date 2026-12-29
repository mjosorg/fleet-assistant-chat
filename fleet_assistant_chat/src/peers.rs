//! The way in from other installations, and the code that connects two of them.
//!
//! The integration in Home Assistant passes on exactly these paths. Matrix traffic is signed by
//! the sender's server; the few calls of our own carry a secret made when connecting.
use crate::{
    App, Fail, homeserver,
    store::{self, Code, Link},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};

const CODE: &str = "FAC-KODE1:";
const ACCESS: &str = "x-fac-access";
const CODE_LIFE: u64 = 24 * 3600;
const MAX_BODY: usize = 4 * 1024 * 1024;

type Shared = State<Arc<App>>;
type Answer = Result<Json<Value>, Fail>;

pub struct Net {
    pub http: reqwest::Client,
    /// Shows that an answer on our external address really came from this app.
    id: String,
    /// Connections we are making right now: server name -> the secret we offered.
    offered: Mutex<BTreeMap<String, String>>,
}

#[derive(Serialize, Deserialize)]
struct Invitation {
    server: String,
    name: String,
    token: String,
}

#[derive(Serialize, Deserialize)]
struct Pair {
    token: String,
    server: String,
    name: String,
    secret: String,
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/peer/hello", get(hello))
        .route("/peer/pair", post(pair))
        .route("/peer/confirm", post(confirm))
        .route("/peer/people", get(people))
        .route("/peer/knows", post(knows))
        .route("/peer/goodbye", post(goodbye))
        .route("/_matrix/key/v2/server", get(pass_on))
        .route("/_matrix/federation/{*path}", any(from_connected))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(app)
}

async fn hello(State(app): Shared) -> Json<Value> {
    Json(json!({ "app": "fleet-assistant-chat", "id": app.net.id }))
}

/// Who is calling, from the secret made when connecting.
fn caller(app: &App, headers: &HeaderMap) -> Result<String, Fail> {
    let no = || Fail(StatusCode::UNAUTHORIZED, "Ingen tilgang".into());
    let (server, secret) = access(headers).ok_or_else(no)?;
    let state = app.store.lock();
    let link = state.links.get(server).ok_or_else(no)?;
    if link.theirs == store::sum(secret) {
        Ok(server.to_string())
    } else {
        Err(no())
    }
}

fn access(headers: &HeaderMap) -> Option<(&str, &str)> {
    headers.get(ACCESS)?.to_str().ok()?.split_once(' ')
}

/// The one who got a code asks to be connected.
async fn pair(State(app): Shared, Json(ask): Json<Pair>) -> Answer {
    let refused = || {
        Fail(
            StatusCode::UNAUTHORIZED,
            "Koden er brukt, trukket tilbake eller for gammel. Be om en ny.".into(),
        )
    };
    let hash = store::sum(&ask.token);
    let valid = |code: &Option<Code>| {
        code.as_ref()
            .is_some_and(|c| c.hash == hash && c.expires > store::now())
    };
    if !valid(&app.store.lock().code) {
        return Err(refused());
    }
    let own = app.store.server();
    if !store::check_name(&ask.server, &app.store.config) || ask.server == own {
        return Err(Fail::bad("Ugyldig adresse"));
    }
    // Calls back on the address they gave. That proves it is theirs, and that messages can get
    // through in both directions.
    app.net
        .call(&ask.server, "confirm", &own, &ask.secret, Some(json!({})))
        .await
        .map_err(|e| {
            Fail(
                StatusCode::BAD_GATEWAY,
                format!("Den andre boksen fikk ikke svar fra din: {}", e.1),
            )
        })?;
    let ours = store::secret();
    {
        let mut state = app.store.lock();
        if !valid(&state.code) {
            return Err(refused());
        }
        state.code = None;
        state.links.insert(
            ask.server,
            Link {
                name: house_name(&ask.name),
                ours: ask.secret,
                theirs: store::sum(&ours),
            },
        );
        app.store.save(&state)?;
    }
    homeserver::reload(&app);
    app.people.changed().await;
    Ok(Json(
        json!({ "name": app.store.config.name, "secret": ours }),
    ))
}

fn house_name(name: &str) -> String {
    let name = store::clean(name, 40);
    if name.is_empty() {
        "Uten navn".into()
    } else {
        name
    }
}

async fn confirm(State(app): Shared, headers: HeaderMap) -> Answer {
    let offered = app.net.offered.lock().unwrap_or_else(|e| e.into_inner());
    match access(&headers) {
        Some((server, secret))
            if offered
                .get(server)
                .is_some_and(|s| store::sum(s) == store::sum(secret)) =>
        {
            Ok(Json(json!({})))
        }
        _ => Err(Fail(StatusCode::UNAUTHORIZED, "Ingen tilgang".into())),
    }
}

/// Names for the invitation list of a connected house.
async fn people(State(app): Shared, headers: HeaderMap) -> Answer {
    caller(&app, &headers)?;
    Ok(Json(own_people(&app)))
}

fn own_people(app: &App) -> Value {
    let state = app.store.lock();
    let server = state.server.clone().unwrap_or_default();
    state
        .users
        .values()
        .map(|u| json!({ "id": format!("@{}:{server}", u.local), "name": u.name }))
        .collect()
}

/// Questions from a connected house. Everyone in a channel must be connected to everyone else, so
/// the one who invites asks about that first. Or: which public channels were made here?
async fn knows(State(app): Shared, headers: HeaderMap, Json(ask): Json<Value>) -> Answer {
    caller(&app, &headers)?;
    if ask["channels"] == true {
        let mut channels = app.people.channels(&app).await;
        channels.retain(|c| c["home"] == false && c["house"].is_null());
        return Ok(Json(json!({ "channels": channels })));
    }
    let server = ask["server"].as_str().unwrap_or_default();
    Ok(Json(
        json!({ "knows": app.store.lock().links.contains_key(server) }),
    ))
}

async fn goodbye(State(app): Shared, headers: HeaderMap) -> Answer {
    let server = caller(&app, &headers)?;
    remove(&app, &server).await?;
    Ok(Json(json!({})))
}

async fn remove(app: &App, server: &str) -> Result<Option<Link>, Fail> {
    let link = {
        let mut state = app.store.lock();
        let link = state.links.remove(server);
        app.store.save(&state)?;
        link
    };
    homeserver::reload(app);
    app.people.changed().await;
    Ok(link)
}

/// The Matrix server checks the signature and the list of connected servers itself. This stops
/// everyone else before they get that far.
async fn from_connected(State(app): Shared, request: Request) -> Response {
    let known = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(origin)
        .is_some_and(|server| app.store.lock().links.contains_key(server));
    if !known {
        // Not 403 or 404: too many of those can shut the whole house out at a shared proxy.
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "errcode": "M_FORBIDDEN", "error": "Not connected" })),
        )
            .into_response();
    }
    pass_on(State(app), request).await
}

/// The sender in `X-Matrix origin="a.no:443",destination=…`. None unless there is exactly one.
fn origin(header: &str) -> Option<&str> {
    let mut found = header
        .strip_prefix("X-Matrix ")?
        .split(',')
        .filter_map(|part| part.split_once('='))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("origin"))
        .map(|(_, value)| value.trim().trim_matches('"'));
    let first = found.next();
    first.filter(|_| found.next().is_none())
}

async fn pass_on(State(app): Shared, request: Request) -> Response {
    let unavailable = |why: &str| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "errcode": "M_UNKNOWN", "error": why })),
        )
            .into_response()
    };
    let path = request
        .uri()
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    let method = request.method().clone();
    let auth = request.headers().get(header::AUTHORIZATION).cloned();
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let mut onward = app
        .net
        .http
        .request(method, format!("{}{path}", homeserver::url(&app)))
        .timeout(Duration::from_secs(120));
    if let Some(auth) = auth {
        onward = onward.header(header::AUTHORIZATION, auth);
    }
    if !body.is_empty() {
        onward = onward
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    match onward.send().await {
        Ok(answer) => (
            answer.status(),
            [(header::CONTENT_TYPE, "application/json")],
            Body::from_stream(answer.bytes_stream()),
        )
            .into_response(),
        Err(_) => unavailable("The Matrix server does not answer"),
    }
}

// What the page can ask for.

pub fn make_code(app: &App) -> Answer {
    let token = store::secret();
    let expires = store::now() + CODE_LIFE;
    let mut state = app.store.lock();
    // One code at a time: a new one replaces the old one.
    state.code = Some(Code {
        hash: store::sum(&token),
        expires,
    });
    app.store.save(&state)?;
    let invitation = Invitation {
        server: state.server.clone().unwrap_or_default(),
        name: app.store.config.name.clone(),
        token,
    };
    let data = serde_json::to_vec(&invitation).map_err(|e| Fail::inside("kode", e))?;
    Ok(Json(
        json!({ "code": format!("{CODE}{}.", store::b64(&data)), "expires": expires }),
    ))
}

pub fn withdraw_code(app: &App) -> Answer {
    let mut state = app.store.lock();
    state.code = None;
    app.store.save(&state)?;
    Ok(Json(json!({})))
}

/// Finds the code in pasted text. Tolerates line breaks and text around it.
fn read_code(text: &str) -> Option<Invitation> {
    let rest = &text[text.find(CODE)? + CODE.len()..];
    let data: String = rest
        .split('.')
        .next()?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    serde_json::from_slice(&store::un_b64(&data)?).ok()
}

pub async fn connect(app: &App, text: &str) -> Answer {
    let code = read_code(text)
        .filter(|c| store::check_name(&c.server, &app.store.config))
        .ok_or_else(|| Fail::bad("Dette er ikke en hel koblingskode. Kopier alt og prøv igjen."))?;
    let own = app.store.server();
    if code.server == own {
        return Err(Fail::bad(
            "Koden er din egen. Den skal brukes hos den andre.",
        ));
    }
    let secret = store::secret();
    let offered = || app.net.offered.lock().unwrap_or_else(|e| e.into_inner());
    offered().insert(code.server.clone(), secret.clone());
    let ask = Pair {
        token: code.token,
        server: own.clone(),
        name: app.store.config.name.clone(),
        secret: secret.clone(),
    };
    let ask = serde_json::to_value(ask).map_err(|e| Fail::inside("kobling", e))?;
    let answer = app
        .net
        .call(&code.server, "pair", &own, "", Some(ask))
        .await;
    offered().remove(&code.server);
    let answer = answer?;
    let theirs = answer["secret"]
        .as_str()
        .filter(|s| s.len() >= 40)
        .ok_or_else(|| Fail(StatusCode::BAD_GATEWAY, "Uventet svar fra den andre".into()))?;
    let name = house_name(answer["name"].as_str().unwrap_or_default());
    {
        let mut state = app.store.lock();
        state.links.insert(
            code.server,
            Link {
                name: name.clone(),
                ours: theirs.into(),
                theirs: store::sum(&secret),
            },
        );
        app.store.save(&state)?;
    }
    homeserver::reload(app);
    app.people.changed().await;
    Ok(Json(json!({ "name": name })))
}

pub async fn disconnect(app: &App, server: &str) -> Answer {
    let own = app.store.server();
    if let Some(link) = remove(app, server).await? {
        // Best effort: if they are offline, they are shut out anyway.
        let _ = app
            .net
            .call(server, "goodbye", &own, &link.ours, Some(json!({})))
            .await;
    }
    Ok(Json(json!({})))
}

/// Asks all connected houses at once: server, name and answer from those that answer.
async fn ask_all(
    app: &Arc<App>,
    what: &'static str,
    body: Option<Value>,
) -> Vec<(String, String, Value)> {
    let links = app.store.lock().links.clone();
    let asked: Vec<_> = links
        .into_iter()
        .map(|(server, link)| {
            let (app, body) = (app.clone(), body.clone());
            tokio::spawn(async move {
                let own = app.store.server();
                let answer = app.net.call(&server, what, &own, &link.ours, body).await;
                Some((server, link.name, answer.ok()?))
            })
        })
        .collect();
    let mut answers = Vec::new();
    for task in asked {
        answers.extend(task.await.ok().flatten());
    }
    answers
}

/// Everyone who can be invited, and which connected houses answer right now.
pub async fn everyone(app: &Arc<App>) -> Value {
    let mut people = Vec::new();
    for p in own_people(app).as_array().into_iter().flatten() {
        people.push(json!({ "id": p["id"], "name": p["name"], "house": null }));
    }
    let mut online = Vec::new();
    for (server, house, answer) in ask_all(app, "people", None).await {
        for p in answer.as_array().into_iter().flatten().take(200) {
            let id = p["id"].as_str().unwrap_or_default();
            // A house can only speak for its own people.
            if id.starts_with('@') && id.split_once(':').is_some_and(|(_, s)| s == server) {
                let name = store::clean(p["name"].as_str().unwrap_or_default(), 60);
                people.push(json!({ "id": id, "name": name, "house": house }));
            }
        }
        online.push(server);
    }
    json!({ "people": people, "online": online })
}

fn must_connect(one: &str, other: &str) -> Fail {
    Fail::bad(format!(
        "{one} og {other} må koble seg sammen først. Alle husene i en kanal må være koblet til hverandre."
    ))
}

impl Net {
    pub fn new() -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Net {
            http,
            id: store::secret(),
            offered: Mutex::default(),
        })
    }

    /// Calls the app in another house, through its Home Assistant.
    async fn call(
        &self,
        server: &str,
        what: &str,
        own: &str,
        secret: &str,
        body: Option<Value>,
    ) -> Result<Value, Fail> {
        let url = format!("https://{server}/api/fleet_assistant_chat/{what}");
        let request = match body {
            Some(body) => self.http.post(url).json(&body),
            None => self.http.get(url),
        };
        let shown = server.trim_end_matches(":443");
        let away = |why: &str| Fail(StatusCode::BAD_GATEWAY, format!("{shown} {why}"));
        let answer = request
            .header(ACCESS, format!("{own} {secret}"))
            .send()
            .await
            .map_err(|e| {
                eprintln!("WARNING: {shown}: {e}");
                away("svarer ikke. Er boksen på nett, og er adressen riktig?")
            })?;
        let status = answer.status();
        let mut text = Vec::new();
        let mut answer = answer;
        while let Ok(Some(piece)) = answer.chunk().await {
            text.extend_from_slice(&piece);
            if text.len() > 1 << 20 {
                return Err(away("svarte noe uventet"));
            }
        }
        let value: Option<Value> = serde_json::from_slice(&text).ok();
        match value {
            Some(value) if status.is_success() => Ok(value),
            Some(Value::Object(value)) if value.get("error").is_some_and(Value::is_string) => {
                let why = store::clean(value["error"].as_str().unwrap_or_default(), 300);
                Err(Fail(StatusCode::BAD_GATEWAY, why))
            }
            _ if status == StatusCode::NOT_FOUND => Err(away(
                "svarer, men slipper ikke chatten gjennom. Er integrasjonen lagt inn der?",
            )),
            _ => Err(away("svarer, men chatten er ikke klar der")),
        }
    }

    /// Tries our own external address. Gives the reason when others will not get through.
    pub async fn check_own(&self, server: &str) -> Option<String> {
        match self.call(server, "hello", server, "", None).await {
            Ok(answer) if answer["id"] == self.id.as_str() => None,
            Ok(_) => Some("Adressen fører til en annen boks enn denne".into()),
            Err(e) => Some(e.1),
        }
    }

    /// Public channels made in the connected houses.
    pub async fn channels(&self, app: &Arc<App>) -> Vec<Value> {
        let mut found = Vec::new();
        for (server, house, answer) in
            ask_all(app, "knows", Some(json!({ "channels": true }))).await
        {
            for c in answer["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .take(200)
            {
                let name = store::clean(c["name"].as_str().unwrap_or_default(), 80);
                found.push(
                    json!({ "id": c["id"].as_str(), "name": name, "from": server,
                                   "house": house, "members": c["members"].as_u64() }),
                );
            }
        }
        found
    }

    /// A public channel in another house can be joined when we are connected to everyone in it.
    pub async fn may_join(&self, app: &App, server: &str, id: &str) -> Result<(), Fail> {
        let links = app.store.lock().links.clone();
        let own = app.store.server();
        let link = links
            .get(server)
            .ok_or_else(|| Fail::bad("Dere er ikke koblet til huset"))?;
        let ask = Some(json!({ "channels": true }));
        let answer = self.call(server, "knows", &own, &link.ours, ask).await?;
        let channel = answer["channels"]
            .as_array()
            .and_then(|all| all.iter().find(|c| c["id"] == id))
            .ok_or_else(|| Fail::bad("Kanalen finnes ikke lenger"))?;
        for house in channel["houses"].as_array().into_iter().flatten() {
            let other = house["server"].as_str().unwrap_or_default();
            if other != own && !links.contains_key(other) {
                let other = house_name(house["name"].as_str().unwrap_or_default());
                return Err(must_connect(&app.store.config.name, &other));
            }
        }
        Ok(())
    }

    pub async fn all_connected(
        &self,
        app: &App,
        target: &str,
        others: &BTreeSet<String>,
    ) -> Result<(), Fail> {
        let links = app.store.lock().links.clone();
        let own = app.store.server();
        let name = |s: &str| links.get(s).map_or(s.to_string(), |l| l.name.clone());
        let Some(link) = links.get(target) else {
            return Err(Fail::bad(format!(
                "Dere er ikke koblet til {}",
                name(target)
            )));
        };
        for other in others {
            let ask = Some(json!({ "server": other }));
            let answer = self.call(target, "knows", &own, &link.ours, ask).await?;
            if answer["knows"] != true {
                return Err(must_connect(&name(target), &name(other)));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders() {
        let h = r#"X-Matrix origin="a.no:443",destination="b.no:443",key="ed25519:1",sig="x""#;
        assert_eq!(origin(h), Some("a.no:443"));
        assert_eq!(origin("X-Matrix origin=a.no,key=1"), Some("a.no"));
        assert_eq!(origin("X-Matrix origin=a.no,origin=b.no"), None);
        assert_eq!(origin("Bearer x"), None);
        assert_eq!(origin("X-Matrix key=1"), None);
    }

    #[test]
    fn pasted_codes() {
        let data = store::b64(br#"{"server":"a.no:443","name":"A","token":"t"}"#);
        let (one, two) = data.split_at(10);
        let code = read_code(&format!("Hei! {CODE}{one}\n {two}. Hilsen A")).unwrap();
        assert_eq!(code.server, "a.no:443");
        assert!(read_code("FAC-KODE1:abc").is_none());
        assert!(read_code("").is_none());
    }
}
