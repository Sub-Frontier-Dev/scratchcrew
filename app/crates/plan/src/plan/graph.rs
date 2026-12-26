//! The graph of a plan: its tasks, the files that they change, and their order by `Depends on`.
//! This module owns the rules of the shape of a plan: levels, the longest chain, and the tasks
//! that can run at the same time and change one file.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub number: u64,
    /// Earlier tasks that this task needs. Others are dropped by [`Graph::new`].
    pub depends: Vec<u64>,
    pub files: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Graph {
    nodes: Vec<Node>,
}

impl Graph {
    /// The graph of these tasks. A dependency on a later or unknown task does not count: the plan
    /// check reports it.
    pub fn new(mut nodes: Vec<Node>) -> Graph {
        nodes.sort_by_key(|n| n.number);
        let known: BTreeSet<u64> = nodes.iter().map(|n| n.number).collect();
        for node in &mut nodes {
            let number = node.number;
            node.depends.retain(|d| known.contains(d) && *d < number);
        }
        Graph { nodes }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn levels(&self) -> BTreeMap<u64, u32> {
        let mut level = BTreeMap::new();
        for node in &self.nodes {
            let deepest = node.depends.iter().filter_map(|d| level.get(d)).max().copied().unwrap_or(0);
            level.insert(node.number, deepest + 1);
        }
        level
    }

    pub fn widths(&self) -> BTreeMap<u32, usize> {
        let mut widths = BTreeMap::new();
        for level in self.levels().values() {
            *widths.entry(*level).or_default() += 1;
        }
        widths
    }

    pub fn width(&self) -> usize {
        self.widths().values().copied().max().unwrap_or(0)
    }

    /// The longest chain by the number of tasks: from the deepest task, and of those the one with
    /// the lowest number, back to a task without a dependency. Each task of it waits for the one
    /// before, so the run has at least as many steps, however many workers run.
    pub fn chain(&self) -> Vec<u64> {
        let levels = self.levels();
        let by: BTreeMap<u64, &Node> = self.nodes.iter().map(|n| (n.number, n)).collect();
        let Some(end) = levels.iter().max_by_key(|(n, l)| (**l, std::cmp::Reverse(**n))).map(|(n, _)| *n) else { return Vec::new() };
        let mut chain = vec![end];
        while let Some(before) =
            by.get(chain.last().expect("a task")).and_then(|n| n.depends.iter().copied().max_by_key(|d| (levels.get(d).copied().unwrap_or_default(), std::cmp::Reverse(*d))))
        {
            chain.push(before);
        }
        chain.reverse();
        chain
    }

    /// The most tasks of the longest chain: a base, two levels of parts and a join, and more only
    /// in a plan of many tasks.
    pub fn most_chain(&self) -> usize {
        4.max(self.nodes.len().div_ceil(4))
    }

    pub fn ancestors(&self, number: u64) -> BTreeSet<u64> {
        let by: BTreeMap<u64, &Node> = self.nodes.iter().map(|n| (n.number, n)).collect();
        let mut seen = BTreeSet::new();
        let mut open = vec![number];
        while let Some(at) = open.pop() {
            for d in by.get(&at).map(|n| n.depends.as_slice()).unwrap_or_default() {
                if seen.insert(*d) {
                    open.push(*d);
                }
            }
        }
        seen
    }

    /// The pairs of tasks that no chain of `Depends on` orders and that change the same file, with
    /// the first such file.
    pub fn clashes(&self) -> Vec<(u64, u64, String)> {
        let ancestors: BTreeMap<u64, BTreeSet<u64>> = self.nodes.iter().map(|n| (n.number, self.ancestors(n.number))).collect();
        let mut out = Vec::new();
        for (at, a) in self.nodes.iter().enumerate() {
            for b in self.nodes.iter().skip(at + 1) {
                let above = |low: &Node, high: &Node| ancestors.get(&low.number).is_some_and(|all| all.contains(&high.number));
                let ordered = above(b, a) || above(a, b);
                if let Some(file) = a.files.intersection(&b.files).next().filter(|_| !ordered) {
                    out.push((a.number, b.number, file.clone()));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(number: u64, depends: &[u64], files: &[&str]) -> Node {
        Node { number, depends: depends.to_vec(), files: files.iter().map(|f| f.to_string()).collect() }
    }

    #[test]
    fn the_shape_of_a_graph() {
        // A base, two chains from it, and a join.
        let graph =
            Graph::new(vec![node(1, &[], &["build"]), node(2, &[1], &["a"]), node(3, &[2], &["b"]), node(4, &[3], &["c"]), node(5, &[1], &["a"]), node(6, &[5, 4, 9], &["d"])]);
        assert_eq!(graph.levels().values().copied().collect::<Vec<_>>(), [1, 2, 3, 4, 2, 5]);
        assert_eq!(graph.width(), 2);
        assert_eq!(graph.chain(), [1, 2, 3, 4, 6]);
        assert_eq!(graph.most_chain(), 4);
        assert_eq!(Graph::new((1..=21).map(|n| node(n, &[], &[])).collect()).most_chain(), 6);
        assert_eq!(graph.ancestors(6), BTreeSet::from([1, 2, 3, 4, 5]), "an unknown task does not count");
        assert_eq!(graph.clashes(), [(2, 5, "a".to_string())], "tasks 2 and 5 run at the same time and change a");
        assert_eq!(Graph::new(Vec::new()).chain(), Vec::<u64>::new());
    }
}
