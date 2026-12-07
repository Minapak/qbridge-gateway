//! Weighted Union-Find decoder (Delfosse–Nickerson, with weighted growth as in
//! Huang–Newman–Brown) over a detector-error-model decoding graph.
//!
//! 1. **Graph**: nodes are detectors, plus one virtual boundary. Each
//!    graph-like DEM component becomes an edge with weight ln((1-p)/p) and the
//!    observable mask it flips. Parallel edges with the same observable mask are
//!    merged (p ← p1(1-p2)+p2(1-p1)); with different masks the likelier one is kept.
//! 2. **Growth**: every cluster with odd defect parity that does not touch the
//!    boundary grows all its frontier edges at unit speed. The next event time is
//!    computed exactly (min remaining length / growth rate), so weights are used
//!    without discretisation.
//! 3. **Merge**: a fully grown edge unions its two clusters (union by size, path
//!    compression; parity and boundary flags combine). A fully grown boundary
//!    edge neutralises its cluster.
//! 4. **Peeling**: per cluster, a minimum-weight spanning tree of the grown
//!    edges (Prim; rooted at the virtual boundary when the cluster touches it,
//!    so cycles are broken at their heaviest edge) is peeled from the leaves; a defective leaf adds its parent edge to the
//!    correction and toggles the parent. The prediction is the XOR of the
//!    correction edges' observable masks.
//!
//! No randomness: identical input → identical output on every platform.

use ir::Dem;

pub const BOUNDARY: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub u: u32,
    /// Other endpoint or [`BOUNDARY`].
    pub v: u32,
    pub p: f64,
    pub weight: f64,
    pub obs: u64,
}

fn weight_of(p: f64) -> f64 {
    let p = p.clamp(1e-300, 0.5 - 1e-12);
    ((1.0 - p) / p).ln().max(1e-9)
}

#[derive(Clone, Debug, Default)]
pub struct DecodingGraph {
    pub num_nodes: usize,
    pub num_observables: usize,
    pub edges: Vec<Edge>,
    adj: Vec<Vec<u32>>,
}

impl DecodingGraph {
    pub fn new(num_nodes: usize, num_observables: usize) -> Self {
        DecodingGraph { num_nodes, num_observables, edges: Vec::new(), adj: vec![Vec::new(); num_nodes] }
    }

    /// Add (or merge) an edge. `v = None` connects `u` to the boundary.
    pub fn add_edge(&mut self, u: u32, v: Option<u32>, p: f64, obs: u64) {
        let v = v.unwrap_or(BOUNDARY);
        let (u, v) = if v != BOUNDARY && v < u { (v, u) } else { (u, v) };
        if let Some(&ei) = self.adj[u as usize].iter().find(|&&e| {
            let ed = &self.edges[e as usize];
            ed.u == u && ed.v == v
        }) {
            let e = &mut self.edges[ei as usize];
            if e.obs == obs {
                e.p = ir::dem::xor_prob(e.p, p);
            } else if p > e.p {
                e.p = p;
                e.obs = obs;
            }
            e.weight = weight_of(e.p);
            return;
        }
        let ei = self.edges.len() as u32;
        self.edges.push(Edge { u, v, p, weight: weight_of(p), obs });
        self.adj[u as usize].push(ei);
        if v != BOUNDARY {
            self.adj[v as usize].push(ei);
        }
    }

    /// Build from a DEM's graph-like decomposition. Fails if any component has
    /// more than two detectors (not graph-like).
    pub fn from_dem(dem: &Dem) -> Result<Self, String> {
        let mut g = DecodingGraph::new(dem.num_detectors, dem.num_observables);
        for e in &dem.errors {
            let comps: Vec<(Vec<u32>, u64)> =
                if e.components.is_empty() { vec![(e.dets.clone(), e.obs)] } else { e.components.clone() };
            for (dets, obs) in comps {
                match dets.len() {
                    0 => {} // undetectable; contributes to the logical floor only
                    1 => g.add_edge(dets[0], None, e.p, obs),
                    2 => g.add_edge(dets[0], Some(dets[1]), e.p, obs),
                    k => return Err(format!("error with {} detectors is not graph-like: {:?}", k, dets)),
                }
            }
        }
        Ok(g)
    }

