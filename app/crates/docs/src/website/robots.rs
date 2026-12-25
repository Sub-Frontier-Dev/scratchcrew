//! The rules of a website for programs that read it, from its file `robots.txt`.

use std::time::Duration;

/// What the rules say to scratchcrew.
#[derive(Debug, Default)]
pub(crate) struct Robots {
    /// Starts of paths, with whether the site lets programs read them.
    rules: Vec<(String, bool)>,
    /// The time that the site wants between two requests.
    pub delay: Option<Duration>,
    /// The lists of pages that the site names.
    pub sitemaps: Vec<String>,
}

/// The rules of one group, with the programs that it is for.
#[derive(Default)]
struct Rules {
    agents: Vec<String>,
    rules: Vec<(String, bool)>,
    delay: Option<Duration>,
}

impl Robots {
    /// The rules for `agent`, else those for all programs.
    pub(crate) fn parse(text: &str, agent: &str) -> Robots {
        let (mut groups, mut sitemaps): (Vec<Rules>, Vec<String>) = (Vec::new(), Vec::new());
        let mut names_agents = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default();
            let Some((field, value)) = line.split_once(':').map(|(f, v)| (f.trim().to_lowercase(), v.trim())) else { continue };
            if field == "sitemap" {
                sitemaps.push(value.to_string());
                continue;
            }
            if field == "user-agent" {
                if !names_agents {
                    groups.push(Rules::default());
                }
                names_agents = true;
                if let Some(group) = groups.last_mut() {
                    group.agents.push(value.to_lowercase());
                }
                continue;
            }
            names_agents = false;
            let Some(group) = groups.last_mut() else { continue };
            match field.as_str() {
                // An empty rule refuses nothing.
                "disallow" | "allow" if !value.is_empty() => group.rules.push((value.to_string(), field == "allow")),
                "crawl-delay" => group.delay = value.parse().ok().and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()),
                _ => {}
            }
        }
        let wanted = if groups.iter().any(|g| g.agents.iter().any(|a| a == agent)) { agent } else { "*" };
        let mut robots = Robots { sitemaps, ..Robots::default() };
        for group in groups.into_iter().filter(|g| g.agents.iter().any(|a| a == wanted)) {
            robots.rules.extend(group.rules);
            robots.delay = robots.delay.or(group.delay);
        }
        robots
    }

    /// True if the site lets scratchcrew read a path. The longest rule that fits counts.
    pub(crate) fn allows(&self, path: &str) -> bool {
        let fitting = self.rules.iter().filter(|(rule, _)| fits(rule, path));
        fitting.max_by_key(|(rule, allows)| (rule.len(), *allows)).is_none_or(|(_, allows)| *allows)
    }
}

/// True if a path starts with a rule, where `*` stands for any text and `$` for the end of the path.
fn fits(rule: &str, path: &str) -> bool {
    let (rule, is_whole) = rule.strip_suffix('$').map_or((rule, false), |rule| (rule, true));
    let mut parts = rule.split('*');
    let Some(mut rest) = parts.next().and_then(|first| path.strip_prefix(first)) else { return false };
    let parts: Vec<&str> = parts.collect();
    for (at, part) in parts.iter().enumerate() {
        if is_whole && at + 1 == parts.len() {
            return rest.ends_with(part);
        }
        let Some((_, after)) = rest.split_once(part) else { return false };
        rest = after;
    }
    !is_whole || rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_rule_counts() {
        let robots = Robots::parse(
            "User-agent: other\nDisallow: /\n\nUser-Agent: *\nUser-agent: another\nDisallow: /private/ # not for you\nAllow: /private/docs\nDisallow: /*.pdf$\nDisallow:\nCrawl-delay: 1.5\nSitemap: https://shop.example/map.xml\n",
            "scratchcrew",
        );
        for (path, allowed) in [("/", true), ("/private/a", false), ("/private/docs/a", true), ("/a/b.pdf", false), ("/a/b.pdf.html", true)] {
            assert_eq!(robots.allows(path), allowed, "{path}");
        }
        assert_eq!(robots.delay, Some(Duration::from_millis(1500)));
        assert_eq!(robots.sitemaps, ["https://shop.example/map.xml"]);
    }

    #[test]
    fn rules_for_this_program_come_before_those_for_all() {
        let text = "User-agent: *\nDisallow: /\n\nUser-agent: Scratchcrew\nDisallow: /cart\n";
        assert!(Robots::parse(text, "scratchcrew").allows("/docs"));
        assert!(!Robots::parse(text, "scratchcrew").allows("/cart"));
        assert!(!Robots::parse(text, "other").allows("/docs"));
        assert!(Robots::parse("<html>no rules</html>", "scratchcrew").allows("/docs"));
        assert!(Robots::parse("Crawl-delay: -1", "scratchcrew").delay.is_none());
    }
}
