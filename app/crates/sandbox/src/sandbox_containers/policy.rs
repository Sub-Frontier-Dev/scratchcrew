//! The rules of the container socket of a worker: which calls of the Docker and Podman APIs pass,
//! which need the container to be the worker's own, which reach only its own things, and which
//! never pass. It decides only, the server in mod.rs acts. A worker may see all containers and use
//! all images, but it may change only what it made: each thing that it makes gets its label.

use std::path::Path;

use serde_json::{Map, Value};

/// The start of each path of the own API of Podman that the socket itself calls. Podman answers such
/// a path only with a version in it, and takes each version from this one on.
pub const LIBPOD: &str = "/v4.0.0/libpod";

/// The label that names the room of the worker that made a container, pod, volume or network.
pub const OWNER: &str = "scratchcrew.owner";

/// The label that names the room whose commands made a thing, by its folder. The container socket of the room
/// removes all that has it when the room ends.
pub const ROOM: &str = "scratchcrew.room";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Container,
    Pod,
    Volume,
    Network,
}

impl Kind {
    fn of(segment: &str) -> Option<Kind> {
        match segment {
            "containers" => Some(Kind::Container),
            "pods" => Some(Kind::Pod),
            "volumes" => Some(Kind::Volume),
            "networks" => Some(Kind::Network),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Container => "container",
            Kind::Pod => "pod",
            Kind::Volume => "volume",
            Kind::Network => "network",
        }
    }

    pub fn inspect(self, id: &str) -> (String, &'static [&'static str]) {
        match self {
            Kind::Container => (format!("/containers/{id}/json"), &["Config", "Labels"]),
            Kind::Pod => (format!("{LIBPOD}/pods/{id}/json"), &["Labels"]),
            Kind::Volume => (format!("/volumes/{id}"), &["Labels"]),
            Kind::Network => (format!("/networks/{id}"), &["Labels"]),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Pass,
    Create {
        kind: Kind,
        libpod: bool,
    },
    Owned {
        kind: Kind,
        id: String,
    },
    /// It starts the container or pod with this id, as `Owned` does. Its answer waits until the
    /// network of the worker reaches the published ports.
    Start {
        kind: Kind,
        id: String,
    },
    Prune(Kind),
    Refuse(&'static str),
}

/// The route of a call with `method` on `target`, a path with an optional query, such as
/// `/v1.41/containers/abc/stop?t=10` or `/v5.0.0/libpod/containers/abc`.
pub fn route(method: &str, target: &str) -> Route {
    let path = target.split('?').next().unwrap_or_default();
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.first().and_then(|s| s.strip_prefix('v')).is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        segments.remove(0);
    }
    let libpod = segments.first() == Some(&"libpod");
    if libpod {
        segments.remove(0);
    }
    let changes = !matches!(method, "GET" | "HEAD");
    match segments.as_slice() {
        ["play" | "kube", ..] if changes => Route::Refuse("pods from kube files have no owner"),
        ["system", "prune"] => Route::Refuse("a prune of all kinds removes the things of other workers too. Prune containers, volumes or networks one kind at a time"),
        ["pods", "prune"] => Route::Refuse("a prune of pods takes no filter, so it removes the pods of other workers too. Remove your pods by name"),
        ["images", "prune"] if !names_a_label(target) => {
            Route::Refuse("a prune of images without a label removes the images of other workers and of the user too. Remove your images by name, or prune the images of one label")
        }
        ["build", "prune"] => Route::Refuse("a prune of the build cache removes the cache of other workers and of the user too"),
        [kind, "prune"] => Kind::of(kind).map_or(Route::Pass, Route::Prune),
        [kind, "create"] if changes => Kind::of(kind).map_or(Route::Pass, |kind| Route::Create { kind, libpod }),
        [kind @ ("containers" | "pods"), id, "start" | "restart"] if method == "POST" => Kind::of(kind).map_or(Route::Pass, |kind| Route::Start { kind, id: id.to_string() }),
        [kind, id, ..] if changes => Kind::of(kind).map_or(Route::Pass, |kind| Route::Owned { kind, id: id.to_string() }),
        _ => Route::Pass,
    }
}

/// True if the filters of the prune in `target` hold a label, so that it removes only the things
/// with that label. The cleanup of a test library works this way.
fn names_a_label(target: &str) -> bool {
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let given = url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "filters").map(|(_, value)| value.into_owned());
    let Some(Ok(Value::Object(filters))) = given.as_deref().map(serde_json::from_str::<Value>) else { return false };
    match filters.get("label") {
        Some(Value::Array(labels)) => !labels.is_empty(),
        Some(Value::Object(labels)) => !labels.is_empty(),
        _ => false,
    }
}

