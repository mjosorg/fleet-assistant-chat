//! One Matrix client per person in the house. They run here on the box, so the keys stay here and
//! the browser only shows the result.
use crate::{
    App, Fail,
    guests::{self, Houses},
    homeserver, store,
};
use axum::http::StatusCode;
use hmac::{Hmac, KeyInit, Mac};
use matrix_sdk::{
    Client, LoopCtrl, Room, RoomMemberships, RoomState,
    authentication::matrix::MatrixSession,
    config::{RequestConfig, SyncSettings},
    deserialized_responses::TimelineEventKind,
    room::{MessagesOptions, power_levels::RoomPowerLevelChanges},
    ruma::{
        EventId, OwnedServerName, OwnedUserId, RoomId, UserId,
        api::client::{
            receipt::create_receipt::v3::ReceiptType,
            room::create_room::v3::{Request as CreateRoom, RoomPreset},
        },
        assign,
        events::{
            InitialStateEvent,
            receipt::ReceiptThread,
            room::{encryption::RoomEncryptionEventContent, message::RoomMessageEventContent},
        },
        int,
        serde::Raw,
        uint,
    },
};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, watch};

const MAX_TEXT: usize = 8000;

#[derive(Default)]
pub struct People(Mutex<HashMap<String, Arc<Person>>>);

pub struct Person {
    pub client: Client,
    pub id: OwnedUserId,
    name: Mutex<String>,
    /// Goes up when something happened that the page should show.
    pub changed: watch::Sender<u64>,
}

type Answer = Result<Value, Fail>;

/// A signed note that lets a person in Home Assistant log in at our own Matrix server.
fn login_note(key: &str, local: &str) -> String {
    let body = json!({ "sub": local, "exp": store::now() + 60 }).to_string();
    let text = format!(
        "{}.{}",
        store::b64(br#"{"alg":"HS256","typ":"JWT"}"#),
        store::b64(body.as_bytes())
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any length");
    mac.update(text.as_bytes());
    format!("{text}.{}", store::b64(&mac.finalize().into_bytes()))
}

/// The part of the Matrix name before the colon. It can never change afterwards.
fn pick_local(login: &str, taken: &BTreeSet<&str>) -> String {
    let mut base = String::new();
    for c in login.to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' | '.' | '_' | '-' => base.push(c),
            'æ' | 'ä' => base.push_str("ae"),
            'ø' | 'ö' => base.push('o'),
            'å' => base.push('a'),
            _ => {}
        }
    }
    let base: String = base
        .trim_matches(['.', '_', '-'])
        .chars()
        .take(30)
        .collect();
    let base = if base.is_empty() { "user".into() } else { base };
    // "conduit" is the Matrix server's own user.
    let free = |name: &str| name != "conduit" && !taken.contains(name);
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}{n}"))
        .find(|n| free(n))
        .expect("there is always a next number")
}

impl People {
    /// Logs the person in the first time, and gives back the same client later.
    pub async fn get(
        &self,
        app: &Arc<App>,
        ha_id: &str,
        login: &str,
        name: &str,
    ) -> Result<Arc<Person>, Fail> {
        let mut all = self.0.lock().await;
        if let Some(person) = all.get(ha_id) {
            person.rename(app, ha_id, name).await;
            return Ok(person.clone());
        }
        let user = {
            let mut state = app.store.lock();
            if let Some(user) = state.users.get(ha_id) {
                user.clone()
            } else {
                let taken = state.users.values().map(|u| u.local.as_str()).collect();
                let local = pick_local(if login.is_empty() { name } else { login }, &taken);
                let name = if name.is_empty() { &local } else { name }.to_string();
                let user = store::User { local, name };
                state.users.insert(ha_id.into(), user.clone());
                app.store.save(&state)?;
                user
            }
        };
        let person = connect(app, &user)
            .await
            .map_err(|e| Fail::inside("login", e))?;
        all.insert(ha_id.into(), person.clone());
        Ok(person)
    }

