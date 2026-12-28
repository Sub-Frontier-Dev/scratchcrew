//! Downloads from an address that someone else wrote: a lock file, which a worker can change, or a file
//! of a package. The provider runs outside the network of a worker, so such an address must not lead to a
//! service of this computer. The address guard of the web tools decides: only public addresses count, and
//! the hosts that the user allows. Each redirect passes the same rule. A provider has no login.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use scratchcrew_base::guard::Guard;
use scratchcrew_index::index::source::has_login;
use scratchcrew_web::fetch::{Failure, client, follow};

use super::registry::{Address, LARGEST, NoAnswer};

/// The longest download of one file.
const LONGEST: Duration = Duration::from_secs(300);

/// What a server says about a file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Body(Vec<u8>),
    /// The server has no such file.
    Absent,
    /// The server gives the file only to someone with a login.
    Login,
}

/// The file behind the address. An error is a [`NoAnswer`] if the server said nothing about the file.
pub(crate) fn get(url: &str) -> Result<Answer> {
    get_with(Guard::of_caller(), url)
}

fn get_with(guard: Guard, url: &str) -> Result<Answer> {
    let shown = Address::new(url);
    if has_login(url) {
        return Ok(Answer::Login);
    }
    if shown.is_closed() {
        bail!("{shown} was not asked, as the way to the web is closed");
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().context("cannot start a download")?;
    runtime.block_on(ask(&Arc::new(guard), url, &shown))
}

async fn ask(guard: &Arc<Guard>, url: &str, shown: &Address) -> Result<Answer> {
    let client = client(guard, "scratchcrew-provider").context("cannot make a client for downloads")?;
    let mut answer = match follow(&client, guard, url, |request| request.timeout(LONGEST)).await {
        Ok((_, answer)) => answer,
        Err(Failure::Refused(why) | Failure::Unreachable(why, _)) => bail!("{shown}: {why}"),
        Err(Failure::NoAnswer(why, _)) => return Err(NoAnswer::from(shown, &why)),
    };
    match answer.status().as_u16() {
        200 => {}
        404 | 410 => return Ok(Answer::Absent),
        401 | 403 | 407 => return Ok(Answer::Login),
        status @ (429 | 500..) => return Err(NoAnswer::from(shown, &format!("HTTP {status}"))),
        status => bail!("{shown}: HTTP {status}"),
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|e| NoAnswer::from(shown, &e.without_url().to_string()))? {
        body.extend_from_slice(&part);
        if body.len() as u64 > LARGEST {
            bail!("{shown}: larger than {LARGEST} bytes");
        }
    }
    Ok(Answer::Body(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// A server that gives each path its answer: the status, and the body or the target of a redirect.
    fn server(answers: &'static [(&'static str, &'static str, &'static str)]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default();
                let (_, status, text) = answers.iter().find(|(known, ..)| *known == path).unwrap_or(&("", "404 Not Found", ""));
                let location = if status.starts_with('3') { format!("Location: {text}\r\n") } else { String::new() };
                write!(&stream, "HTTP/1.1 {status}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).unwrap();
            }
        });
        address
    }

    #[test]
    fn a_named_address_reaches_no_service_of_this_computer() {
        let private = server(&[("/a.gem", "200 OK", "secret")]);
        let refused = |guard: Guard, url: &str| get_with(guard, url).unwrap_err().to_string();
        for url in
            [format!("http://{private}/a.gem"), format!("http://localhost:{}/a.gem", private.rsplit(':').next().unwrap()), "http://[::1]/a".into(), "http://192.168.0.1/a".into()]
        {
            assert!(refused(Guard::new(&[]), &url).contains("private or local address"), "{url}");
        }
        assert!(refused(Guard::new(&[]), "file:///etc/passwd").contains("only http and https"));
        // The host that a redirect names needs the permission too.
        let target: &'static str = Box::leak(format!("http://{private}/a.gem").into_boxed_str());
        let public = server(Box::leak(Box::new([("/a.gem", "302 Found", target)])));
        assert!(refused(Guard::new(std::slice::from_ref(&public)), &format!("http://{public}/a.gem")).contains("private or local address"));
        assert_eq!(get_with(Guard::new(&[public.clone(), private]), &format!("http://{public}/a.gem")).unwrap(), Answer::Body(b"secret".to_vec()));
    }

    #[test]
    fn a_server_that_wants_a_login_is_not_one_without_the_file() {
        let server = server(&[("/login", "401 Unauthorized", ""), ("/closed", "403 Forbidden", ""), ("/down", "503 Service Unavailable", ""), ("/odd", "418 Teapot", "")]);
        let ask = |path: &str| get_with(Guard::new(std::slice::from_ref(&server)), &format!("http://{server}{path}"));
        assert_eq!((ask("/login").unwrap(), ask("/closed").unwrap(), ask("/none").unwrap()), (Answer::Login, Answer::Login, Answer::Absent));
        assert!(ask("/down").unwrap_err().is::<NoAnswer>() && !ask("/odd").unwrap_err().is::<NoAnswer>());
        // No request goes out with the login of an address.
        assert_eq!(get_with(Guard::new(&[]), "http://user:word@localhost/a").unwrap(), Answer::Login);
    }
}