    pub fn incident(&self, node: u32) -> &[u32] {
        &self.adj[node as usize]
    }
}

/// Deliberate faults used only by mutation tests (feature `mutation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutation {
    None,
    /// Peeling forgets to toggle the parent of a defective leaf.
    SkipParentFlip,
    /// Clusters keep growing after touching the boundary.
    IgnoreBoundary,
    /// Edge weights ignored (all equal).
    Unweighted,
}

/// One growth round of [`UnionFindDecoder::decode_traced`]: what every
/// odd cluster did between two consecutive events.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GrowthStep {
    /// Growth time added in this round (exact next-event time).
    pub dt: f64,
    /// Roots of the odd, boundary-free clusters that grew in this round.
    pub active_roots: Vec<u32>,
    /// `(edge, growth after the round, weight)` for every edge that grew.
    pub edges: Vec<(u32, f64, f64)>,
    /// Edges that became fully grown in this round.
    pub newly_grown: Vec<u32>,
    /// `(a, b)` node pairs whose clusters were united by a fully grown edge.
    pub merges: Vec<(u32, u32)>,
    /// Nodes whose cluster reached the virtual boundary in this round.
    pub boundary_hits: Vec<u32>,
    /// `(node, root)` for every node touched so far, after the round's merges.
    pub cluster_of: Vec<(u32, u32)>,
}

/// Full record of one decode: input defects, every growth round, the peeling
/// result. Produced by the same code path as [`UnionFindDecoder::decode`]
/// (recording is the only difference), so the prediction is identical.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecodeTrace {
    pub fired: Vec<u32>,
    pub steps: Vec<GrowthStep>,
    /// Correction edges in peeling order.
    pub correction: Vec<u32>,
    pub prediction: u64,
}

impl DecodeTrace {
    /// Compact JSON (no external serializer). Boundary is written as -1.
    pub fn to_json(&self) -> String {
        fn list<T>(v: &[T], f: impl Fn(&T) -> String) -> String {
            let mut s = String::from("[");
            for (i, x) in v.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&f(x));
            }
            s.push(']');
            s
        }
        let steps = list(&self.steps, |st| {
            format!(
                "{{\"dt\":{},\"active_roots\":{},\"edges\":{},\"newly_grown\":{},\"merges\":{},\"boundary_hits\":{},\"cluster_of\":{}}}",
                fnum(st.dt),
                list(&st.active_roots, |x| x.to_string()),
                list(&st.edges, |(e, g, w)| format!("[{},{},{}]", e, fnum(*g), fnum(*w))),
                list(&st.newly_grown, |x| x.to_string()),
                list(&st.merges, |(a, b)| format!("[{},{}]", a, b)),
                list(&st.boundary_hits, |x| x.to_string()),
                list(&st.cluster_of, |(a, b)| format!("[{},{}]", a, b)),
            )
        });
        format!(
            "{{\"fired\":{},\"steps\":{},\"correction\":{},\"prediction\":{}}}",
            list(&self.fired, |x| x.to_string()),
            steps,
            list(&self.correction, |x| x.to_string()),
            self.prediction
        )
    }
}

/// JSON number for a finite f64 (non-finite values never occur in a trace;
/// written as 0 defensively so the JSON stays valid).
pub fn fnum(x: f64) -> String {
    if x.is_finite() {
        format!("{}", x)
    } else {
        "0".to_string()
    }
}

impl DecodingGraph {
    /// Graph as JSON for visualisers: nodes (with detector coordinates when
    /// given), edges `{u, v (-1 = boundary), p, w, obs}`.
    pub fn to_json(&self, coords: &[Vec<f64>]) -> String {
        let mut s = format!("{{\"num_nodes\":{},\"num_observables\":{},\"coords\":[", self.num_nodes, self.num_observables);
        for i in 0..self.num_nodes {
            if i > 0 {
                s.push(',');
            }
            s.push('[');
            if let Some(c) = coords.get(i) {
                for (k, x) in c.iter().enumerate() {
                    if k > 0 {
                        s.push(',');
                    }
                    s.push_str(&fnum(*x));
                }
            }
            s.push(']');
        }
        s.push_str("],\"edges\":[");
        for (i, e) in self.edges.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let v = if e.v == BOUNDARY { -1i64 } else { e.v as i64 };
            s.push_str(&format!("{{\"u\":{},\"v\":{},\"p\":{},\"w\":{},\"obs\":{}}}", e.u, v, fnum(e.p), fnum(e.weight), e.obs));
        }
        s.push_str("]}");
        s
    }
}