/// The target of a prune with the label of `owner` added to its filters, so that it removes only
/// what the owner made. The service joins label filters with and, so each filter of the caller still
/// holds. Filters that cannot be read give an error: without the label the prune would reach the
/// things of other workers.
pub fn owned_prune(target: &str, owner: &str) -> Result<String, String> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let given = pairs.iter().position(|(key, _)| key == "filters").map(|at| pairs.remove(at).1);
    let mut filters = match given.as_deref().map(serde_json::from_str::<Value>) {
        None => Map::new(),
        Some(Ok(Value::Object(filters))) => filters,
        Some(_) => return Err("the filters of the prune are no JSON object".into()),
    };
    // A filter is a list of values, or in the older form a map of each value to whether it holds.
    for value in filters.values_mut() {
        *value = match value.take() {
            Value::Array(list) => Value::Array(list),
            Value::Object(map) => Value::Array(map.into_iter().filter(|(_, on)| on == &Value::Bool(true)).map(|(v, _)| Value::String(v)).collect()),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return Err("a filter of the prune is no list".into()),
        };
    }
    let labels = filters.entry("label").or_insert_with(|| Value::Array(Vec::new()));
    labels.as_array_mut().ok_or("the label filter of the prune is no list")?.push(Value::String(format!("{OWNER}={owner}")));
    pairs.insert(0, ("filters".into(), Value::Object(filters).to_string()));
    Ok(format!("{path}?{}", url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()))
}

pub struct Made<'a> {
    pub owner: &'a str,
    /// The value of the label [`ROOM`].
    pub room: String,
    pub service: &'a Path,
    pub own: &'a Path,
    /// The commands of the room have a network of their own, which serves the fixed ports of the
    /// containers that they make.
    pub own_network: bool,
}

/// A TCP port that a container asked for on a fixed port of the computer. The service publishes it
/// on a free port of the loopback instead, and the room serves `port` in its own network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed {
    pub port: u16,
    pub container: u16,
}

/// The body of a call that makes a thing, as the room passes it on, and the fixed ports that the
/// room must serve. The thing gets the labels of the owner and of the room. A mount of the socket
/// of the service becomes a mount of the socket of the room, so that a container such as Ryuk of
/// Testcontainers keeps the rules of its worker. Each fixed TCP port goes to a free port of the
/// loopback, so that two workers can ask for one fixed port and no port is open to the LAN.
pub fn prepared(kind: Kind, libpod: bool, body: &[u8], made: &Made) -> Result<(Vec<u8>, Vec<Fixed>), String> {
    let unread = |why: String| format!("cannot add the owner to the {}: {why}", kind.name());
    let mut value: Value =
        if body.iter().all(u8::is_ascii_whitespace) { Value::Object(Map::new()) } else { serde_json::from_slice(body).map_err(|e| unread(format!("the body is no JSON: {e}")))? };
    let object = value.as_object_mut().ok_or_else(|| unread("the body is no JSON object".into()))?;
    if made.own_network && matches!(kind, Kind::Container | Kind::Pod) && host_network(object) {
        return Err(HOST_NETWORK.into());
    }
    label(object, kind, libpod, made);
    let mut fixed = Vec::new();
    if matches!(kind, Kind::Container) {
        socket_mounts(object, made);
    }
    if made.own_network && matches!(kind, Kind::Container | Kind::Pod) {
        docker_ports(object, &mut fixed);
        libpod_ports(object, &mut fixed);
    }
    Ok((serde_json::to_vec(&value).map_err(|e| e.to_string())?, fixed))
}

