//! Code that a page takes from another file of its repository. Many projects keep the examples of their
//! documentation as real code that they test, so a page without them has lost its best part.

use std::collections::BTreeMap;

use super::sections::Format;

/// A line of a page that stands for a part of another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Include {
    /// As the page writes it. It can be relative to the page, to the repository or to a folder that only
    /// the build of the documentation knows.
    pub path: String,
    pub part: Part,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    All,
    /// Between two marks in comments of the file, such as `tag::name[]` or `<name>`.
    Region(String),
    /// First and last lines, from 1.
    Lines(Vec<(usize, usize)>),
}

/// More lines of an example do not help a reader.
const MOST_LINES: usize = 150;

/// The include of a line. None for a usual line.
pub(crate) fn parse(line: &str, format: Format) -> Option<Include> {
    let line = line.trim();
    match format {
        Format::AsciiDoc => {
            let (path, rest) = line.strip_prefix("include::").or_else(|| line.strip_prefix("include-code::"))?.split_once('[')?;
            let tag = rest
                .trim_end_matches(']')
                .split(',')
                .find_map(|a| a.trim().strip_prefix("tag=").or_else(|| a.trim().strip_prefix("tags=")))
                .map(|t| t.trim_matches('"').to_string());
            Some(Include { path: path.into(), part: tag.map_or(Part::All, Part::Region) })
        }
        Format::Rst => Some(Include { path: line.strip_prefix(".. literalinclude::")?.trim().into(), part: Part::All }),
        Format::Markdown => {
            if line.starts_with(":::code") || line.starts_with("{src=") || line.starts_with("{ src=") {
                let path = attribute(line, "source").or_else(|| attribute(line, "src"))?;
                let lines = attribute(line, "range").or_else(|| attribute(line, "include-lines")).map(ranges);
                let region = attribute(line, "id").or_else(|| attribute(line, "region")).map(|r| Part::Region(r.into()));
                return Some(Include { path: path.into(), part: region.or(lines.map(Part::Lines)).unwrap_or(Part::All) });
            }
            // [!code-csharp[Title](path#region)]
            let target = line.strip_prefix("[!code-")?.rsplit_once("](")?.1.split(')').next()?;
            let (path, region) = target.split_once('#').map_or((target, None), |(path, region)| (path, Some(region)));
            Some(Include { path: path.split('?').next()?.into(), part: region.map_or(Part::All, |r| Part::Region(r.into())) })
        }
    }
}

fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let start = format!("{name}=\"");
    let own = |at: usize| {
        let (before, from) = line.split_at(at);
        (!before.ends_with(|c: char| c.is_alphanumeric() || c == '-')).then_some(from)
    };
    line.match_indices(&start).find_map(|(at, _)| own(at))?.strip_prefix(&start)?.split('"').next()
}

/// `1-3,7` as its first and last lines.
fn ranges(text: &str) -> Vec<(usize, usize)> {
    let of = |part: &str| {
        let (first, last) = part.trim().split_once('-').unwrap_or((part.trim(), part.trim()));
        let first: usize = first.trim().parse().ok()?;
        Some((first, last.trim().parse().unwrap_or(first)))
    };
    text.split(',').filter_map(of).collect()
}

/// The part of a file, without its marks and without the indent that all its lines share.
pub(crate) fn cut(text: &str, part: &Part) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let chosen: Vec<&str> = match part {
        Part::All => lines,
        Part::Lines(ranges) => ranges.iter().flat_map(|(first, last)| lines.iter().skip(first.saturating_sub(1)).take((last + 1).saturating_sub(*first))).copied().collect(),
        Part::Region(name) => {
            let mut inside = false;
            let mut found = Vec::new();
            for line in lines {
                match mark(line) {
                    Some((true, region)) if region.eq_ignore_ascii_case(name) => inside = true,
                    Some((false, region)) if region.is_empty() || region.eq_ignore_ascii_case(name) => inside = false,
                    Some(_) => {}
                    None if inside => found.push(line),
                    None => {}
                }
            }
            found
        }
    };
    let chosen: Vec<&str> = chosen.into_iter().filter(|l| mark(l).is_none()).take(MOST_LINES).collect();
    let indent = chosen.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    chosen.iter().map(|l| l.get(indent..).unwrap_or_default().trim_end()).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
}