pub struct UnionFindDecoder {
    g: DecodingGraph,
    // per node
    parent: Vec<u32>,
    size: Vec<u32>,
    parity: Vec<bool>,
    boundary: Vec<bool>,
    members: Vec<Vec<u32>>,
    defect: Vec<bool>,
    // per edge
    growth: Vec<f64>,
    grown: Vec<bool>,
    // bookkeeping for O(touched) reset
    touched_nodes: Vec<u32>,
    touched_edges: Vec<u32>,
    node_touched: Vec<bool>,
    edge_touched: Vec<bool>,
    mutation: Mutation,
}

impl UnionFindDecoder {
    pub fn new(g: DecodingGraph) -> Self {
        let n = g.num_nodes;
        let m = g.edges.len();
        UnionFindDecoder {
            parent: (0..n as u32).collect(),
            size: vec![1; n],
            parity: vec![false; n],
            boundary: vec![false; n],
            members: (0..n as u32).map(|i| vec![i]).collect(),
            defect: vec![false; n],
            growth: vec![0.0; m],
            grown: vec![false; m],
            touched_nodes: Vec::new(),
            touched_edges: Vec::new(),
            node_touched: vec![false; n],
            edge_touched: vec![false; m],
            mutation: Mutation::None,
            g,
        }
    }

    pub fn from_dem(dem: &Dem) -> Result<Self, String> {
        Ok(Self::new(DecodingGraph::from_dem(dem)?))
    }

    pub fn graph(&self) -> &DecodingGraph {
        &self.g
    }

    #[cfg(feature = "mutation")]
    pub fn set_mutation(&mut self, m: Mutation) {
        self.mutation = m;
    }

    fn touch_node(&mut self, v: u32) {
        if !self.node_touched[v as usize] {
            self.node_touched[v as usize] = true;
            self.touched_nodes.push(v);
        }
    }

    fn touch_edge(&mut self, e: u32) {
        if !self.edge_touched[e as usize] {
            self.edge_touched[e as usize] = true;
            self.touched_edges.push(e);
        }
    }

    fn reset(&mut self) {
        for &v in &self.touched_nodes {
            let v = v as usize;
            self.parent[v] = v as u32;
            self.size[v] = 1;
            self.parity[v] = false;
            self.boundary[v] = false;
            self.members[v].clear();
            self.members[v].push(v as u32);
            self.defect[v] = false;
            self.node_touched[v] = false;
        }
        for &e in &self.touched_edges {
            self.growth[e as usize] = 0.0;
            self.grown[e as usize] = false;
            self.edge_touched[e as usize] = false;
        }
        self.touched_nodes.clear();
        self.touched_edges.clear();
    }