/// Why the room makes no container with the network of the host, and what works. The commands of a
/// room have a network of their own, and the host of a container is the computer of the service,
/// so neither side would reach the other, and a fixed port would meet that of another worker.
const HOST_NETWORK: &str = "a container with the network of the host (--network=host) does not share the network of your commands here, so it would not reach them and they would not reach it. \
    Publish its ports with -p and use 127.0.0.1 and that port from your commands. Let containers reach each other on one network of their own (docker network create), by their names";

/// True if the body asks for the network of the host: `HostConfig.NetworkMode` of the Docker API, or
/// `netns.nsmode` of Podman.
fn host_network(object: &mut Map<String, Value>) -> bool {
    let is_host = |value: &Value| value.as_str().is_some_and(|mode| mode.eq_ignore_ascii_case("host"));
    let docker = fields(object, "HostConfig").filter_map(Value::as_object_mut).any(|config| fields(config, "NetworkMode").any(|mode| is_host(mode)));
    docker || fields(object, "netns").filter_map(Value::as_object_mut).any(|netns| fields(netns, "nsmode").any(|mode| is_host(mode)))
}

/// Go reads the keys of JSON without regard to case, so `Labels` and `labels` are one field for the
/// service. These are the values of all keys of `object` that spell `name`.
pub(super) fn fields<'a>(object: &'a mut Map<String, Value>, name: &'a str) -> impl Iterator<Item = &'a mut Value> {
    object.iter_mut().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
}

pub(super) fn put(object: &mut Map<String, Value>, name: &str, value: Value) {
    let keys: Vec<String> = object.keys().filter(|k| k.eq_ignore_ascii_case(name)).cloned().collect();
    if keys.is_empty() {
        object.insert(name.into(), value);
    } else {
        for key in keys {
            object.insert(key, value.clone());
        }
    }
}

fn scalar(object: &Map<String, Value>, name: &str) -> Option<String> {
    let value = object.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?.1;
    value.as_str().map(String::from).or_else(|| value.as_u64().map(|n| n.to_string()))
}

/// The labels of the owner and of the room go into each key of labels that the body has, each with
/// all labels. A body without one gets the key of its API: Podman names it `Label` for a volume.
fn label(object: &mut Map<String, Value>, kind: Kind, libpod: bool, made: &Made) {
    let keys: Vec<String> = object.keys().filter(|k| k.eq_ignore_ascii_case("labels") || k.as_str() == "Label").cloned().collect();
    let mut labels = Map::new();
    for key in &keys {
        if let Some(map) = object[key].as_object() {
            labels.extend(map.clone());
        }
    }
    labels.insert(OWNER.into(), Value::String(made.owner.into()));
    labels.insert(ROOM.into(), Value::String(made.room.clone()));
    let keys = if keys.is_empty() {
        vec![match (libpod, kind) {
            (false, _) => "Labels".to_string(),
            (true, Kind::Volume) => "Label".to_string(),
            (true, _) => "labels".to_string(),
        }]
    } else {
        keys
    };
    for key in keys {
        object.insert(key, Value::Object(labels.clone()));
    }
}

fn is_service(source: &str, service: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    Path::new(source) == service || canonical(Path::new(source)).is_some_and(|s| Some(s) == canonical(service))
}

