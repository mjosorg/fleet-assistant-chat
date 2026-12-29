//! Houses we are not connected to ourselves, but share a channel with.
//!
//! Everyone in a channel sends directly to everyone else, so the Matrix servers must accept each
//! other. A house that is connected with a code vouches for the others in the channels we share
//! with it. Such a guest only gets Matrix traffic through: it cannot ask our app about anything.
use crate::{
    App, Fail, homeserver, peers,
    store::{self, Guest},
};
use matrix_sdk::ruma::{OwnedRoomId, OwnedServerName};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

const MAX: usize = 200;
/// How long a guest may stay without a common channel, so that there is time to join.
const GRACE: u64 = 3600;
const QUICK: Duration = Duration::from_secs(8);

/// Takes in the houses that `by` vouches for. Gives back the ones that were new.
async fn add(app: &App, by: &str, houses: &Value) -> Result<Vec<Value>, Fail> {
    let mut new = Vec::new();
    {
        let mut state = app.store.lock();
        for house in houses.as_array().into_iter().flatten() {
            let server = house["server"].as_str().unwrap_or_default();
            if state.guests.len() >= MAX
                || state.lets_in(server)
                || state.blocked.contains(server)
                || state.server.as_deref() == Some(server)
                || !store::check_name(server, &app.store.config)
            {
                continue;
            }
            let guest = Guest {
                name: peers::house_name(house["name"].as_str().unwrap_or_default()),
                via: by.into(),
                since: store::now(),
            };
            state.guests.insert(server.into(), guest);
            new.push(house.clone());
        }
        if new.is_empty() {
            return Ok(new);
        }
        app.store.save(&state)?;
    }
    homeserver::reload(app);
    // The Matrix server reads its list on a signal, without an answer.
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.people.changed().await;
    Ok(new)
}

/// Vouches for a house to those we are connected to in the channel. Gives back the names of
/// those that say no. The ones that do not answer ask for themselves when they are back.
async fn vouch(app: &Arc<App>, channel: &str, house: &Value, skip: &str) -> Vec<String> {
    let mut houses = app.people.houses(channel).await.unwrap_or_default();
    houses.retain(|s| *s != house["server"] && s != skip);
    let body = json!({ "meet": house, "channel": channel });
    let answers = peers::ask(app, Some(&houses), "knows", Some(body), QUICK).await;
    let no = answers.into_iter().filter(|(_, _, a)| a["met"] != true);
    no.map(|(_, name, _)| name).collect()
}

/// A connected house vouches for another. The word is passed on to those only we know.
pub async fn meet(app: &Arc<App>, by: &str, ask: &Value) -> Result<Value, Fail> {
    let new = add(app, by, &json!([ask["meet"]])).await?;
    let channel = ask["channel"].as_str().unwrap_or_default();
    for house in &new {
        // Boxed because it can lead back here, in another house.
        Box::pin(vouch(app, channel, house, by)).await;
    }
    let server = ask["meet"]["server"].as_str().unwrap_or_default();
    Ok(json!({ "met": app.store.lock().lets_in(server) }))
}

/// A connected house wants to join a channel: tells the others in it, and says who they are.
pub async fn let_join(app: &Arc<App>, caller: &str, channel: &str) -> Result<Value, Fail> {
    let houses = app.people.houses_now(channel).await.unwrap_or_default();
    let invited = houses.contains(caller);
    if !invited && !app.people.open_here(app, channel).await {
        return Err(Fail::bad("The channel no longer exists"));
    }
    let house = json!({ "server": caller, "name": app.store.house(caller) });
    let refused = vouch(app, channel, &house, "").await;
    let others: Vec<Value> = houses
        .iter()
        .filter(|s| *s != caller && **s != app.store.server())
        .map(|s| json!({ "server": s, "name": app.store.house(s), "channel": channel }))
        .collect();
    Ok(json!({ "houses": others, "refused": refused }))
}

/// Everyone who shares a channel with both us and the caller.
pub async fn neighbours(app: &App, caller: &str) -> Value {
    let own = app.store.server();
    let mut found = Vec::new();
    for (room, houses, _) in app.people.rooms().await {
        if houses.contains(caller) {
            let others = houses.iter().filter(|s| *s != caller && **s != own);
            found.extend(others.map(
                |s| json!({ "server": s, "name": app.store.house(s), "channel": room.room_id() }),
            ));
        }
    }
    found.into()
}

fn refused(names: &[String], who: &str) -> Fail {
    Fail::bad(format!(
        "{} does not let {who} in. Either the app must be updated there, or the houses have been disconnected from each other.",
        names.join(" + ")
    ))
}

