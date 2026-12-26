//! The end of what a room made: its containers with their anonymous volumes, its pods, networks and
//! volumes, found by the label `scratchcrew.room`. The container socket of a room removes them when the
//! room ends, so that a test that a command killed leaks nothing past its worker. A new room also
//! removes the things of gone rooms of its own cache folder, as a socket that was killed could not.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use super::policy::{Kind, LIBPOD, ROOM};
use super::request;

/// The kinds in the order of their removal: a pod or a network can go only after its containers.
const ORDER: [Kind; 4] = [Kind::Container, Kind::Pod, Kind::Network, Kind::Volume];

fn calls(kind: Kind, filters: &str, id: &str) -> (String, String) {
    match kind {
        Kind::Container => (format!("/containers/json?all=1&filters={filters}"), format!("/containers/{id}?force=1&v=1")),
        Kind::Pod => (format!("{LIBPOD}/pods/json?filters={filters}"), format!("{LIBPOD}/pods/{id}?force=true")),
        Kind::Network => (format!("/networks?filters={filters}"), format!("/networks/{id}")),
        Kind::Volume => (format!("/volumes?filters={filters}"), format!("/volumes/{id}?force=1")),
    }
}

/// The id and the room of each thing in the answer of a list call. Volumes come in a field of
/// their own and go by their name.
fn listed(kind: Kind, answer: &Value) -> Vec<(String, String)> {
    let items = match kind {
        Kind::Volume => answer.get("Volumes").and_then(Value::as_array),
        Kind::Container | Kind::Pod | Kind::Network => answer.as_array(),
    };
    let field = |item: &Value, names: &[&str]| names.iter().find_map(|n| item.get(n).and_then(Value::as_str)).map(String::from);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = field(item, if kind == Kind::Volume { &["Name"] } else { &["Id", "ID"] })?;
            let labels = item.get("Labels").or_else(|| item.get("labels"));
            let room = labels.and_then(|l| l.get(ROOM)).and_then(Value::as_str).unwrap_or_default().to_string();
            Some((id, room))
        })
        .collect()
}

/// Removes each thing whose room `keep` refuses, kind by kind. A thing that is gone already counts
/// as removed. Gives the number of things that the service removed.
async fn remove(upstream: &Path, label: &str, remove: impl Fn(&str) -> bool) -> Result<usize> {
    let filters: String = url::form_urlencoded::byte_serialize(serde_json::json!({"label": [label]}).to_string().as_bytes()).collect();
    let mut removed = 0;
    for kind in ORDER {
        let (list, _) = calls(kind, &filters, "");
        let (status, body) = request(upstream, "GET", &list).await?;
        if status != 200 {
            // A service without pods answers 404 for their list.
            continue;
        }
        let answer: Value = serde_json::from_slice(&body).with_context(|| format!("the list of the {}s is no JSON", kind.name()))?;
        for (id, room) in listed(kind, &answer).into_iter().filter(|(_, room)| remove(room)) {
            // The room is gone, so nothing needs a graceful stop, which waits the stop time of the
            // container: a server that ignores SIGTERM holds the removal for its full time.
            if kind == Kind::Container {
                #[expect(clippy::let_underscore_must_use, reason = "a container that ended already needs no kill, and the removal below reports what fails")]
                let _ = request(upstream, "POST", &format!("/containers/{id}/kill")).await;
            }
            let (_, call) = calls(kind, &filters, &id);
            let (status, _) = request(upstream, "DELETE", &call).await?;
            if (200..300).contains(&status) {
                removed += 1;
            } else if status != 404 {
                eprintln!("scratchcrew: cannot remove the {} {id} of the room {room}: the service answered {status}", kind.name());
            }
        }
    }
    Ok(removed)
}

/// The value of the label of a room: its whole folder. The name alone does not say to which cache
/// folder a room belongs, and several cache folders can share one container service.
pub fn label(room: &Path) -> String {
    room.to_string_lossy().into_owned()
}

/// True if the label names a room of the folder `rooms` that is gone. The rooms of another folder
/// are not for this one to judge. A label of another form, and a room that cannot be looked at, stay.
fn gone(label: &str, rooms: &Path) -> bool {
    let room = Path::new(label);
    room.parent() == Some(rooms) && matches!(room.try_exists(), Ok(false))
}

pub async fn room(upstream: &Path, folder: &Path) -> Result<usize> {
    let own = label(folder);
    remove(upstream, &format!("{ROOM}={own}"), |room| room == own).await
}

pub async fn gone_rooms(upstream: &Path, rooms: &Path) -> Result<usize> {
    remove(upstream, ROOM, |room| gone(room, rooms)).await
}