/// A bind mount of the socket of the service becomes one of the socket of the room: Docker `Binds`
/// and `Mounts` of `HostConfig`, and the `mounts` of Podman.
fn socket_mounts(object: &mut Map<String, Value>, made: &Made) {
    let own = made.own.display().to_string();
    for host_config in fields(object, "HostConfig").filter_map(Value::as_object_mut) {
        for bind in fields(host_config, "Binds").filter_map(Value::as_array_mut).flatten() {
            let Some((source, rest)) = bind.as_str().and_then(|b| b.split_once(':')) else { continue };
            if is_service(source, made.service) {
                *bind = Value::String(format!("{own}:{rest}"));
            }
        }
        for mount in fields(host_config, "Mounts").filter_map(Value::as_array_mut).flatten().filter_map(Value::as_object_mut) {
            if scalar(mount, "Source").is_some_and(|s| is_service(&s, made.service)) {
                put(mount, "Source", Value::String(own.clone()));
            }
        }
    }
    for mount in fields(object, "mounts").filter_map(Value::as_array_mut).flatten().filter_map(Value::as_object_mut) {
        if scalar(mount, "source").is_some_and(|s| is_service(&s, made.service)) {
            put(mount, "source", Value::String(own.clone()));
        }
    }
}

/// The ports of a container of the Docker API: `HostConfig.PortBindings`, keyed by "PORT/tcp".
fn docker_ports(object: &mut Map<String, Value>, fixed: &mut Vec<Fixed>) {
    for host_config in fields(object, "HostConfig").filter_map(Value::as_object_mut) {
        for bindings in fields(host_config, "PortBindings").filter_map(Value::as_object_mut) {
            for (key, list) in bindings.iter_mut() {
                let (port, protocol) = key.split_once('/').unwrap_or((key, "tcp"));
                let Ok(container) = port.parse::<u16>() else { continue };
                if !protocol.eq_ignore_ascii_case("tcp") {
                    continue;
                }
                for binding in list.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
                    if let Some(port) = scalar(binding, "HostPort").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0) {
                        fixed.push(Fixed { port, container });
                    }
                    put(binding, "HostPort", Value::String(String::new()));
                    put(binding, "HostIp", Value::String("127.0.0.1".into()));
                }
            }
        }
    }
}

/// The ports of a container or a pod of the Podman API: `portmappings`. A range of fixed ports
/// becomes one mapping for each port, as only a single port can be free and random.
fn libpod_ports(object: &mut Map<String, Value>, fixed: &mut Vec<Fixed>) {
    for mappings in fields(object, "portmappings").filter_map(Value::as_array_mut) {
        let mut moved = Vec::new();
        for mapping in mappings.drain(..) {
            let Value::Object(mut mapping) = mapping else {
                moved.push(mapping);
                continue;
            };
            // The podman program sends an empty protocol for TCP.
            let protocol = scalar(&mapping, "protocol").filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "tcp".into());
            let number = |name| scalar(&mapping, name).and_then(|n| n.parse::<u16>().ok());
            let (Some(container), true) = (number("container_port"), protocol.split(',').all(|p| p.trim().eq_ignore_ascii_case("tcp"))) else {
                moved.push(Value::Object(mapping));
                continue;
            };
            let (host, range) = (number("host_port").unwrap_or(0), number("range").unwrap_or(1).max(1));
            put(&mut mapping, "host_ip", Value::String("127.0.0.1".into()));
            if host == 0 {
                // A port of 0 is free already: the service picks it.
                moved.push(Value::Object(mapping));
                continue;
            }
            put(&mut mapping, "host_port", Value::from(0));
            put(&mut mapping, "range", Value::from(1));
            for i in 0..range {
                let (Some(port), Some(inner)) = (host.checked_add(i), container.checked_add(i)) else { break };
                fixed.push(Fixed { port, container: inner });
                let mut one = mapping.clone();
                put(&mut one, "container_port", Value::from(inner));
                moved.push(Value::Object(one));
            }
        }
        *mappings = moved;
    }
}