/// A line that only marks the start (true) or the end of a region, and its name.
fn mark(line: &str) -> Option<(bool, &str)> {
    let line = line.trim().trim_start_matches(|c: char| "/#-*;%' ".contains(c) || c == '!').trim_end_matches("*/").trim_end_matches("-->").trim();
    let word = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c));
    for (start, opens) in [("tag::", true), ("end::", false)] {
        if let Some(name) = line.strip_prefix(start).and_then(|l| l.strip_suffix("[]")) {
            return Some((opens, name));
        }
    }
    if let Some(name) = line.strip_prefix("region ") {
        return Some((true, name.trim()));
    }
    if let Some(rest) = line.strip_prefix("endregion") {
        return Some((false, rest.trim()));
    }
    // After the marks of a comment, so `<name>` alone in a file of HTML is a mark too, but such a
    // file is seldom an example.
    let name = line.strip_prefix('<')?.strip_suffix('>')?;
    match name.strip_prefix('/') {
        Some(name) => word(name).then_some((false, name)),
        None => word(name).then_some((true, name)),
    }
}

/// The files of a repository, to find the one that a page means.
pub(crate) struct Files<'a> {
    by_name: BTreeMap<&'a str, Vec<&'a str>>,
}

impl<'a> Files<'a> {
    pub(crate) fn of(paths: &'a [String]) -> Files<'a> {
        let mut by_name: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for path in paths {
            by_name.entry(path.rsplit('/').next().unwrap_or(path)).or_default().push(path);
        }
        Files { by_name }
    }

    /// The file that `include` of `page` means: at the path from the page, else the one whose path ends so,
    /// else the one of this name whose folders are most like the page. None for a path with a variable of
    /// the build, which mostly stands for a text that each page repeats.
    pub(crate) fn find(&self, page: &str, include: &Include) -> Option<&'a str> {
        if include.path.contains(['{', '$']) || include.path.contains("://") {
            return None;
        }
        let raw = include.path.trim_start_matches("~/").trim_start_matches('/');
        let name = raw.rsplit('/').next().filter(|n| !n.is_empty())?;
        let from_page = joined(page, raw);
        // An example without an ending stands for one file in each language. Java is the most common.
        let endings: &[&str] = if name.contains('.') { &[""] } else { &[".java", ".kt", ".groovy", ".xml"] };
        for ending in endings {
            let Some(paths) = self.by_name.get(format!("{name}{ending}").as_str()) else { continue };
            let exact = from_page.as_ref().and_then(|p| paths.iter().find(|path| **path == format!("{p}{ending}")));
            if let Some(path) = exact {
                return Some(path);
            }
            let below = raw.trim_start_matches("../").trim_start_matches("./");
            let mut ends = paths.iter().filter(|path| path.strip_suffix(&format!("{below}{ending}")).is_some_and(|rest| rest.is_empty() || rest.ends_with('/')));
            if let (true, Some(path), None) = (below.contains('/'), ends.next(), ends.next()) {
                return Some(path);
            }
            if raw.starts_with("./") {
                return paths.iter().max_by_key(|path| (alike(page, path), std::cmp::Reverse(path.len()))).filter(|path| alike(page, path) >= 2).copied();
            }
        }
        None
    }
}

