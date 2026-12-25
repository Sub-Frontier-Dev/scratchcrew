use std::collections::BTreeMap;

use super::*;

/// A website from paths and their answers. The type of an answer follows from its path.
async fn website(files: &[(&str, &str)]) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let home = format!("http://{}", listener.local_addr().unwrap());
    let files: BTreeMap<String, String> = files.iter().map(|(path, body)| (path.to_string(), body.replace("HOME", &home))).collect();
    let answer = move |uri: axum::http::Uri| {
        let found = files.get(uri.path()).cloned();
        let kind = if uri.path().ends_with(".txt") || uri.path().ends_with(".md") {
            "text/plain"
        } else if uri.path().ends_with(".xml") {
            "application/xml"
        } else {
            "text/html"
        };
        async move {
            match found {
                Some(body) => (axum::http::StatusCode::OK, [("content-type", kind)], body),
                None => (axum::http::StatusCode::NOT_FOUND, [("content-type", "text/html")], "nothing here".into()),
            }
        }
    };
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().fallback(answer)).await });
    home
}

fn text(title: &str) -> String {
    format!(
        "<html><head><title>{title} | Shop</title></head><body><nav><a href=\"/guide/a\">A</a></nav><h1>{title}</h1><p>An order with {title} is paid before it leaves the shop.</p></body></html>"
    )
}

async fn read(home: &str, path: &str, version: &str) -> Result<Site> {
    let host = home.trim_start_matches("http://").to_string();
    Web::new(&[host]).unwrap().read(&format!("{home}{path}"), version).await
}

fn paths(site: &Site) -> Vec<&str> {
    site.pages.iter().map(|p| p.path.as_str()).collect()
}

const MAP: &str = "<?xml version=\"1.0\"?><urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">";

#[tokio::test]
async fn a_home_page_leads_to_the_pages_of_its_sitemap() {
    let map = format!("{MAP}{}</urlset>", ["/", "/blog/new", "/docs/a", "/docs/b", "/docs/c", "/docs/d", "/docs/gone"].map(|p| format!("<url><loc>HOME{p}</loc></url>")).concat());
    let (a, b, c, d) = (text("cards"), text("vouchers"), text("cash"), text("coins"));
    let files = [
        ("/", "<html><body><a href=\"/blog/new\">New</a><a href=\"/docs/a\">Docs</a></body></html>"),
        ("/robots.txt", "User-agent: *\nDisallow: /docs/c\nSitemap: HOME/maps.xml\n"),
        ("/maps.xml", "<sitemapindex><sitemap><loc>HOME/map.xml</loc></sitemap></sitemapindex>"),
        ("/map.xml", map.as_str()),
        ("/docs/a", a.as_str()),
        ("/docs/b", b.as_str()),
        ("/docs/c", c.as_str()),
        ("/docs/d", d.as_str()),
    ];
    let home = website(&files).await;
    let site = read(&home, "/", "1.0").await.unwrap();
    assert_eq!(paths(&site), ["docs/a", "docs/b", "docs/d"]);
    assert_eq!((site.base, site.version), (format!("{home}/"), None));
    let section = &site.pages[0].sections[0];
    assert_eq!(section.trail, ["cards"]);
    assert!(section.text.contains("is paid before it leaves"), "{}", section.text);
}

#[tokio::test]
async fn a_page_that_moved_leads_to_its_new_place() {
    let pages = ["one", "two", "three"].map(text);
    let new = "<a href=\"a\">A</a><a href=\"b\">B</a><a href=\"c\">C</a>";
    let moved = "<html><head><META HTTP-EQUIV=\"Refresh\" content=\"0; URL='/docs/new/'\"></head><body>We moved.</body></html>";
    let files = [("/docs/old", moved), ("/docs/new/", new), ("/docs/new/a", pages[0].as_str()), ("/docs/new/b", pages[1].as_str()), ("/docs/new/c", pages[2].as_str())];
    let site = read(&website(&files).await, "/docs/old", "1.0").await.unwrap();
    assert!(paths(&site).ends_with(&["docs/new/a", "docs/new/b", "docs/new/c"]), "{:?}", paths(&site));
    // A page that loads itself again has not moved.
    let again = Answer { url: Url::parse("https://shop.example/a").unwrap(), is_html: true, body: "<meta http-equiv=refresh content=\"300\">".into() };
    assert_eq!(moved_to(&again), None);
}

#[tokio::test]
async fn one_file_for_programs_is_enough() {
    let whole = "# Cards\nEach card needs its number and its code, which the bank checks.\n# Cash\nCash is counted twice, and the drawer is closed after it.\n# Vouchers\nA voucher counts once, also if two orders name it.\n";
    let home = website(&[("/", "<a href=\"/docs/\">Docs</a>"), ("/docs/", "<p>Welcome</p>"), ("/llms-full.txt", whole)]).await;
    let site = read(&home, "/", "1.0").await.unwrap();
    assert_eq!(paths(&site), ["llms-full.txt"]);
    assert_eq!(site.pages[0].sections.len(), 3);
}

#[tokio::test]
async fn without_a_list_the_links_lead_to_the_pages() {
    let pages = ["one", "two", "three"].map(text);
    let start = "<a href=\"a.html\">A</a><a href=\"b.html#x\">B</a><a href=\"/logo.png\">Logo</a><a href=\"https://other.example/docs/x\">Other</a>";
    let second = pages[1].replace("/guide/a", "deep/c.html");
    let files = [("/docs/index.html", start), ("/docs/a.html", pages[0].as_str()), ("/docs/b.html", second.as_str()), ("/docs/deep/c.html", pages[2].as_str())];
    let site = read(&website(&files).await, "/docs/index.html", "1.0").await.unwrap();
    assert_eq!(paths(&site), ["docs/a.html", "docs/b.html", "docs/index.html", "docs/deep/c.html"]);
}

#[tokio::test]
async fn a_website_can_refuse_and_a_private_address_is_never_read() {
    let home = website(&[("/docs/", "<p>Welcome</p>"), ("/robots.txt", "User-agent: *\nDisallow: /\n")]).await;
    let refused = read(&home, "/docs/", "1.0").await.err().unwrap().to_string();
    assert!(refused.contains("does not let programs read"), "{refused}");
    let private = Web::new(&[]).unwrap().read(&format!("{home}/docs/"), "1.0").await.err().unwrap().to_string();
    assert!(private.contains("private or local address"), "{private}");
}

#[tokio::test]
async fn a_website_without_text_is_an_error() {
    let home = website(&[("/docs/", "<div id=\"app\"></div><script>run()</script>")]).await;
    assert!(read(&home, "/docs/", "1.0").await.is_err());
}