pub fn owner_in(answer: &Value, place: &[&str]) -> Option<String> {
    place.iter().try_fold(answer, |v, key| v.get(key))?.get(OWNER)?.as_str().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn calls_that_change_a_thing_need_its_owner_and_the_rest_passes() {
        let owned = |kind, id: &str| Route::Owned { kind, id: id.into() };
        assert_eq!(route("DELETE", "/v1.41/containers/abc?force=1"), owned(Kind::Container, "abc"));
        assert_eq!(route("POST", "/v5.0.0/libpod/containers/db/stop"), owned(Kind::Container, "db"));
        assert_eq!(route("POST", "/containers/abc/exec"), owned(Kind::Container, "abc"));
        assert_eq!(route("POST", "/libpod/pods/p1/kill"), owned(Kind::Pod, "p1"));
        assert_eq!(route("DELETE", "/v1.41/volumes/data"), owned(Kind::Volume, "data"));
        assert_eq!(route("POST", "/networks/net/connect"), owned(Kind::Network, "net"));
        assert_eq!(route("POST", "/v1.41/containers/create?name=x"), Route::Create { kind: Kind::Container, libpod: false });
        assert_eq!(route("POST", "/v5.0.0/libpod/volumes/create"), Route::Create { kind: Kind::Volume, libpod: true });
        let start = |kind, id: &str| Route::Start { kind, id: id.into() };
        assert_eq!(route("POST", "/v1.41/containers/abc/start"), start(Kind::Container, "abc"));
        assert_eq!(route("POST", "/v5.0.0/libpod/containers/db/start"), start(Kind::Container, "db"));
        assert_eq!(route("POST", "/containers/abc/restart?t=10"), start(Kind::Container, "abc"));
        assert_eq!(route("POST", "/v5.0.0/libpod/pods/p1/start"), start(Kind::Pod, "p1"));
        assert_eq!(route("POST", "/libpod/pods/p1/restart"), start(Kind::Pod, "p1"));
        assert_eq!(route("POST", "/volumes/data/start"), owned(Kind::Volume, "data"), "only containers and pods start");
        assert_eq!(route("GET", "/containers/abc/start"), Route::Pass);
        // A prune of containers, volumes or networks takes a filter, so it removes only those of the
        // owner. A prune of pods or of all takes none.
        assert_eq!(route("POST", "/v1.41/containers/prune?filters=x"), Route::Prune(Kind::Container));
        assert_eq!(route("POST", "/v5.0.0/libpod/volumes/prune"), Route::Prune(Kind::Volume));
        assert_eq!(route("POST", "/networks/prune"), Route::Prune(Kind::Network));
        let refused_calls = [
            ("POST", "/libpod/system/prune"),
            ("POST", "/system/prune"),
            ("POST", "/libpod/pods/prune"),
            ("DELETE", "/libpod/play/kube"),
            ("POST", "/v1.41/images/prune?filters=x"),
            ("POST", "/v1.41/images/prune?filters=%7B%22dangling%22%3A%5B%22false%22%5D%7D"),
            ("POST", "/v1.41/images/prune?filters=%7B%22label%22%3A%5B%5D%7D"),
            ("POST", "/v5.0.0/libpod/images/prune"),
            ("POST", "/build/prune"),
            ("POST", "/v1.41/build/prune?filters=%7B%22label%22%3A%5B%22a%3Db%22%5D%7D"),
        ];
        for refused in refused_calls {
            assert!(matches!(route(refused.0, refused.1), Route::Refuse(_)), "{refused:?}");
        }
        // A prune of the images of one label passes, in both forms of the filters: the cleanup of a
        // test library removes its own images this way.
        for labels in ["%7B%22label%22%3A%5B%22org.example.session%3Dabc%22%5D%7D", "%7B%22label%22%3A%7B%22org.example.session%3Dabc%22%3Atrue%7D%7D"] {
            assert_eq!(route("POST", &format!("/v1.41/images/prune?filters={labels}")), Route::Pass, "{labels}");
            assert_eq!(route("POST", &format!("/v5.0.0/libpod/images/prune?filters={labels}")), Route::Pass, "{labels}");
        }
        for passed in [
            ("GET", "/v1.41/containers/json?all=1"),
            ("GET", "/containers/abc/logs?follow=1"),
            ("GET", "/libpod/containers/abc/json"),
            ("POST", "/v1.41/images/create?fromImage=postgres"),
            ("DELETE", "/images/postgres:18"),
            ("POST", "/exec/e1/start"),
            ("GET", "/_ping"),
            // The archive of an image, which a worker uses to measure the image.
            ("GET", "/v1.41/images/x/get"),
            ("GET", "/v5.0.0/libpod/images/export?references=x"),
        ] {
            assert_eq!(route(passed.0, passed.1), Route::Pass, "{passed:?}");
        }
    }

    #[test]
    fn a_prune_removes_only_what_the_owner_made_and_keeps_the_filters_of_the_caller() {
        let filters = |target: &str| -> Value {
            let query = target.split_once('?').unwrap().1;
            let (_, value) = url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "filters").unwrap();
            serde_json::from_str(&value).unwrap()
        };
        let owned = owned_prune("/v1.41/containers/prune", "room-a").unwrap();
        assert!(owned.starts_with("/v1.41/containers/prune?"), "{owned}");
        assert_eq!(filters(&owned), json!({"label": ["scratchcrew.owner=room-a"]}));
        let session = format!("/networks/prune?filters={}", url::form_urlencoded::byte_serialize(br#"{"label":["org.testcontainers.sessionId=s1"]}"#).collect::<String>());
        assert_eq!(filters(&owned_prune(&session, "room-a").unwrap()), json!({"label": ["org.testcontainers.sessionId=s1", "scratchcrew.owner=room-a"]}));
        let old = format!("/v1.41/volumes/prune?filters={}&x=1", url::form_urlencoded::byte_serialize(br#"{"label":{"a=b":true,"c":false},"until":["10m"]}"#).collect::<String>());
        let owned = owned_prune(&old, "room-a").unwrap();
        assert_eq!(filters(&owned), json!({"label": ["a=b", "scratchcrew.owner=room-a"], "until": ["10m"]}));
        assert!(owned.ends_with("&x=1") || owned.contains("x=1&"), "{owned}");
        // Filters that cannot be read refuse the prune, as it could remove more than the owner's.
        for wrong in ["/containers/prune?filters=nojson", "/containers/prune?filters=%5B%5D", "/containers/prune?filters=%7B%22label%22%3A5%7D"] {
            assert!(owned_prune(wrong, "room-a").is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_room_with_its_own_network_makes_no_container_on_the_network_of_the_host() {
        let (service, own) = (Path::new("/run/s.sock"), Path::new("/rooms/r/c.sock"));
        let ours = made(service, own, true);
        let asks = [
            (Kind::Container, false, json!({"Image": "x", "HostConfig": {"NetworkMode": "host"}})),
            (Kind::Container, false, json!({"Image": "x", "hostconfig": {"networkmode": "HOST"}})),
            (Kind::Container, true, json!({"image": "x", "netns": {"nsmode": "host"}})),
            (Kind::Pod, true, json!({"name": "p", "netns": {"nsmode": "host"}})),
        ];
        for (kind, libpod, given) in &asks {
            let refused = prepared(*kind, *libpod, given.to_string().as_bytes(), &ours).unwrap_err();
            assert!(refused.starts_with("a container with the network of the host") && refused.contains("docker network create"), "{refused}");
            // Without a network of its own, the commands of the room are on the host too.
            assert!(prepared(*kind, *libpod, given.to_string().as_bytes(), &made(service, own, false)).is_ok(), "{given}");
        }
        for fine in [
            json!({"Image": "x", "HostConfig": {"NetworkMode": "bridge"}}),
            json!({"Image": "x", "HostConfig": {"NetworkMode": "my-net"}}),
            json!({"image": "x", "netns": {"nsmode": "bridge"}}),
            json!({"Image": "host"}),
        ] {
            assert!(prepared(Kind::Container, false, fine.to_string().as_bytes(), &ours).is_ok(), "{fine}");
        }
        assert!(prepared(Kind::Container, false, b"[1]", &ours).unwrap_err().starts_with("cannot add the owner to the container: the body is no JSON object"));
    }

    fn made<'a>(service: &'a Path, own: &'a Path, own_network: bool) -> Made<'a> {
        Made { owner: "coder-1", room: "work.ab12".into(), service, own, own_network }
    }

    fn body(kind: Kind, libpod: bool, given: Value, made: &Made) -> (Value, Vec<Fixed>) {
        let (bytes, fixed) = prepared(kind, libpod, given.to_string().as_bytes(), made).unwrap();
        (serde_json::from_slice(&bytes).unwrap(), fixed)
    }

    #[test]
    fn a_new_thing_gets_the_labels_of_its_owner_and_room_and_keeps_the_others() {
        let (service, own) = (Path::new("/run/user/1/podman/podman.sock"), Path::new("/rooms/r/c.sock"));
        let made = made(service, own, true);
        let labels = |kind, libpod, given: Value, key: &str| body(kind, libpod, given, &made).0[key].clone();
        let mine = json!({OWNER: "coder-1", ROOM: "work.ab12"});
        let docker = labels(Kind::Container, false, json!({"Image": "postgres", "Labels": {"org.testcontainers": "true"}}), "Labels");
        assert_eq!(docker, json!({"org.testcontainers": "true", OWNER: "coder-1", ROOM: "work.ab12"}));
        assert_eq!(labels(Kind::Container, false, json!({"Image": "x"}), "Labels"), mine);
        assert_eq!(labels(Kind::Container, true, json!({"image": "x"}), "labels"), mine);
        assert_eq!(labels(Kind::Volume, true, json!({"Name": "v"}), "Label"), mine, "a volume of Podman names it Label");
        // Both spellings mean one field to the service, so each gets all labels.
        let both = body(Kind::Container, true, json!({"Labels": {"a": "1"}, "labels": {"b": "2"}}), &made).0;
        assert_eq!(both["Labels"], both["labels"]);
        assert_eq!(both["labels"], json!({"a": "1", "b": "2", OWNER: "coder-1", ROOM: "work.ab12"}));
        assert_eq!(body(Kind::Network, false, json!({}), &made).0, json!({"Labels": mine}));
        let empty: Value = serde_json::from_slice(&prepared(Kind::Network, false, b"", &made).unwrap().0).unwrap();
        assert_eq!(empty, json!({"Labels": mine}), "an empty body");
        assert!(prepared(Kind::Container, false, b"[1]", &made).is_err());
        let answer = json!({"Config": {"Labels": {OWNER: "coder-1"}}});
        assert_eq!(owner_in(&answer, &["Config", "Labels"]).as_deref(), Some("coder-1"));
        assert_eq!(owner_in(&json!({"Config": {"Labels": null}}), &["Config", "Labels"]), None);
    }

    #[test]
    fn a_fixed_port_moves_to_a_free_port_on_the_loopback_and_the_room_serves_it() {
        let (service, own) = (Path::new("/s.sock"), Path::new("/c.sock"));
        let ours = made(service, own, true);
        let given = json!({"Image": "jellyfin", "HostConfig": {"PortBindings": {
            "8096/tcp": [{"HostIp": "0.0.0.0", "HostPort": "8096"}], "5432": [{"HostPort": "15432"}],
            "9000/tcp": [{"HostIp": "", "HostPort": ""}], "1900/udp": [{"HostPort": "1900"}]}}});
        let (out, fixed) = body(Kind::Container, false, given.clone(), &ours);
        assert_eq!(fixed, [Fixed { port: 15432, container: 5432 }, Fixed { port: 8096, container: 8096 }]);
        let bindings = &out["HostConfig"]["PortBindings"];
        for key in ["8096/tcp", "5432", "9000/tcp"] {
            assert_eq!(bindings[key], json!([{"HostIp": "127.0.0.1", "HostPort": ""}]), "{key}");
        }
        assert_eq!(bindings["1900/udp"], json!([{"HostPort": "1900"}]), "UDP stays as it is");
        let given = json!({"image": "x", "portmappings": [{"container_port": 80, "host_port": 8080, "range": 2, "protocol": "tcp"},
            {"container_port": 53, "host_port": 53, "protocol": "udp"}, {"container_port": 9000, "host_port": 0}]});
        let (out, fixed) = body(Kind::Container, true, given, &ours);
        assert_eq!(fixed, [Fixed { port: 8080, container: 80 }, Fixed { port: 8081, container: 81 }]);
        assert_eq!(
            out["portmappings"],
            json!([
            {"container_port": 80, "host_port": 0, "host_ip": "127.0.0.1", "range": 1, "protocol": "tcp"},
            {"container_port": 81, "host_port": 0, "host_ip": "127.0.0.1", "range": 1, "protocol": "tcp"},
            {"container_port": 53, "host_port": 53, "protocol": "udp"},
            {"container_port": 9000, "host_port": 0, "host_ip": "127.0.0.1"}])
        );
        let pod = body(Kind::Pod, true, json!({"name": "p", "portmappings": [{"container_port": 8096, "host_port": 8096}]}), &ours);
        assert_eq!(pod.1, [Fixed { port: 8096, container: 8096 }]);
        // The podman program sends an empty protocol for TCP, as podman 6 does for `-p 18096:80`.
        let cli = json!({"image": "x", "portmappings": [{"host_ip": "", "container_port": 80, "host_port": 18096, "range": 1, "protocol": ""}]});
        let (out, fixed) = body(Kind::Container, true, cli, &ours);
        assert_eq!(fixed, [Fixed { port: 18096, container: 80 }]);
        assert_eq!(out["portmappings"][0]["host_port"], 0);
        // On the network of the computer, a fixed port stays: the worker reaches it there.
        let host = made(service, own, false);
        let (out, fixed) = body(Kind::Container, false, given_docker_fixed(), &host);
        assert!(fixed.is_empty());
        assert_eq!(out["HostConfig"]["PortBindings"]["8096/tcp"], json!([{"HostPort": "8096"}]));
    }

    fn given_docker_fixed() -> Value {
        json!({"Image": "x", "HostConfig": {"PortBindings": {"8096/tcp": [{"HostPort": "8096"}]}}})
    }

    #[test]
    fn a_mount_of_the_service_socket_becomes_the_socket_of_the_room() {
        let (service, own) = (Path::new("/run/user/1/podman/podman.sock"), Path::new("/rooms/r/c.sock"));
        let made = made(service, own, true);
        let given = json!({"Image": "testcontainers/ryuk", "HostConfig": {
            "Binds": ["/run/user/1/podman/podman.sock:/var/run/docker.sock:rw", "/data:/data"],
            "Mounts": [{"Type": "bind", "Source": "/run/user/1/podman/podman.sock", "Target": "/docker.sock"}]}});
        let out = body(Kind::Container, false, given, &made).0;
        assert_eq!(out["HostConfig"]["Binds"], json!(["/rooms/r/c.sock:/var/run/docker.sock:rw", "/data:/data"]));
        assert_eq!(out["HostConfig"]["Mounts"][0]["Source"], "/rooms/r/c.sock");
        let podman = body(
            Kind::Container,
            true,
            json!({"mounts": [{"source": "/run/user/1/podman/podman.sock", "destination": "/s", "type": "bind"},
            {"source": "/home", "destination": "/h", "type": "bind"}]}),
            &made,
        )
        .0;
        assert_eq!(podman["mounts"][0]["source"], "/rooms/r/c.sock");
        assert_eq!(podman["mounts"][1]["source"], "/home", "other mounts stay");
    }
}