/// A path from the folder of a page. None if it leaves the repository.
fn joined(page: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = page.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// How many folders two paths share, without regard to dashes: `web/mvc-config` and `web/mvcconfig`.
fn alike(page: &str, path: &str) -> usize {
    let plain = |path: &str| -> Vec<String> { path.trim_end_matches(".adoc").split('/').map(|p| p.replace(['-', '_'], "").to_lowercase()).collect() };
    let (page, path) = (plain(page), plain(path));
    let folders = path.split_last().map_or(&[][..], |(_, folders)| folders);
    folders.iter().filter(|p| page.contains(p)).count() + folders.iter().filter(|p| page.last().is_some_and(|l| p.ends_with(l.as_str()))).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_form_of_an_include_is_read() {
        let of = |line: &str, format| parse(line, format).map(|i| (i.path, i.part));
        let region = |name: &str| Part::Region(name.into());
        assert_eq!(of("include::sample.java[tag=pay,indent=0]", Format::AsciiDoc), Some(("sample.java".into(), region("pay"))));
        assert_eq!(of("include-code::./PayConfig[]", Format::AsciiDoc), Some(("./PayConfig".into(), Part::All)));
        assert_eq!(of(".. literalinclude:: ../code/pay.py", Format::Rst), Some(("../code/pay.py".into(), Part::All)));
        assert_eq!(of(r#":::code language="csharp" source="snippets/Pay.cs" id="Pay1":::"#, Format::Markdown), Some(("snippets/Pay.cs".into(), region("Pay1"))));
        assert_eq!(of("[!code-csharp[A pay](~/samples/Pay.cs#Pay1)]", Format::Markdown), Some(("~/samples/Pay.cs".into(), region("Pay1"))));
        assert_eq!(of(r#"{src="snippets/Pay.kt" include-lines="2-3,5"}"#, Format::Markdown), Some(("snippets/Pay.kt".into(), Part::Lines(vec![(2, 3), (5, 5)]))));
        assert_eq!(of("Usual text", Format::Markdown), None);
    }

    #[test]
    fn a_part_comes_without_its_marks_and_its_indent() {
        let text = "class A {\n  // tag::pay[]\n  void pay() {\n    // <inner>\n    go();\n  }\n  // end::pay[]\n  void other() {}\n}\n";
        assert_eq!(cut(text, &Part::Region("pay".into())), "void pay() {\n  go();\n}");
        assert_eq!(cut("x\n//<Pay1>\n a\n//</Pay1>\n#region Two\n b\n#endregion\n", &Part::Region("pay1".into())), "a");
        assert_eq!(cut("#region Two\n b\n#endregion\nc", &Part::Region("Two".into())), "b");
        assert_eq!(cut("1\n2\n3\n4", &Part::Lines(vec![(2, 3), (9, 12)])), "2\n3");
        assert_eq!(cut("", &Part::Region("none".into())), "");
    }

    #[test]
    fn the_file_is_found_from_the_page_or_by_its_folders() {
        let paths: Vec<String> = [
            "docs/pay/snippets/Pay.cs",
            "docs/ship/snippets/Pay.cs",
            "samples/snippets/shop/Cart.kt",
            "src/main/java/docs/shop/cardpayment/Config.java",
            "src/main/java/docs/shop/stock/Config.java",
        ]
        .map(String::from)
        .into();
        let files = Files::of(&paths);
        let find = |page: &str, path: &str| files.find(page, &Include { path: path.into(), part: Part::All });
        assert_eq!(find("docs/pay/index.md", "snippets/Pay.cs"), Some("docs/pay/snippets/Pay.cs"));
        assert_eq!(find("docs/pay/deep/x.md", "../../ship/snippets/Pay.cs"), Some("docs/ship/snippets/Pay.cs"));
        assert_eq!(find("topics/cart.md", "shop/Cart.kt"), Some("samples/snippets/shop/Cart.kt"));
        assert_eq!(find("pages/shop/card-payment.adoc", "./Config"), Some("src/main/java/docs/shop/cardpayment/Config.java"));
        assert_eq!(find("docs/other/index.md", "snippets/Pay.cs"), None, "two files end so");
        assert_eq!(find("a.adoc", "{includes}/Pay.cs"), None);
        assert_eq!(find("a.md", "../../../etc/passwd"), None);
    }
}
