//! Small directed graphs over `safegraph`, from which the passes read a module's cycles.
//!
//! Each pass builds its graph in `scope_mut`, inserting its nodes and the edges between them, and
//! these helpers read one back by position. `VecGraph` indices are not stable across removals, but
//! nothing is ever removed here, so a node's position is its insertion index.

use safegraph::graph::Graph;
use safegraph::VecGraph;
use std::collections::{HashMap, HashSet};

/// The nodes in insertion order, and the edges by node position.
pub(crate) fn decompose<N: Clone + 'static, E: Clone + 'static>(
    graph: &VecGraph<N, E>,
) -> (Vec<N>, Vec<(usize, usize, E)>) {
    graph.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        let nodes = order.iter().map(|ix| ctx.node(*ix).clone()).collect();
        let edges = ctx
            .edge_indices()
            .map(|e| {
                let e = e.to_ix();
                let mut ends = ctx.endpoints(e).map(|n| pos[&n.to_ix()]);
                let (a, b) = (ends.next().unwrap(), ends.next().unwrap());
                (a, b, ctx.edge(e).clone())
            })
            .collect();
        (nodes, edges)
    })
}

/// For each node, by position, the positions of the nodes reachable from it, itself included.
#[cfg(feature = "unroll_traits")]
pub(crate) fn reachable<N: 'static, E: 'static>(graph: &VecGraph<N, E>) -> Vec<HashSet<usize>> {
    use safegraph::algo::dfs::Dfs;
    graph.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        order
            .iter()
            .map(|ix| Dfs::new(ctx, *ix).map(|n| pos[&n]).collect())
            .collect()
    })
}

/// The strongly connected components on a cycle, by position: those with more than one node, and
/// single nodes with a self-edge. Each component is sorted, and components are ordered by their
/// first node.
pub(crate) fn cyclic_components<N: Clone + 'static, E: Clone + 'static>(
    graph: &VecGraph<N, E>,
) -> Vec<Vec<usize>> {
    let (_, edges) = decompose(graph);
    let self_looped: HashSet<usize> = edges
        .iter()
        .filter(|(a, b, _)| a == b)
        .map(|(a, _, _)| *a)
        .collect();
    let mut out: Vec<Vec<usize>> = graph.scope(|ctx| {
        let order: Vec<_> = ctx.node_indices().map(|ix| ix.to_ix()).collect();
        let pos: HashMap<_, usize> = order.iter().enumerate().map(|(i, ix)| (*ix, i)).collect();
        safegraph::algo::connectivity::tarjan_scc(ctx)
            .map(|component| {
                let mut members: Vec<usize> = component.iter().map(|ix| pos[ix]).collect();
                members.sort_unstable();
                members
            })
            .filter(|members| members.len() > 1 || self_looped.contains(&members[0]))
            .collect()
    });
    out.sort_unstable();
    out
}
