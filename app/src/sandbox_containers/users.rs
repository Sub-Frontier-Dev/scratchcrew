//! The users of a container that a worker makes on a Podman service without root. There the root
//! user of a container is the user of the service, and each other user of the container is one of
//! the extra ids of that user. So the user of an image cannot write a folder that the worker
//! mounts, and the worker cannot remove what that user wrote. A Docker service maps each user to
//! itself, and tests that mount a folder count on it. This module owns the rule that gives the same
//! result: the user of the service keeps its id in the container, and the container still starts as
//! the user of its image. The server in mod.rs asks the service for that user.

use serde_json::{Map, Value, json};

use super::policy::{fields, put};

/// The user namespace of Podman in which the user of the service has its own id.
const KEEP: &str = "keep-id";

/// The start user of an image that names none. Podman would start it as the user of the service.
const ROOT: &str = "0:0";

/// What the body of a call that makes a container says about its users.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// It names a user namespace, a mapping or a pod, or no image. Its choice stays.
    Leave,
    /// It names a start user and no user namespace.
    User,
    /// It names neither, so the container starts as the user of this image.
    Neither { image: String },
}

fn texts<'a>(object: &'a Map<String, Value>, name: &'a str) -> impl Iterator<Item = &'a str> {
    object.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).filter_map(|(_, v)| v.as_str()).filter(|text| !text.is_empty())
}

fn objects<'a>(object: &'a Map<String, Value>, name: &'a str) -> impl Iterator<Item = &'a Map<String, Value>> {
    object.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).filter_map(|(_, v)| v.as_object())
}

/// True if the mapping of a Podman body is a choice. The command line of Podman sends the fields of
/// a mapping with each call, empty when the user gave none.
fn chosen_mapping(mapping: &Map<String, Value>) -> bool {
    let listed = |name| mapping.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && v.as_array().is_some_and(|ids| !ids.is_empty()));
    listed("UIDMap") || listed("GIDMap") || mapping.iter().any(|(k, v)| k.eq_ignore_ascii_case("AutoUserNs") && v.as_bool() == Some(true))
}

/// Reads `object`, the body of the Docker API or of the Podman API (`libpod`).
pub fn asked(libpod: bool, object: &Map<String, Value>) -> Asked {
    let namespace = if libpod {
        let mapped = objects(object, "idmappings").any(chosen_mapping);
        mapped || texts(object, "pod").next().is_some() || objects(object, "userns").any(|userns| texts(userns, "nsmode").next().is_some())
    } else {
        objects(object, "HostConfig").any(|config| texts(config, "UsernsMode").next().is_some())
    };
    let Some(image) = texts(object, "Image").next() else { return Asked::Leave };
    match (namespace, texts(object, "User").next()) {
        (true, _) => Asked::Leave,
        (false, Some(_)) => Asked::User,
        (false, None) => Asked::Neither { image: image.into() },
    }
}

/// The start user that the answer of the service to an inspect of an image names, or root.
pub fn start_user(image: &Value) -> String {
    let named = image.get("Config").and_then(|config| config.get("User")).and_then(Value::as_str).filter(|user| !user.is_empty());
    named.unwrap_or(ROOT).into()
}

/// Gives the body the user namespace in which the user of the service keeps its id, and the start
/// user `start` if the body names none.
pub fn keep(libpod: bool, object: &mut Map<String, Value>, start: Option<&str>) {
    if libpod {
        put(object, "userns", json!({"nsmode": KEEP}));
    } else {
        let mut configs = fields(object, "HostConfig").filter_map(Value::as_object_mut).peekable();
        if configs.peek().is_none() {
            drop(configs);
            put(object, "HostConfig", json!({"UsernsMode": KEEP}));
        } else {
            configs.for_each(|config| put(config, "UsernsMode", Value::String(KEEP.into())));
        }
    }
    if let Some(start) = start {
        put(object, if libpod { "user" } else { "User" }, Value::String(start.into()));
    }
}

/// True if the service says that it runs without root: the answer of Podman to `/libpod/info`.
pub fn without_root(info: &Value) -> bool {
    info.get("host").and_then(|host| host.get("security")).and_then(|security| security.get("rootless")).and_then(Value::as_bool).unwrap_or(false)
}