    /// All channels someone in the house is in, with the servers and the number of members.
    pub async fn rooms(&self) -> Vec<(Room, Houses, usize)> {
        let people: Vec<_> = self.0.lock().await.values().cloned().collect();
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        for room in people.iter().flat_map(|p| p.client.joined_rooms()) {
            if !seen.insert(room.room_id().to_owned()) {
                continue;
            }
            if let Ok(members) = room.members(RoomMemberships::ACTIVE).await {
                let houses = members
                    .iter()
                    .map(|m| m.user_id().server_name().to_string())
                    .collect();
                found.push((room, houses, members.len()));
            }
        }
        found
    }

    /// After the server has got the members of a channel anew, which it does not tell.
    pub async fn reread_members(
        &self,
        channels: impl Iterator<Item = &matrix_sdk::ruma::OwnedRoomId>,
    ) {
        let people: Vec<_> = self.0.lock().await.values().cloned().collect();
        for id in channels {
            let mut built_on = false;
            for person in &people {
                let Ok(room) = person.room(id.as_str(), RoomState::Joined) else {
                    continue;
                };
                room.mark_members_missing();
                if let Err(e) = room.sync_members().await {
                    eprintln!("WARNING: members: {e}");
                }
                // The other houses must build on something we made with the new members, or our
                // server still goes by the old ones. A join by someone who is in shows nowhere.
                if !built_on {
                    let content = json!({ "membership": "join", "displayname": *person.name.lock().await,
                                          "io.fleet_assistant.renewed": store::now() });
                    let sent =
                        room.send_state_event_raw("m.room.member", person.id.as_str(), content);
                    match sent.await {
                        Ok(_) => built_on = true,
                        Err(e) => eprintln!("WARNING: renew: {e}"),
                    }
                }
            }
        }
        self.changed().await;
    }

    /// The servers in one channel, if someone in the house is in it.
    pub async fn houses(&self, id: &str) -> Option<Houses> {
        let mut rooms = self.rooms().await.into_iter();
        rooms.find(|r| r.0.room_id() == id).map(|r| r.1)
    }

    /// The same from our server. A client can be a little behind it, also with what it did itself.
    pub async fn houses_now(&self, id: &str) -> Option<Houses> {
        use matrix_sdk::ruma::api::client::membership::get_member_events::v3::Request;
        let people: Vec<_> = self.0.lock().await.values().cloned().collect();
        let mut rooms = people
            .iter()
            .filter_map(|p| p.room(id, RoomState::Joined).ok());
        let room = rooms.next()?;
        let answer = room.client().send(Request::new(room.room_id().to_owned()));
        let mut houses = Houses::new();
        for event in answer.await.ok()?.chunk {
            let event = event.deserialize_as_unchecked::<Value>().ok()?;
            let who = event["state_key"]
                .as_str()
                .and_then(|s| UserId::parse(s).ok());
            let active = matches!(
                event["content"]["membership"].as_str(),
                Some("join" | "invite")
            );
            if let Some(who) = who.filter(|_| active) {
                houses.insert(who.server_name().to_string());
            }
        }
        Some(houses)
    }

    /// The servers in all channels. None when not everyone is logged in yet.
    pub async fn all_houses(&self, app: &App) -> Option<Houses> {
        let users = app.store.lock().users.len();
        if self.0.lock().await.len() < users {
            return None;
        }
        Some(self.rooms().await.into_iter().flat_map(|r| r.1).collect())
    }

    /// Is it a public channel that was made here and is for the connected houses too?
    pub async fn open_here(&self, app: &App, id: &str) -> bool {
        let open = |r: &Room| is_public(r) && !stays_home(r) && made_by(app, r).is_none();
        let rooms = self.rooms().await;
        rooms.iter().any(|r| r.0.room_id() == id && open(&r.0))
    }

    /// Public channels that someone in the house is in.
    pub async fn channels(&self, app: &App) -> Vec<Value> {
        let rooms = self.rooms().await.into_iter().filter(|r| is_public(&r.0));
        rooms
            .map(|(room, houses, members)| {
                let houses: Vec<_> = houses
                    .iter()
                    .map(|s| json!({ "server": s, "name": app.store.house(s) }))
                    .collect();
                json!({ "id": room.room_id(), "name": room_name(&room), "home": stays_home(&room),
                        "house": made_by(app, &room), "members": members, "houses": houses })
            })
            .collect()
    }

