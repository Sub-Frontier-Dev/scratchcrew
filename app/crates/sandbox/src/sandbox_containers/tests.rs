use super::*;
use scratchcrew_testing::Folder;
use std::sync::{Arc, Mutex};

/// A container service. The containers c1 and c2 and the volume v1 have the labels `rooms`.
async fn service(listener: UnixListener, calls: Arc<Mutex<Vec<String>>>, rooms: [String; 3]) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else { return };
        let (calls, [c1, c2, v1]) = (calls.clone(), rooms.clone());
        tokio::spawn(async move {
            let Ok(Some((head, rest))) = read_head(&mut stream).await else { return };
            let head = Head::parse(&head).unwrap();
            let body = read_body(&mut stream, &head, rest).await.unwrap();
            calls.lock().unwrap().push(format!("{} {} {}", head.method, head.target, String::from_utf8_lossy(&body)));
            let containers = serde_json::json!([{"Id": "c1", "Labels": {"scratchcrew.room": c1}}, {"Id": "c2", "Labels": {"scratchcrew.room": c2}}]).to_string();
            let volumes = serde_json::json!({"Volumes": [{"Name": "v1", "Labels": {"scratchcrew.room": v1}}]}).to_string();
            let (status, answer) = match head.target.as_str() {
                "/containers/mine/json" => ("200 OK", r#"{"Config":{"Labels":{"scratchcrew.owner":"room-a"}}}"#),
                "/containers/theirs/json" => ("200 OK", r#"{"Config":{"Labels":{"scratchcrew.owner":"room-b"}}}"#),
                "/containers/old/json" => ("200 OK", r#"{"Config":{"Labels":null}}"#),
                "/containers/gone/json" => ("404 Not Found", r#"{"message":"no such container"}"#),
                "/images/sonarr:4/json" => ("200 OK", r#"{"Config":{"User":""}}"#),
                "/images/db/json" => ("200 OK", r#"{"Config":{"User":"postgres"}}"#),
                "/images/unknown/json" => ("404 Not Found", r#"{"message":"no such image"}"#),
                "/v4.0.0/libpod/pods/kept/json" => ("200 OK", r#"{"Labels":{"scratchcrew.keep-user":"1"}}"#),
                "/v4.0.0/libpod/pods/plain/json" => ("200 OK", r#"{"Labels":{}}"#),
                t if t.starts_with("/containers/json?all=1&filters=") => ("200 OK", containers.as_str()),
                t if t.starts_with("/volumes?filters=") => ("200 OK", volumes.as_str()),
                t if t.starts_with("/v4.0.0/libpod/pods/json") => ("404 Not Found", r#"{"message":"no pods here"}"#),
                t if t.starts_with("/networks?filters=") => ("200 OK", "[]"),
                _ => ("200 OK", r#"{"done":true}"#),
            };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            #[expect(clippy::let_underscore_must_use, reason = "a client that closed the connection first is no error")]
            let _ = stream.write_all(reply.as_bytes()).await;
        });
    }
}

#[test]
fn the_service_is_the_named_socket_or_the_one_that_a_client_takes_by_itself() {
    let runtime = Path::new("/run/user/7");
    let there = |sockets: &'static [&'static str]| move |path: &Path| sockets.iter().any(|socket| Path::new(socket) == path);
    let all: &[&str] = &["/run/docker.sock", "/var/run/docker.sock", "/run/user/7/docker.sock", "/run/user/7/podman/podman.sock", "/run/podman/podman.sock", "/x/named.sock"];
    /// The case, the value of DOCKER_HOST, the sockets that are there, and the expected socket.
    type Case = (&'static str, Option<&'static str>, &'static [&'static str], Option<&'static str>);
    let cases: [Case; 12] = [
        ("the named socket", Some("unix:///x/named.sock"), all, Some("/x/named.sock")),
        ("a named socket that is not there", Some("unix:///x/gone.sock"), all, None),
        ("a named socket without a full path", Some("unix://x/named.sock"), all, None),
        ("a service on another computer", Some("tcp://10.0.0.5:2375"), all, None),
        ("a service over ssh", Some("ssh://user@host"), all, None),
        ("an empty variable counts as none", Some(""), all, Some("/run/docker.sock")),
        ("no variable: Docker first", None, all, Some("/run/docker.sock")),
        ("no variable: the other usual place of Docker", None, &["/var/run/docker.sock", "/run/podman/podman.sock"], Some("/var/run/docker.sock")),
        ("no variable: Docker of the user", None, &["/run/user/7/docker.sock", "/run/user/7/podman/podman.sock"], Some("/run/user/7/docker.sock")),
        ("no variable: Podman of the user before that of the system", None, &["/run/user/7/podman/podman.sock", "/run/podman/podman.sock"], Some("/run/user/7/podman/podman.sock")),
        ("no variable: Podman of the system", None, &["/run/podman/podman.sock"], Some("/run/podman/podman.sock")),
        ("no socket at all", None, &[], None),
    ];
    for (name, docker_host, sockets, expected) in cases {
        assert_eq!(super::service(docker_host, Some(runtime), there(sockets)), expected.map(PathBuf::from), "{name}");
    }
    assert_eq!(super::service(None, None, there(&["/run/user/7/podman/podman.sock"])), None, "without a runtime folder, no socket of the user");
    // A socket counts if this user may connect to it, also while no service answers there.
    let folder = Folder::new("scratchcrew-sockets");
    let (open, closed, file) = (folder.join("open.sock"), folder.join("closed.sock"), folder.file("plain", ""));
    for socket in [&open, &closed] {
        drop(std::os::unix::net::UnixListener::bind(socket).unwrap());
    }
    std::fs::set_permissions(&closed, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    assert!(may_connect(&open) && !may_connect(&file) && !may_connect(&folder.join("none.sock")));
    // The service has its real place, also where the variable names a link. A link to nothing is no service.
    let (link, dangling) = (folder.join("link.sock"), folder.join("dangling.sock"));
    std::os::unix::fs::symlink(&open, &link).unwrap();
    std::os::unix::fs::symlink(folder.join("none.sock"), &dangling).unwrap();
    let named = |socket: &Path| real_service(Some(&format!("unix://{}", socket.display())), None);
    let real = open.canonicalize().unwrap();
    assert_eq!((named(&open), named(&link), named(&dangling)), (Some(real.clone()), Some(real), None));
    // A test that runs as root may write each file. Its own folder shows who it is.
    let root = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&*folder).unwrap()) == 0;
    assert!(root || !may_connect(&closed), "a socket without the right to write");
    assert!(is_podman(Path::new("/run/user/7/podman/podman.sock")) && !is_podman(Path::new("/run/docker.sock")) && !is_podman(Path::new("/x/not-podman.sock.d")));
}

/// A service that gives the same answer to each call.
async fn answering(listener: UnixListener, status: &'static str, answer: &'static str) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else { return };
        tokio::spawn(async move {
            let Ok(Some(_)) = read_head(&mut stream).await else { return };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            #[expect(clippy::let_underscore_must_use, reason = "a client that closed the connection first is no error")]
            let _ = stream.write_all(reply.as_bytes()).await;
        });
    }
}

#[tokio::test]
async fn containers_keep_the_user_with_the_setting_on_a_podman_without_root() {
    let base = Folder::new("scratchcrew-keeps-user");
    let (rootless, with_root) = (r#"{"host":{"security":{"rootless":true}}}"#, r#"{"host":{"security":{"rootless":false}}}"#);
    let cases = [
        ("a Podman without root", "200 OK", rootless, true, true),
        ("the setting is off", "200 OK", rootless, false, false),
        ("a Podman with root", "200 OK", with_root, true, false),
        ("a service without the call, as Docker", "404 Not Found", r#"{"message":"page not found"}"#, true, false),
        ("an answer that is no JSON", "200 OK", "ok", true, false),
    ];
    for (number, (name, status, answer, wanted, expected)) in cases.into_iter().enumerate() {
        let socket = base.join(format!("{number}.sock"));
        let serving = tokio::spawn(answering(UnixListener::bind(&socket).unwrap(), status, answer));
        assert_eq!(keeps_user(wanted, &socket).await, expected, "{name}");
        serving.abort();
    }
    assert!(!keeps_user(true, &base.join("none.sock")).await, "a socket that nobody serves");
}

async fn call(socket: &Path, request: &str) -> String {
    let mut stream = UnixStream::connect(socket).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

#[tokio::test]
async fn a_worker_changes_only_its_own_containers_and_labels_the_new_ones() {
    // The service lies outside the room, as the room ends before its cleanup.
    let base = Folder::new("scratchcrew-containers");
    let dir = base.join("room-a.1");
    std::fs::create_dir_all(&dir).unwrap();
    let (upstream, own) = (base.join("service.sock"), dir.join("c.sock"));
    let calls = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(service(UnixListener::bind(&upstream).unwrap(), calls.clone(), [clean::label(&dir), clean::label(&base.join("room-b.2")), clean::label(&base.join("room-b.2"))]));
    let ctx = Socket { upstream: upstream.clone(), owner: "room-a".into(), folder: dir.clone(), tmp: dir.join("tmp"), own: own.clone(), net: None, keep_user: false };
    let serving = tokio::spawn(serve(UnixListener::bind(&own).unwrap(), ctx));
    let record = calls.clone();

    let body = r#"{"Image":"postgres","Labels":{"org.testcontainers":"true"}}"#;
    let made = call(&own, &format!("POST /v1.41/containers/create HTTP/1.1\r\nHost: d\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{body}", body.len())).await;
    assert!(made.starts_with("HTTP/1.1 200") && made.contains("done"), "{made}");
    // A chunked body, as some clients send it, gets the label too.
    let chunked = format!("POST /v5.0.0/libpod/containers/create HTTP/1.1\r\nHost: d\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{{\"image\":\"x\"}}\r\n0\r\n\r\n", 13);
    assert!(call(&own, &chunked).await.starts_with("HTTP/1.1 200"));
    let theirs = call(&own, "DELETE /v1.41/containers/theirs?force=1 HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(theirs.starts_with("HTTP/1.1 403") && theirs.contains("belongs to another worker"), "{theirs}");
    let old = call(&own, "POST /containers/old/stop HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(old.starts_with("HTTP/1.1 403"), "a container without an owner is no worker's own: {old}");
    let prune = call(&own, "POST /v1.41/containers/prune HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(prune.starts_with("HTTP/1.1 200"), "a prune of the own containers passes: {prune}");
    let all = call(&own, "POST /libpod/system/prune HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(all.starts_with("HTTP/1.1 403") && all.contains("prune"), "{all}");
    // A start of an own container passes and its answer comes back whole. A start of the container
    // of another worker never reaches the service.
    let started = call(&own, "POST /v1.41/containers/mine/start HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(started.starts_with("HTTP/1.1 200") && started.contains("done"), "{started}");
    let theirs_started = call(&own, "POST /containers/theirs/start HTTP/1.1\r\nHost: d\r\n\r\n").await;
    assert!(theirs_started.starts_with("HTTP/1.1 403") && theirs_started.contains("belongs to another worker"), "{theirs_started}");
    for passed in ["DELETE /containers/mine", "POST /containers/gone/stop", "GET /containers/json?all=1", "GET /containers/theirs/logs"] {
        let answer = call(&own, &format!("{passed} HTTP/1.1\r\nHost: d\r\n\r\n")).await;
        assert!(answer.starts_with("HTTP/1.1 200") || answer.starts_with("HTTP/1.1 404"), "{passed}: {answer}");
    }
    let calls = calls.lock().unwrap().clone();
    assert!(
        calls[0].contains(r#""org.testcontainers":"true""#)
            && calls[0].contains(r#""scratchcrew.owner":"room-a""#)
            && calls[0].contains(&format!(r#""scratchcrew.room":{}"#, serde_json::json!(clean::label(&dir)))),
        "{calls:?}"
    );
    assert!(calls.iter().any(|c| c.starts_with("POST /v5.0.0/libpod/containers/create") && c.contains(r#""scratchcrew.owner":"room-a""#)), "{calls:?}");
    assert!(!calls.iter().any(|c| c.starts_with("DELETE /v1.41/containers/theirs") || c.starts_with("POST /containers/old/stop") || c.contains("system/prune")), "{calls:?}");
    assert!(calls.iter().any(|c| c.starts_with("POST /v1.41/containers/mine/start")) && !calls.iter().any(|c| c.starts_with("POST /containers/theirs/start")), "{calls:?}");
    let pruned: Vec<&String> = calls.iter().filter(|c| c.contains("/containers/prune")).collect();
    assert!(pruned.len() == 1 && pruned[0].starts_with("POST /v1.41/containers/prune?filters=") && pruned[0].contains("scratchcrew.owner%3Droom-a"), "{pruned:?}");
    for reached in ["DELETE /containers/mine", "POST /containers/gone/stop", "GET /containers/json?all=1", "GET /containers/theirs/logs"] {
        assert!(calls.iter().any(|c| c.starts_with(reached)), "{reached}: {calls:?}");
    }
    // The socket ends with its room, and removes what the room made, and nothing else.
    std::fs::remove_dir_all(&dir).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), serving).await.expect("the socket ends with its room").unwrap();
    let calls = record.lock().unwrap().clone();
    let own_label: String = url::form_urlencoded::byte_serialize(format!("scratchcrew.room={}", clean::label(&dir)).as_bytes()).collect();
    assert!(calls.iter().any(|c| c.starts_with("GET /containers/json?all=1&filters=") && c.contains(&own_label)), "{calls:?}");
    let killed = calls.iter().position(|c| c.starts_with("POST /containers/c1/kill"));
    let removed = calls.iter().position(|c| c.starts_with("DELETE /containers/c1?force=1&v=1"));
    assert!(killed.is_some() && killed < removed, "a container is killed, not stopped with grace, then removed: {calls:?}");
    assert!(!calls.iter().any(|c| c.starts_with("DELETE /containers/c2") || c.starts_with("DELETE /volumes/v1")), "the things of other rooms stay: {calls:?}");
}

#[tokio::test]
async fn a_new_room_removes_only_what_gone_rooms_of_its_own_folder_left() {
    let dir = Folder::new("scratchcrew-containers");
    let (rooms, others) = (dir.0.join("cache/rooms"), dir.0.join("other-cache/rooms"));
    for there in [&rooms, &others] {
        std::fs::create_dir_all(there.join("room-a.1")).unwrap();
    }
    std::fs::create_dir_all(others.join("room-b.2")).unwrap();
    let (gone, kept) = (clean::label(&rooms.join("room-c.3")), clean::label(&rooms.join("room-a.1")));
    let cases = [
        ("a room that is there", kept.clone(), false),
        ("a room that is gone", gone.clone(), true),
        ("a live room of another cache folder", clean::label(&others.join("room-b.2")), false),
        ("a gone room of another cache folder, which its own next room cleans", clean::label(&others.join("room-c.4")), false),
        ("a name without its folder", "room-c.3".to_string(), false),
        ("the folder of the rooms itself", rooms.display().to_string(), false),
        ("an empty label", String::new(), false),
    ];
    for (n, (case, label, removed)) in cases.into_iter().enumerate() {
        let upstream = dir.0.join(format!("{n}.sock"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(service(UnixListener::bind(&upstream).unwrap(), calls.clone(), [kept.clone(), label, gone.clone()]));
        // The volume v1 goes each time, and a service without pods is fine.
        assert_eq!(clean::gone_rooms(&upstream, &rooms).await.unwrap(), 1 + usize::from(removed), "{case}");
        let calls = calls.lock().unwrap().clone();
        let deleted: Vec<&str> = calls.iter().filter(|c| c.starts_with("DELETE")).map(|c| c.trim_end()).collect();
        let expected: &[&str] = if removed { &["DELETE /containers/c2?force=1&v=1", "DELETE /volumes/v1?force=1"] } else { &["DELETE /volumes/v1?force=1"] };
        assert_eq!(deleted, expected, "{case}");
    }
}

#[tokio::test]
async fn a_room_finds_the_gone_and_the_live_rooms_of_its_cache_folder_also_over_a_link() {
    use crate::room::Folders;
    let dir = Folder::new("scratchcrew-containers");
    let (cache, link) = (dir.0.join("cache"), dir.0.join("link"));
    std::fs::create_dir_all(&cache).unwrap();
    std::os::unix::fs::symlink(&cache, &link).unwrap();
    for (n, (first, second)) in [(&cache, &cache), (&link, &cache), (&cache, &link)].into_iter().enumerate() {
        let upstream = dir.0.join(format!("{n}.sock"));
        let room = |root: &Path| Room::for_containers(&Folders::new(root), Path::new("/w/coder")).unwrap();
        let socket = |room: &Room| Socket::of(room, upstream.clone(), None, false).unwrap();
        let (gone, live, new) = (room(first), room(first), room(second));
        let labels = [socket(&gone).made().room, socket(&live).made().room, String::new()];
        Room::remove(&Folders::new(first), &gone.tmp).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(service(UnixListener::bind(&upstream).unwrap(), calls.clone(), labels));
        let serving = tokio::spawn(serve_room(socket(&new)));
        // The volumes come last, so their list ends the look at the containers.
        let listed = async {
            while !calls.lock().unwrap().iter().any(|c| c.starts_with("GET /volumes?")) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), listed).await.expect("the new room looks for gone rooms");
        serving.abort();
        let calls = calls.lock().unwrap().clone();
        let deleted: Vec<&str> = calls.iter().filter(|c| c.starts_with("DELETE")).map(|c| c.trim_end()).collect();
        assert_eq!(deleted, ["DELETE /containers/c1?force=1&v=1"], "from {} and {}", first.display(), second.display());
    }
}

#[tokio::test]
async fn the_socket_of_a_room_serves_at_once_while_the_removal_of_gone_rooms_waits() {
    let base = Folder::new("scratchcrew-containers");
    let dir = base.join("rooms").join("room-a.1");
    std::fs::create_dir_all(&dir).unwrap();
    // A service that takes each call and never answers, as a slow removal of many things looks.
    let upstream = base.join("service.sock");
    let service = UnixListener::bind(&upstream).unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = service.accept().await {
            held.push(stream);
        }
    });
    let own = dir.join("c.sock");
    let ctx = Socket { upstream, owner: "room-a".into(), folder: dir.clone(), tmp: dir.join("tmp"), own: own.clone(), net: None, keep_user: false };
    let serving = tokio::spawn(serve_room(ctx));
    let mut seen = false;
    for _ in 0..20 {
        if own.exists() {
            seen = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    serving.abort();
    assert!(seen, "the socket was not there within a second");
}

#[tokio::test]
async fn a_container_on_podman_without_root_keeps_the_user_of_the_service() {
    let base = Folder::new("scratchcrew-containers");
    let dir = base.join("room-a.1");
    std::fs::create_dir_all(&dir).unwrap();
    let (upstream, own) = (base.join("service.sock"), dir.join("c.sock"));
    let calls = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(service(UnixListener::bind(&upstream).unwrap(), calls.clone(), [const { String::new() }; 3]));
    let ctx = Socket { upstream: upstream.clone(), owner: "room-a".into(), folder: dir.clone(), tmp: dir.join("tmp"), own: own.clone(), net: None, keep_user: true };
    let serving = tokio::spawn(serve(UnixListener::bind(&own).unwrap(), ctx));
    let create = |path: &str, body: &str| format!("POST {path} HTTP/1.1\r\nHost: d\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let sent = |body: &str| {
        let calls = calls.lock().unwrap();
        let line = calls.iter().rev().find(|call| call.contains("/containers/create") && call.contains(body)).cloned();
        serde_json::from_str::<Value>(line.unwrap_or_else(|| panic!("no call with {body} in {calls:?}")).split_once(" {").map(|(_, rest)| format!("{{{rest}")).unwrap().as_str())
            .unwrap()
    };
    // An image without a user starts as root, and the user of the service keeps its id.
    assert!(call(&own, &create("/v1.41/containers/create", r#"{"Image":"sonarr:4","Env":["PUID=1000"]}"#)).await.starts_with("HTTP/1.1 200"));
    let made = sent("PUID=1000");
    assert_eq!((&made["User"], &made["HostConfig"]["UsernsMode"]), (&serde_json::json!("0:0"), &serde_json::json!("keep-id")));
    // An image with a user starts as that user.
    assert!(call(&own, &create("/v1.41/containers/create", r#"{"Image":"db","Env":["A=1"]}"#)).await.starts_with("HTTP/1.1 200"));
    assert_eq!(sent("A=1")["User"], "postgres");
    // The Podman API has its own names.
    assert!(call(&own, &create("/v5.0.0/libpod/containers/create", r#"{"image":"db","env":{"B":"2"}}"#)).await.starts_with("HTTP/1.1 200"));
    let made = sent(r#""B":"2""#);
    assert_eq!((&made["user"], &made["userns"]["nsmode"]), (&serde_json::json!("postgres"), &serde_json::json!("keep-id")));
    // A body with its own namespace, and an image that the service does not know, pass as they are.
    assert!(call(&own, &create("/v1.41/containers/create", r#"{"Image":"db","Env":["C=3"],"HostConfig":{"UsernsMode":"host"}}"#)).await.starts_with("HTTP/1.1 200"));
    let made = sent("C=3");
    assert_eq!((&made["User"], &made["HostConfig"]["UsernsMode"]), (&Value::Null, &serde_json::json!("host")));
    assert!(call(&own, &create("/v1.41/containers/create", r#"{"Image":"unknown","Env":["D=4"]}"#)).await.starts_with("HTTP/1.1 200"));
    let made = sent("D=4");
    assert_eq!((&made["User"], &made["HostConfig"]), (&Value::Null, &Value::Null));
    // A pod gets the namespace and the label, and a container in such a pod only its start user.
    assert!(call(&own, &create("/v5.0.0/libpod/pods/create", r#"{"name":"p1"}"#)).await.starts_with("HTTP/1.1 200"));
    let pod = calls.lock().unwrap().iter().rev().find(|call| call.contains("/pods/create")).cloned().unwrap();
    assert!(pod.contains(r#""nsmode":"keep-id""#) && pod.contains(r#""scratchcrew.keep-user":"1""#), "{pod}");
    assert!(call(&own, &create("/v5.0.0/libpod/containers/create", r#"{"image":"sonarr:4","pod":"kept","env":{"E":"5"}}"#)).await.starts_with("HTTP/1.1 200"));
    let made = sent(r#""E":"5""#);
    assert_eq!((&made["user"], &made["userns"]), (&serde_json::json!("0:0"), &Value::Null));
    assert!(call(&own, &create("/v5.0.0/libpod/containers/create", r#"{"image":"sonarr:4","pod":"plain","env":{"F":"6"}}"#)).await.starts_with("HTTP/1.1 200"));
    assert_eq!(sent(r#""F":"6""#)["user"], Value::Null, "a pod without the label keeps its users");
    std::fs::remove_dir_all(&dir).unwrap();
    #[expect(clippy::let_underscore_must_use, reason = "the test is over, and the server only gets time to end")]
    let _ = tokio::time::timeout(Duration::from_secs(10), serving).await;
}

#[test]
fn a_chunk_size_that_no_body_can_have_is_an_error_of_the_call() {
    // The size of a chunk is a number of the client. Each of these would pass the end of the memory.
    for size in ["ffffffffffffffff", "fffffffffffffffe", "fffffffffffffffd"] {
        let error = dechunk(format!("{size}\r\nabc").as_bytes()).unwrap_err().to_string();
        assert!(error.contains("chunk"), "{size}: {error}");
    }
    // A chunk over the limit of a body is refused when its size is read, not after that many bytes.
    let over = format!("{:x}\r\nabc", MOST_BODY + 1);
    assert!(dechunk(over.as_bytes()).unwrap_err().to_string().contains("longer than"));
    assert_eq!(dechunk(b"3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\n").unwrap(), Some(b"abcde".to_vec()));
    assert_eq!(dechunk(b"3\r\nabc\r\n2\r\nd").unwrap(), None, "a chunk that is not whole yet");
    assert_eq!(dechunk(b"3\r\nabc").unwrap(), None, "the end of a chunk line that is not there yet");
    assert_eq!(dechunk(b"3").unwrap(), None);
}