/// True if `image` can stand in the path of a call as it is.
pub fn plain_name(image: &str) -> bool {
    !image.is_empty() && !image.contains("..") && image.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_body_keeps_its_own_choice_of_users() {
        let neither = Asked::Neither { image: "sonarr".into() };
        assert_eq!(asked(false, &object(json!({"Image": "sonarr", "Env": ["PUID=1000"]}))), neither);
        assert_eq!(asked(false, &object(json!({"Image": "sonarr", "User": "", "HostConfig": {"UsernsMode": ""}}))), neither);
        assert_eq!(asked(false, &object(json!({"Image": "sonarr", "User": "999"}))), Asked::User);
        assert_eq!(asked(false, &object(json!({"Image": "sonarr", "HostConfig": {"UsernsMode": "host"}}))), Asked::Leave);
        assert_eq!(asked(false, &object(json!({"image": "sonarr", "hostconfig": {"usernsmode": "auto"}}))), Asked::Leave, "Go reads keys without regard to case");
        assert_eq!(asked(false, &object(json!({"Cmd": ["true"]}))), Asked::Leave, "no image to ask for");
        assert_eq!(asked(true, &object(json!({"image": "sonarr"}))), neither);
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "userns": {"nsmode": ""}, "idmappings": null}))), neither);
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "user": "abc"}))), Asked::User);
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "userns": {"nsmode": "auto"}}))), Asked::Leave);
        let of_command_line = json!({"image": "sonarr", "userns": {}, "idmappings": {"HostUIDMapping": true, "UIDMap": null, "GIDMap": null, "AutoUserNs": false}});
        assert_eq!(asked(true, &object(of_command_line)), neither, "the command line sends an empty mapping");
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "idmappings": {"UIDMap": [{"container_id": 0, "host_id": 1, "size": 1}]}}))), Asked::Leave);
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "idmappings": {"AutoUserNs": true}}))), Asked::Leave);
        assert_eq!(asked(true, &object(json!({"image": "sonarr", "pod": "p1"}))), Asked::Leave, "the pod has the namespace");
    }

    #[test]
    fn a_container_keeps_the_user_of_the_service_and_starts_as_the_user_of_its_image() {
        let mut docker = object(json!({"Image": "sonarr"}));
        keep(false, &mut docker, Some("0:0"));
        assert_eq!(Value::Object(docker), json!({"Image": "sonarr", "User": "0:0", "HostConfig": {"UsernsMode": "keep-id"}}));
        let mut with_user = object(json!({"Image": "db", "User": "999", "HostConfig": {"Binds": ["/a:/b"], "UsernsMode": ""}}));
        keep(false, &mut with_user, None);
        assert_eq!(Value::Object(with_user), json!({"Image": "db", "User": "999", "HostConfig": {"Binds": ["/a:/b"], "UsernsMode": "keep-id"}}));
        let mut podman = object(json!({"image": "sonarr", "userns": {"nsmode": ""}}));
        keep(true, &mut podman, Some("postgres"));
        assert_eq!(Value::Object(podman), json!({"image": "sonarr", "user": "postgres", "userns": {"nsmode": "keep-id"}}));
    }

    #[test]
    fn the_answers_of_the_service_are_read_with_a_safe_default() {
        assert_eq!(start_user(&json!({"Config": {"User": "postgres"}})), "postgres");
        assert_eq!(start_user(&json!({"Config": {"User": ""}})), "0:0");
        assert_eq!(start_user(&json!({"Config": {}})), "0:0");
        assert!(without_root(&json!({"host": {"security": {"rootless": true}}})));
        assert!(!without_root(&json!({"host": {"security": {"rootless": false}}})));
        assert!(!without_root(&json!({"message": "page not found"})), "a Docker service has no such page");
        assert!(plain_name("lscr.io/linuxserver/sonarr:4.0.20@sha256:ab12"));
        for odd in ["", "a/../b", "x?all=1", "x y", "x#y", "x%2f"] {
            assert!(!plain_name(odd), "{odd}");
        }
    }
}
