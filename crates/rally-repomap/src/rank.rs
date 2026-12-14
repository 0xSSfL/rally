//! Graph ranking of files by how much the rest of the tree references them.
//!
//! The reference graph has one node per parsed file and a weighted edge
//! `from -> to` for every reference in `from` that resolves to a definition in
//! `to`. A PageRank pass over it favours files that many files depend on, which
//! is the "referenced/imported more ranks higher" rule. The pass is fully
//! deterministic: edges are visited in sorted order and ties are broken by path
//! in the caller.

use std::collections::BTreeMap;

/// Damping factor of the PageRank pass.
pub const DAMPING: f64 = 0.85;
/// Fixed iteration count: a fixed point would depend on floating-point
/// convergence, a fixed count is reproducible.
pub const ITERATIONS: usize = 20;

/// Weighted edges `(from, to) -> weight`.
pub type Edges = BTreeMap<(usize, usize), f64>;

/// PageRank over `nodes` files. A graph with no edges ranks every file
/// equally, so the caller's path tie-break decides the order.
pub fn rank(nodes: usize, edges: &Edges) -> Vec<f64> {
    if nodes == 0 {
        return Vec::new();
    }
    let n = nodes as f64;
    let mut outgoing = vec![0.0f64; nodes];
    for (&(from, _), &weight) in edges {
        outgoing[from] += weight;
    }
    let mut rank = vec![1.0 / n; nodes];
    for _ in 0..ITERATIONS {
        let dangling: f64 = (0..nodes)
            .filter(|&i| outgoing[i] == 0.0)
            .map(|i| rank[i])
            .sum();
        let mut next = vec![(1.0 - DAMPING) / n; nodes];
        for (&(from, to), &weight) in edges {
            if outgoing[from] > 0.0 {
                next[to] += DAMPING * rank[from] * weight / outgoing[from];
            }
        }
        for value in &mut next {
            *value += DAMPING * dangling / n;
        }
        rank = next;
    }
    rank
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(list: &[(usize, usize)]) -> Edges {
        list.iter().map(|&(from, to)| ((from, to), 1.0)).collect()
    }

    #[test]
    fn a_referenced_file_outranks_an_isolated_one() {
        let ranks = rank(3, &edges(&[(1, 0), (2, 0)]));
        assert!(ranks[0] > ranks[1], "{ranks:?}");
        assert!(ranks[0] > ranks[2], "{ranks:?}");
    }

    #[test]
    fn an_empty_graph_ranks_every_file_equally() {
        let ranks = rank(3, &Edges::new());
        assert_eq!(ranks, [1.0 / 3.0; 3]);
    }

    #[test]
    fn the_ranking_is_reproducible() {
        let e = edges(&[(0, 1), (1, 2), (2, 0), (0, 2)]);
        assert_eq!(rank(3, &e), rank(3, &e));
    }

    #[test]
    fn a_cycle_does_not_lose_mass() {
        let ranks = rank(3, &edges(&[(0, 1), (1, 2), (2, 0)]));
        let total: f64 = ranks.iter().sum();
        assert!((total - 1.0).abs() < 1e-9, "{ranks:?}");
    }
}
