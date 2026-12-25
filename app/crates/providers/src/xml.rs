//! The little that the providers read from XML files, such as a pom file. Name spaces do not count.

use roxmltree::{Document, Node, ParsingOptions};

/// A parsed file, or None if it is no XML.
pub(crate) fn parse(text: &str) -> Option<Document<'_>> {
    Document::parse_with_options(text, ParsingOptions { allow_dtd: true, ..Default::default() }).ok()
}

/// The elements at a path below `node`, such as `properties/*`.
pub(crate) fn all<'a, 'i>(node: Node<'a, 'i>, path: &str) -> Vec<Node<'a, 'i>> {
    path.split('/').fold(vec![node], |nodes, name| nodes.iter().flat_map(|n| n.children()).filter(|c| c.is_element() && (name == "*" || c.tag_name().name() == name)).collect())
}

/// The elements with one of the names, at any depth below `node` and `node` itself.
pub(crate) fn named<'a, 'i>(node: Node<'a, 'i>, names: &[&str]) -> Vec<Node<'a, 'i>> {
    node.descendants().filter(|n| n.is_element() && names.contains(&n.tag_name().name())).collect()
}

/// The text of the first element at a path, without spaces around it. Empty if there is none.
pub(crate) fn text(node: Node, path: &str) -> String {
    all(node, path).first().and_then(|n| n.text()).unwrap_or_default().trim().to_string()
}