    pub async fn changed(&self) {
        for person in self.0.lock().await.values() {
            person.touch();
        }
    }
}

pub async fn connect_all(app: Arc<App>) {
    let users: Vec<_> = {
        let state = app.store.lock();
        state
            .users
            .iter()
            .map(|(id, u)| (id.clone(), u.clone()))
            .collect()
    };
    for (id, user) in users {
        // Already logged by `get`.
        let _ = app.people.get(&app, &id, &user.local, &user.name).await;
    }
}

async fn connect(app: &App, user: &store::User) -> Result<Arc<Person>, String> {
    let dir = app.store.config.dir.join("people").join(&user.local);
    let session_file = dir.join("session.json");
    let saved: Option<MatrixSession> = std::fs::read(&session_file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok());
    if saved.is_none() {
        // Keys without a login are of no use, and would clash with the new ones.
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let client = Client::builder()
        .homeserver_url(homeserver::url(app))
        .disable_well_known_lookup(true)
        .request_config(
            RequestConfig::new()
                .timeout(Duration::from_secs(40))
                .retry_limit(2),
        )
        .sqlite_store(&dir, None)
        .build()
        .await
        .map_err(|e| e.to_string())?;
    if let Some(session) = saved {
        client
            .restore_session(session)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        let note = login_note(&app.store.lock().login_key, &user.local);
        let mut data = serde_json::Map::new();
        data.insert("token".into(), note.into());
        client
            .matrix_auth()
            .login_custom("org.matrix.login.jwt", data)
            .map_err(|e| e.to_string())?
            .initial_device_display_name("Fleet Assistant Chat")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let session = client.matrix_auth().session().ok_or("no session")?;
        client
            .account()
            .set_display_name(Some(&user.name))
            .await
            .map_err(|e| e.to_string())?;
        let text = serde_json::to_vec(&session).map_err(|e| e.to_string())?;
        store::write(&session_file, &text).map_err(|e| e.to_string())?;
    }
    let id = client.user_id().ok_or("no user")?.to_owned();
    // The first answer contains the channels, so the page is right from the start.
    client
        .sync_once(SyncSettings::new().timeout(Duration::ZERO))
        .await
        .map_err(|e| e.to_string())?;
    let person = Arc::new(Person {
        client: client.clone(),
        id,
        name: Mutex::new(user.name.clone()),
        // Starts higher than before a restart, so an open page notices.
        changed: watch::Sender::new(store::now()),
    });
    let own = person.clone();
    tokio::spawn(async move {
        own.let_all_invite().await;
        let settings = SyncSettings::new().timeout(Duration::from_secs(30));
        loop {
            let own = &own;
            let result = client
                .sync_with_result_callback(settings.clone(), |answer| async move {
                    let news = answer?;
                    let rooms = &news.rooms;
                    if !(rooms.joined.is_empty()
                        && rooms.invited.is_empty()
                        && rooms.left.is_empty()
                        && news.to_device.is_empty())
                    {
                        own.touch();
                    }
                    Ok(LoopCtrl::Continue)
                })
                .await;
            if let Err(e) = result {
                eprintln!("WARNING: {}: {e}", own.id);
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
    Ok(person)
}

/// The house a person belongs to, as shown on the page. None is our own.
fn house(app: &App, user: &UserId) -> Option<String> {
    let server = user.server_name().as_str();
    (server != app.store.server()).then(|| app.store.house(server))
}

/// The house a channel was made in. None is our own.
fn made_by(app: &App, room: &Room) -> Option<String> {
    house(app, room.creators()?.first()?)
}

/// Everyone in the connected houses can find it and join.
fn is_public(room: &Room) -> bool {
    room.is_public() == Some(true)
}

/// Never leaves the box: public channels made before 0.2.0. Everything else must be encrypted.
fn stays_home(room: &Room) -> bool {
    room.create_content().is_some_and(|c| !c.federate)
}

fn matrix(what: &'static str) -> impl Fn(matrix_sdk::Error) -> Fail {
    move |e| Fail::inside(what, e)
}

fn room_name(room: &Room) -> String {
    store::clean(&room.name().unwrap_or_else(|| "No name".into()), 80)
}

impl Person {
    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Mends public channels this person made before 0.4.1, where nobody else could invite.
    async fn let_all_invite(&self) {
        for room in self.client.joined_rooms() {
            let ours = room.creators().is_some_and(|c| c.contains(&self.id));
            if !ours || !is_public(&room) {
                continue;
            }
            let closed = room.power_levels().await.is_ok_and(|p| p.invite > int!(0));
            if closed {
                let changes = RoomPowerLevelChanges {
                    invite: Some(0),
                    ..RoomPowerLevelChanges::new()
                };
                if let Err(e) = room.apply_power_level_changes(changes).await {
                    eprintln!("WARNING: who may invite: {e}");
                }
            }
        }
    }

    async fn rename(&self, app: &App, ha_id: &str, name: &str) {
        let mut current = self.name.lock().await;
        if name.is_empty() || *current == name {
            return;
        }
        if let Err(e) = self.client.account().set_display_name(Some(name)).await {
            eprintln!("WARNING: new name: {e}");
            return;
        }
        *current = name.to_string();
        let mut state = app.store.lock();
        if let Some(user) = state.users.get_mut(ha_id) {
            user.name = name.to_string();
        }
        let _ = app.store.save(&state);
    }

    fn room(&self, id: &str, wanted: RoomState) -> Result<Room, Fail> {
        RoomId::parse(id)
            .ok()
            .and_then(|id| self.client.get_room(&id))
            .filter(|r| r.state() == wanted)
            .ok_or_else(|| Fail(StatusCode::NOT_FOUND, "You are not in the channel".into()))
    }

    pub async fn overview(&self, app: &App) -> Value {
        let mut rooms: Vec<Value> = self
            .client
            .joined_rooms()
            .iter()
            .map(|r| {
                json!({ "id": r.room_id(), "name": room_name(r), "public": is_public(r),
                        "home": stays_home(r), "house": made_by(app, r),
                        "unread": r.unread_notification_counts().notification_count })
            })
            .collect();
        rooms.sort_by_key(|r| {
            (
                r["public"] == false,
                r["name"].as_str().unwrap_or_default().to_lowercase(),
            )
        });
        let mut invites = Vec::new();
        for room in self.client.invited_rooms() {
            let by = room.invite_details().await.ok();
            let who = by.as_ref().map(|i| {
                let name = i.inviter.as_ref().map(|m| m.name().to_string());
                name.unwrap_or_else(|| i.inviter_id.localpart().to_string())
            });
            invites.push(
                json!({ "id": room.room_id(), "name": room_name(&room), "by": who,
                "house": by.and_then(|i| house(app, &i.inviter_id)) }),
            );
        }
        json!({ "rooms": rooms, "invites": invites })
    }

    /// Public channels here and in the connected houses that the person is not in yet.
    pub async fn public(&self, app: &Arc<App>) -> Value {
        let mut all = app.people.channels(app).await;
        // Those already here come first, so the rest are only found elsewhere.
        all.extend(app.net.channels(app).await);
        let mut seen: BTreeSet<String> = self
            .client
            .joined_rooms()
            .iter()
            .map(|r| r.room_id().to_string())
            .collect();
        all.retain(|c| seen.insert(c["id"].as_str().unwrap_or_default().into()));
        all.into()
    }

    pub async fn create(&self, name: &str, public: bool) -> Answer {
        let name = store::clean(name, 60);
        if name.is_empty() {
            return Err(Fail::bad("Give the channel a name"));
        }
        let encrypted = RoomEncryptionEventContent::with_recommended_defaults();
        // In a public channel only the one who made it could otherwise invite.
        let anyone_invites = Raw::new(&json!({ "invite": 0 }))
            .map_err(|e| Fail::inside("new channel", e))?
            .cast_unchecked();
        let request = assign!(CreateRoom::new(), {
            name: Some(name),
            preset: Some(if public { RoomPreset::PublicChat } else { RoomPreset::PrivateChat }),
            power_level_content_override: Some(anyone_invites),
            initial_state: vec![InitialStateEvent::with_empty_state_key(encrypted).to_raw_any()],
        });
        let room = self
            .client
            .create_room(request)
            .await
            .map_err(matrix("new channel"))?;
        self.settle(room.room_id()).await;
        Ok(json!({ "id": room.room_id() }))
    }

    /// Waits a little until the channel has come through, so the page finds it right away.
    async fn settle(&self, id: &RoomId) {
        for _ in 0..50 {
            if let Some(room) = self.client.get_room(id)
                && room.state() == RoomState::Joined
                && room.name().is_some()
                && room.create_content().is_some()
                && room.join_rule().is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.touch();
    }

    /// `from` is the connected house a public channel was found in. Empty when it is here already,
    /// or for an invitation.
    pub async fn join(&self, app: &Arc<App>, id: &str, from: &str) -> Answer {
        let id = RoomId::parse(id).map_err(|_| Fail::bad("Unknown channel"))?;
        let mut via: Vec<OwnedServerName> = Vec::new();
        if !from.is_empty() {
            guests::before_join(app, from, id.as_str(), false).await?;
            via.push(from.try_into().map_err(|_| Fail::bad("Unknown house"))?);
        } else if let Ok(room) = self.room(id.as_str(), RoomState::Invited) {
            let invite = room.invite_details().await.map_err(matrix("invitation"))?;
            let from = invite.inviter_id.server_name().as_str();
            let connected = app.store.lock().links.contains_key(from);
            if connected {
                guests::before_join(app, from, id.as_str(), true).await?;
            }
        }
        let joined = self.client.join_room_by_id_or_alias((&*id).into(), &via);
        joined.await.map_err(|e| {
            eprintln!("WARNING: join: {e}");
            Fail(
                StatusCode::BAD_GATEWAY,
                "Could not join. Is the other box online? Try again a little later.".into(),
            )
        })?;
        self.settle(&id).await;
        Ok(json!({}))
    }

    /// Leaves a channel, or says no to an invitation.
    pub async fn leave(&self, id: &str) -> Answer {
        let room = self
            .room(id, RoomState::Joined)
            .or_else(|_| self.room(id, RoomState::Invited))?;
        room.leave().await.map_err(matrix("leaving the channel"))?;
        self.touch();
        Ok(json!({}))
    }

    pub async fn send(&self, id: &str, text: &str) -> Answer {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_TEXT {
            return Err(Fail::bad(format!(
                "The message must have between 1 and {MAX_TEXT} characters"
            )));
        }
        let room = self.room(id, RoomState::Joined)?;
        if !stays_home(&room) {
            let state = room
                .latest_encryption_state()
                .await
                .map_err(matrix("sending"))?;
            if !state.is_encrypted() {
                return Err(Fail::bad(
                    "The channel is not encrypted, so the app does not send messages there",
                ));
            }
        }
        room.send(RoomMessageEventContent::text_plain(text))
            .await
            .map_err(matrix("sending"))?;
        Ok(json!({}))
    }

    pub async fn read(&self, id: &str, event: &str) -> Answer {
        let event = EventId::parse(event).map_err(|_| Fail::bad("Unknown message"))?;
        self.room(id, RoomState::Joined)?
            .send_single_receipt(ReceiptType::ReadPrivate, ReceiptThread::Unthreaded, event)
            .await
            .map_err(matrix("read"))?;
        Ok(json!({}))
    }

    pub async fn invite(&self, app: &Arc<App>, id: &str, user: &str) -> Answer {
        let user = UserId::parse(user).map_err(|_| Fail::bad("Unknown person"))?;
        let room = self.room(id, RoomState::Joined)?;
        let levels = room
            .power_levels()
            .await
            .map_err(|e| Fail::inside("invitation", e))?;
        if !levels.user_can_invite(&self.id) {
            return Err(Fail::bad(
                "Only the one who made this channel can invite to it, until their house has updated the app",
            ));
        }
        let own = app.store.server();
        let target = user.server_name().as_str();
        if target != own {
            if stays_home(&room) {
                return Err(Fail::bad(
                    "This channel is for this house only. Make a new one to include other houses.",
                ));
            }
            guests::before_invite(app, target, id).await?;
        }
        room.invite_user_by_id(&user).await.map_err(|e| {
            eprintln!("WARNING: invite: {e}");
            Fail(
                StatusCode::BAD_GATEWAY,
                "The invitation did not get through. Is the other box online?".into(),
            )
        })?;
        self.touch();
        Ok(json!({}))
    }

    /// The newest messages, or those before `from`.
    pub async fn messages(&self, app: &App, id: &str, from: Option<String>) -> Answer {
        let room = self.room(id, RoomState::Joined)?;
        let members = room
            .members(RoomMemberships::ACTIVE)
            .await
            .map_err(matrix("members"))?;
        let mut options = MessagesOptions::backward();
        options.limit = uint!(60);
        options.from = from;
        let page = room.messages(options).await.map_err(matrix("messages"))?;
        let mut names: BTreeMap<OwnedUserId, String> = members
            .iter()
            .map(|m| (m.user_id().to_owned(), m.name().to_string()))
            .collect();
        let mut list = Vec::new();
        for event in page.chunk.iter().rev() {
            let Ok(raw) = event.raw().deserialize_as_unchecked::<Value>() else {
                continue;
            };
            let Some(sender) = raw["sender"].as_str().and_then(|s| UserId::parse(s).ok()) else {
                continue;
            };
            if !names.contains_key(&sender) {
                let member = room.get_member_no_sync(&sender).await.ok().flatten();
                let name = member.map_or(sender.localpart().into(), |m| m.name().to_string());
                names.insert(sender.clone(), name);
            }
            let content = &raw["content"];
            let line = match raw["type"].as_str().unwrap_or_default() {
                _ if matches!(event.kind, TimelineEventKind::UnableToDecrypt { .. }) => {
                    json!({ "kind": "locked" })
                }
                "m.room.message" if content["msgtype"].is_string() => {
                    let text = match content["msgtype"].as_str() {
                        Some("m.text" | "m.notice" | "m.emote") => content["body"].as_str(),
                        _ => None,
                    };
                    json!({ "kind": "text", "attachment": text.is_none(), "text": text.unwrap_or("(Attachments cannot be shown)") })
                }
                "m.room.member" => {
                    let before = raw["unsigned"]["prev_content"]["membership"].as_str();
                    let after = content["membership"].as_str();
                    let whom = store::clean(
                        content["displayname"]
                            .as_str()
                            .or(raw["state_key"].as_str())
                            .unwrap_or_default(),
                        60,
                    );
                    match after {
                        _ if before == after => continue,
                        Some("join") => json!({ "kind": "event", "text": "joined" }),
                        Some("leave") if raw["state_key"] == raw["sender"] => {
                            json!({ "kind": "event", "text": "left" })
                        }
                        Some("invite") => {
                            json!({ "kind": "event", "text": format!("invited {whom}") })
                        }
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let mut line = line;
            line["id"] = raw["event_id"].clone();
            line["at"] = raw["origin_server_ts"].clone();
            line["mine"] = (sender == self.id).into();
            line["house"] = house(app, &sender).into();
            line["name"] = store::clean(&names[&sender], 60).into();
            list.push(line);
        }
        let members: Vec<Value> = members
            .iter()
            .map(|m| {
                json!({ "id": m.user_id(), "name": store::clean(m.name(), 60),
                        "house": house(app, m.user_id()),
                        "invited": m.membership().as_str() == "invite" })
            })
            .collect();
        let last = page
            .chunk
            .first()
            .and_then(|e| e.event_id().map(ToString::to_string));
        Ok(json!({ "messages": list, "members": members, "last": last,
                   "older": page.end.filter(|_| !page.chunk.is_empty()) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_names() {
        let taken = BTreeSet::from(["kari"]);
        assert_eq!(pick_local("Kari", &taken), "kari2");
        assert_eq!(pick_local("Bjørn Åge", &taken), "bjornage");
        assert_eq!(pick_local("../../x", &taken), "x");
        assert_eq!(pick_local("..", &taken), "user");
        assert_eq!(pick_local("conduit", &taken), "conduit2");
    }
}