    fn find(&mut self, mut v: u32) -> u32 {
        let mut root = v;
        while self.parent[root as usize] != root {
            root = self.parent[root as usize];
        }
        while self.parent[v as usize] != root {
            let next = self.parent[v as usize];
            self.parent[v as usize] = root;
            v = next;
        }
        root
    }

    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let (big, small) = if self.size[ra as usize] >= self.size[rb as usize] { (ra, rb) } else { (rb, ra) };
        self.touch_node(big);
        self.touch_node(small);
        self.parent[small as usize] = big;
        self.size[big as usize] += self.size[small as usize];
        self.parity[big as usize] ^= self.parity[small as usize];
        self.boundary[big as usize] |= self.boundary[small as usize];
        let moved = std::mem::take(&mut self.members[small as usize]);
        self.members[big as usize].extend(moved);
    }

    fn is_active(&self, root: u32) -> bool {
        self.parity[root as usize] && (!self.boundary[root as usize] || self.mutation == Mutation::IgnoreBoundary)
    }

    fn weight(&self, e: usize) -> f64 {
        if self.mutation == Mutation::Unweighted {
            1.0
        } else {
            self.g.edges[e].weight
        }
    }

    /// Decode one shot given the fired detector indices. Returns the predicted
    /// observable flip mask.
    pub fn decode(&mut self, fired: &[u32]) -> u64 {
        self.decode_with_correction(fired).0
    }

    /// Like [`decode`](Self::decode) but also returns the correction edge indices.
    pub fn decode_with_correction(&mut self, fired: &[u32]) -> (u64, Vec<u32>) {
        self.decode_impl(fired, None)
    }

    /// Decode one shot and record every growth round, merge, boundary hit and
    /// the peeling result (for step-by-step visualisation). Same algorithm and
    /// same answer as [`decode`](Self::decode).
    pub fn decode_traced(&mut self, fired: &[u32]) -> DecodeTrace {
        let mut t = DecodeTrace { fired: fired.to_vec(), ..Default::default() };
        let (obs, corr) = self.decode_impl(fired, Some(&mut t));
        t.correction = corr;
        t.prediction = obs;
        t
    }

    fn decode_impl(&mut self, fired: &[u32], mut trace: Option<&mut DecodeTrace>) -> (u64, Vec<u32>) {
        self.reset();
        for &d in fired {
            if (d as usize) < self.g.num_nodes {
                self.touch_node(d);
                self.defect[d as usize] ^= true;
                self.parity[d as usize] ^= true;
            }
        }
        // ---- growth ----
        let mut active: Vec<u32> = Vec::new();
        let mut frontier: Vec<(u32, u32)> = Vec::new(); // (edge, rate)
        let mut newly: Vec<u32> = Vec::new();
        loop {
            active.clear();
            for i in 0..self.touched_nodes.len() {
                let v = self.touched_nodes[i];
                let r = self.find(v);
                if r == v && self.is_active(r) {
                    active.push(r);
                }
            }
            if active.is_empty() {
                break;
            }
            // frontier edges with their growth rate (number of endpoints in active clusters)
            frontier.clear();
            for &r in &active {
                for k in 0..self.members[r as usize].len() {
                    let v = self.members[r as usize][k];
                    for j in 0..self.g.adj[v as usize].len() {
                        let e = self.g.adj[v as usize][j];
                        if !self.grown[e as usize] {
                            frontier.push((e, 1));
                        }
                    }
                }
            }
            frontier.sort_unstable();
            // collapse duplicates: an edge seen from both ends grows at rate 2
            let mut merged: Vec<(u32, u32)> = Vec::with_capacity(frontier.len());
            for &(e, r) in frontier.iter() {
                match merged.last_mut() {
                    Some(last) if last.0 == e => last.1 += r,
                    _ => merged.push((e, r)),
                }
            }
            if merged.is_empty() {
                break; // nothing left to grow (only reachable when every edge is grown)
            }
            let mut dt = f64::INFINITY;
            for &(e, r) in &merged {
                let rem = self.weight(e as usize) - self.growth[e as usize];
                dt = dt.min(rem / r as f64);
            }
            let dt = dt.max(0.0);
            newly.clear();
            for &(e, r) in &merged {
                self.touch_edge(e);
                let w = self.weight(e as usize);
                self.growth[e as usize] += dt * r as f64;
                if self.growth[e as usize] >= w * (1.0 - 1e-12) {
                    self.growth[e as usize] = w;
                    self.grown[e as usize] = true;
                    newly.push(e);
                }
            }
            let mut step = trace.as_ref().map(|_| GrowthStep {
                dt,
                active_roots: active.clone(),
                edges: merged.iter().map(|&(e, _)| (e, self.growth[e as usize], self.weight(e as usize))).collect(),
                newly_grown: newly.clone(),
                ..Default::default()
            });
            for i in 0..newly.len() {
                let ed = &self.g.edges[newly[i] as usize];
                let (u, v) = (ed.u, ed.v);
                self.touch_node(u);
                if v == BOUNDARY {
                    let r = self.find(u);
                    self.boundary[r as usize] = true;
                    if let Some(st) = step.as_mut() {
                        st.boundary_hits.push(u);
                    }
                } else {
                    self.touch_node(v);
                    if let Some(st) = step.as_mut() {
                        if self.find(u) != self.find(v) {
                            st.merges.push((u, v));
                        }
                    }
                    self.union(u, v);
                }
            }
            if let (Some(t), Some(mut st)) = (trace.as_mut(), step) {
                for i in 0..self.touched_nodes.len() {
                    let v = self.touched_nodes[i];
                    let r = self.find(v);
                    st.cluster_of.push((v, r));
                }
                t.steps.push(st);
            }
        }
        // ---- peeling ----
        let mut obs = 0u64;
        let mut correction = Vec::new();
        let roots: Vec<u32> = {
            let mut rs = Vec::new();
            for i in 0..self.touched_nodes.len() {
                let v = self.touched_nodes[i];
                if self.find(v) == v && self.members[v as usize].len() > 1 || (self.find(v) == v && self.defect[v as usize]) {
                    rs.push(v);
                }
            }
            rs
        };
        let mut order: Vec<u32> = Vec::new();
        let mut parent_edge: Vec<(u32, u32)> = Vec::new(); // (node, edge into it from parent)
        for r in roots {
            let members = self.members[r as usize].clone();
            if !members.iter().any(|&v| self.defect[v as usize]) {
                continue;
            }
            order.clear();
            parent_edge.clear();
            // Minimum-weight spanning tree of the grown edges (Prim). If the
            // cluster touches the boundary, the virtual boundary is the root and
            // every grown boundary edge is a candidate tree edge.
            let mut visited: std::collections::HashSet<u32> = std::collections::HashSet::new();
            let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, u32, u32)>> = std::collections::BinaryHeap::new();
            let key = |w: f64| w.to_bits(); // weights are positive: bit order == numeric order
            if self.boundary[r as usize] {
                for &v in &members {
                    for &e in &self.g.adj[v as usize] {
                        let ed = &self.g.edges[e as usize];
                        if self.grown[e as usize] && ed.v == BOUNDARY {
                            heap.push(std::cmp::Reverse((key(ed.weight), e, v)));
                        }
                    }
                }
            } else {
                let start = members[0];
                heap.push(std::cmp::Reverse((0, u32::MAX, start)));
            }
            while let Some(std::cmp::Reverse((_, e, v))) = heap.pop() {
                if !visited.insert(v) {
                    continue;
                }
                order.push(v);
                parent_edge.push((v, e));
                for &f in &self.g.adj[v as usize] {
                    if !self.grown[f as usize] {
                        continue;
                    }
                    let ed = &self.g.edges[f as usize];
                    if ed.v == BOUNDARY {
                        continue;
                    }
                    let w = if ed.u == v { ed.v } else { ed.u };
                    if !visited.contains(&w) {
                        heap.push(std::cmp::Reverse((key(ed.weight), f, w)));
                    }
                }
            }
            // parent node lookup
            for idx in (0..order.len()).rev() {
                let (v, e) = parent_edge[idx];
                if !self.defect[v as usize] || e == u32::MAX {
                    continue;
                }
                let ed = &self.g.edges[e as usize];
                obs ^= ed.obs;
                correction.push(e);
                self.defect[v as usize] = false;
                if ed.v != BOUNDARY && self.mutation != Mutation::SkipParentFlip {
                    let p = if ed.u == v { ed.v } else { ed.u };
                    self.defect[p as usize] ^= true;
                }
            }
        }
        (obs, correction)
    }

    /// Decode shot-major b8-packed detection events (`ceil(num_detectors/8)`
    /// bytes per shot, as Stim writes them). Returns one mask per shot.
    pub fn decode_b8(&mut self, data: &[u8], num_shots: usize) -> Vec<u64> {
        let bps = self.g.num_nodes.div_ceil(8);
        let mut out = Vec::with_capacity(num_shots);
        let mut fired = Vec::new();
        for s in 0..num_shots {
            fired.clear();
            let row = &data[s * bps..(s + 1) * bps];
            for (k, &b) in row.iter().enumerate() {
                let mut b = b;
                while b != 0 {
                    let t = b.trailing_zeros();
                    b &= b - 1;
                    fired.push(k as u32 * 8 + t);
                }
            }
            out.push(self.decode(&fired));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repetition-code line: nodes 0..n-1, edges between neighbours, boundary at both ends.
    fn line(n: u32, p: f64) -> DecodingGraph {
        let mut g = DecodingGraph::new(n as usize, 1);
        g.add_edge(0, None, p, 1); // left boundary edge carries the observable
        for i in 0..n - 1 {
            g.add_edge(i, Some(i + 1), p, 0);
        }
        g.add_edge(n - 1, None, p, 0);
        g
    }

    #[test]
    fn single_errors_on_a_line() {
        let mut d = UnionFindDecoder::new(line(6, 0.01));
        assert_eq!(d.decode(&[]), 0);
        assert_eq!(d.decode(&[0]), 1); // left boundary edge
        assert_eq!(d.decode(&[5]), 0);
        assert_eq!(d.decode(&[2, 3]), 0);
        assert_eq!(d.decode(&[0, 1]), 0);
    }

    #[test]
    fn weights_change_the_answer() {
        // Defect on node 1 of a 3-node line: left path (2 edges) vs right (2 edges).
        // Make the left boundary edge very unlikely -> correction goes right.
        let mut g = DecodingGraph::new(3, 1);
        g.add_edge(0, None, 1e-6, 1);
        g.add_edge(0, Some(1), 0.1, 0);
        g.add_edge(1, Some(2), 0.1, 0);
        g.add_edge(2, None, 0.1, 0);
        let mut d = UnionFindDecoder::new(g.clone());
        assert_eq!(d.decode(&[1]), 0);
        g.edges[0].p = 0.3;
        g.edges[0].weight = weight_of(0.3);
        g.edges[3].p = 1e-6;
        g.edges[3].weight = weight_of(1e-6);
        let mut d = UnionFindDecoder::new(g);
        assert_eq!(d.decode(&[1]), 1);
    }

    #[test]
    fn merging_parallel_edges() {
        let mut g = DecodingGraph::new(2, 1);
        g.add_edge(0, Some(1), 0.1, 0);
        g.add_edge(1, Some(0), 0.1, 0);
        assert_eq!(g.edges.len(), 1);
        assert!((g.edges[0].p - 0.18).abs() < 1e-12);
    }

    #[test]
    fn traced_decode_matches_plain_decode() {
        let mut d = UnionFindDecoder::new(line(9, 0.05));
        for fired in [vec![], vec![0], vec![4], vec![1, 4, 7], vec![0, 8], vec![2, 3, 6]] {
            let plain = d.decode_with_correction(&fired);
            let t = d.decode_traced(&fired);
            assert_eq!((t.prediction, t.correction.clone()), plain);
            assert_eq!(t.fired, fired);
            // growth is monotone and bounded by the weight; every merge/boundary
            // hit happens on a newly grown edge
            for st in &t.steps {
                assert!(st.dt >= 0.0);
                for &(_, g, w) in &st.edges {
                    assert!(g <= w + 1e-12 && g >= 0.0);
                }
            }
            if fired.is_empty() {
                assert!(t.steps.is_empty());
            } else {
                assert!(!t.steps.is_empty());
            }
        }
        // single defect next to the left boundary: one round, cluster hits boundary
        let t = d.decode_traced(&[0]);
        assert_eq!(t.prediction, 1);
        assert!(t.steps.iter().any(|s| s.boundary_hits.contains(&0)));
        // two adjacent defects: they merge, no boundary
        let t = d.decode_traced(&[3, 4]);
        assert!(t.steps.iter().any(|s| s.merges.iter().any(|&(a, b)| (a, b) == (3, 4) || (a, b) == (4, 3))));
        assert_eq!(t.correction.len(), 1);
        let j = t.to_json();
        assert!(j.starts_with("{\"fired\":[3,4],\"steps\":[{\"dt\":"));
        assert!(j.ends_with(",\"prediction\":0}"));
    }

    #[test]
    fn graph_json_shape() {
        let g = line(3, 0.1);
        let j = g.to_json(&[vec![0.0, 1.0], vec![2.0, 1.0], vec![4.0, 1.0]]);
        assert!(j.starts_with("{\"num_nodes\":3,\"num_observables\":1,\"coords\":[[0,1],[2,1],[4,1]],\"edges\":[{\"u\":0,\"v\":-1,"));
        assert_eq!(j.matches("\"u\":").count(), g.edges.len());
    }

    #[test]
    fn reuse_is_clean() {
        let mut d = UnionFindDecoder::new(line(9, 0.05));
        let a = d.decode(&[1, 4, 7]);
        let _ = d.decode(&[0, 8]);
        assert_eq!(d.decode(&[1, 4, 7]), a);
    }
}