/// Before one of us joins a channel that `from` knows.
pub async fn before_join(
    app: &Arc<App>,
    from: &str,
    channel: &str,
    invited: bool,
) -> Result<(), Fail> {
    let answer = app
        .net
        .ask_one(app, from, "knows", json!({ "join": channel }))
        .await?;
    let name = app.store.house(from);
    let Some(houses) = answer["houses"].as_array() else {
        // Before 0.3.0 the one who invited had already checked that all were connected.
        return if invited {
            Ok(())
        } else {
            Err(Fail::bad(format!("{name} must update the chat app first")))
        };
    };
    let no: Vec<String> = answer["refused"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some(store::clean(n.as_str()?, 40)))
        .collect();
    if !no.is_empty() {
        return Err(refused(&no, &app.store.config.name));
    }
    let left = {
        let state = app.store.lock();
        let mut servers = houses.iter().filter_map(|h| h["server"].as_str());
        servers.any(|s| state.blocked.contains(s))
    };
    if left {
        return Err(Fail::bad(
            "A house you have disconnected is in the channel. Connect again with a new code first.",
        ));
    }
    add(app, from, &answer["houses"]).await?;
    Ok(())
}

/// Before one of us invites someone in a connected house to a channel.
pub async fn before_invite(app: &Arc<App>, target: &str, channel: &str) -> Result<(), Fail> {
    if !app.store.lock().links.contains_key(target) {
        return Err(Fail::bad("You are not connected to that house"));
    }
    let houses = app.people.houses(channel).await.unwrap_or_default();
    if houses.contains(target) {
        return Ok(());
    }
    let name = app.store.house(target);
    let house = json!({ "server": target, "name": name });
    let no = vouch(app, channel, &house, "").await;
    if !no.is_empty() {
        return Err(refused(&no, &name));
    }
    let own = app.store.server();
    for other in houses.iter().filter(|s| **s != own) {
        let shown = app.store.house(other);
        let house = json!({ "server": other, "name": shown });
        let ask = json!({ "meet": house, "channel": channel });
        if app.net.ask_one(app, target, "knows", ask).await?["met"] != true {
            return Err(refused(&[name], &shown));
        }
    }
    Ok(())
}

/// Asks the connected houses whom we share channels with, in case we were away when someone came.
pub async fn catch_up(app: &Arc<App>, limit: Duration) {
    let ask = Some(json!({ "neighbours": true }));
    let mut unseen = BTreeMap::new();
    for (by, _, answer) in peers::ask(app, None, "knows", ask, limit).await {
        find_unseen(app, &by, &answer["neighbours"], &mut unseen).await;
        for house in add(app, &by, &answer["neighbours"])
            .await
            .unwrap_or_default()
        {
            let channel = house["channel"].as_str().unwrap_or_default();
            vouch(app, channel, &house, &by).await;
        }
    }
    if !unseen.is_empty() {
        homeserver::refetch(app, &unseen).await;
    }
}

/// Finds channels where `by` sees a house that we do not. That happens when we joined while the
/// house was away: its signing key could not be fetched, so our server left its people out and
/// turns down all they write. When the house answers again, the members can be fetched anew.
async fn find_unseen(
    app: &App,
    by: &str,
    houses: &Value,
    unseen: &mut BTreeMap<OwnedRoomId, OwnedServerName>,
) {
    let Ok(from) = OwnedServerName::try_from(by) else {
        return;
    };
    for house in houses.as_array().into_iter().flatten().take(MAX) {
        let server = house["server"].as_str().unwrap_or_default();
        let Ok(channel) = OwnedRoomId::try_from(house["channel"].as_str().unwrap_or_default())
        else {
            continue;
        };
        // It goes into a command, so nothing but what our own ids are made of.
        let plain = |c: char| c.is_ascii_alphanumeric() || "!:._-".contains(c);
        let known = channel.as_str().chars().all(plain) && app.store.lock().lets_in(server);
        let seen = app.people.houses(channel.as_str()).await;
        if known
            && seen.is_some_and(|s| !s.contains(server))
            && !unseen.contains_key(&channel)
            && app.net.answers(server).await
        {
            unseen.insert(channel, from.clone());
        }
    }
}

/// Lets go of guests we no longer share a channel with.
async fn tidy(app: &App) {
    let Some(shared) = app.people.all_houses(app).await else {
        return;
    };
    let gone = {
        let mut state = app.store.lock();
        let before = state.guests.len();
        let old = store::now().saturating_sub(GRACE);
        state
            .guests
            .retain(|server, g| shared.contains(server) || g.since > old);
        let gone = state.guests.len() < before;
        if gone {
            let _ = app.store.save(&state);
        }
        gone
    };
    if gone {
        homeserver::reload(app);
        app.people.changed().await;
    }
}

pub async fn look_after(app: Arc<App>) {
    let seconds = std::env::var("FAC_PAUSE").ok().and_then(|s| s.parse().ok());
    let pause = Duration::from_secs(seconds.unwrap_or(120));
    loop {
        tokio::time::sleep(pause).await;
        if app.store.lock().server.is_some() {
            catch_up(&app, QUICK).await;
            tidy(&app).await;
        }
    }
}

/// The servers in a channel.
pub type Houses = BTreeSet<String>;
