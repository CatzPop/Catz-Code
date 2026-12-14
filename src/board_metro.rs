// Dev board "metro" layout, pure part: from `(step id, needs)` build a column and row per step, a line path per need, hit rects and
// the total size. No painting, no IO, no locks (look: mockups/board-deps-2.html #1 "Metro"). The painter adds its scroll offset
// (long boards scroll sideways: `Metro::size` is the content size).
//
// Column = 0 for a step without needs, else 1 + the deepest need's column (`build_parts`: the same inside each part of the time line,
// done / now / next / later, the parts side by side). Rows (the part that takes care):
//  * a chain stays on one row: a step takes the (lower) median row of its needs when that cell is free;
//  * steps that lead on (the "trunk") are placed first, siblings centred on the parent's row; dead-end steps and roots that only
//    feed dead ends are placed after, on their need's row when free, else below the trunk's band, so the chains stay in the middle;
//  * a need that skips columns runs on a row that is free in every column it passes (it changes row inside a gap between columns),
//    and no later station takes a row a line already runs through, so no line goes through a station;
//  * a line is straight on a row, or one bend: horizontal, a 45-degree run inside one gap between two columns, horizontal. When the
//    height to cover is more than the gap is wide the run is steeper (never wider than the gap).
// Bad input never panics: unknown ids, self-needs and cycle-closing needs are dropped and listed in `Metro::bad`.
#![allow(dead_code)]
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::HashMap;

/// Room kept between a line (3 to 4.5 wide) and a name / chip band.
const LINE_PAD: f32 = 3.0;

/// Geometry in content-space points. Station centres sit on a grid: `x0 + col * col_w`, `y0 + row * row_h`.
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    pub col_w: f32,
    pub row_h: f32,
    pub x0: f32,
    pub y0: f32,
    /// Half size of the ring; other stations' rings are what a line must not touch.
    pub ring: f32,
    /// Click rect (ring + name above + action below).
    pub hit_w: f32,
    pub hit_h: f32,
    /// Clear space between a ring and where a bend may start/end.
    pub margin: f32,
    /// Name band above a station: `label_gap` above its centre up to `label_gap + label_h`; the action / "waits on" band below
    /// mirrors it (`label_gap` .. `label_gap + below_h`). Two stacked rows (`row_h` apart) must not touch: `label_gap * 2 + label_h + below_h <= row_h`.
    pub label_gap: f32,
    pub label_h: f32,
    pub below_h: f32,
    /// Narrowest a name / chip band is cut to; clear of lines above that (see `Node::label_w`).
    pub min_label: f32,
}
impl Default for Geom {
    fn default() -> Self { Geom { col_w: 185.0, row_h: 56.0, x0: 90.0, y0: 34.0, ring: 14.0, hit_w: 172.0, hit_h: 54.0, margin: 36.0, label_gap: 11.0, label_h: 16.0, below_h: 16.0, min_label: 60.0 } }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: u32,
    pub col: usize,
    pub row: usize,
    pub center: Pos2,
    pub ring: Rect,
    pub hit: Rect,
    /// Widest centred name that touches no line (<= `hit_w`; never under `min_label`).
    pub label_w: f32,
    /// Same for the action / "waits on" chips under the ring.
    pub below_w: f32,
}

/// One need: the line from `from` (the needed step) to `to` (the step that needs it). `path` runs centre to centre.
#[derive(Clone, Debug)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub path: Vec<Pos2>,
}

#[derive(Clone, Debug, Default)]
pub struct Metro {
    /// Same order as the input list (first of a duplicated id wins).
    pub nodes: Vec<Node>,
    /// Input order of the steps, then the order of their needs.
    pub edges: Vec<Edge>,
    pub size: Vec2,
    /// `(step, need)` pairs that were dropped: unknown id, a step needing itself, or closing a cycle.
    pub bad: Vec<(u32, u32)>,
    /// `(part, first column, last column)` of each part that has a step, left to right (`build_parts`; one part 0 from `build`).
    pub parts: Vec<(u8, usize, usize)>,
}

impl Metro {
    pub fn node(&self, id: u32) -> Option<&Node> { self.nodes.iter().find(|n| n.id == id) }
    pub fn edge(&self, from: u32, to: u32) -> Option<&Edge> { self.edges.iter().find(|e| e.from == from && e.to == to) }
    /// Step whose click rect holds `p` (content-space).
    pub fn hit_test(&self, p: Pos2) -> Option<u32> { self.nodes.iter().find(|n| n.hit.contains(p)).map(|n| n.id) }
    /// `(from, to, station)` for every line that touches a station other than its own two ends. Empty = good.
    pub fn lines_through_stations(&self) -> Vec<(u32, u32, u32)> {
        let mut out = vec![];
        for e in &self.edges {
            for n in &self.nodes {
                if n.id == e.from || n.id == e.to { continue; }
                if e.path.windows(2).any(|w| seg_hits_rect(w[0], w[1], n.ring)) { out.push((e.from, e.to, n.id)); }
            }
        }
        out
    }
    /// Rect of the name band of `n` at width `w`, and of the band under the ring.
    pub fn label_rect(n: &Node, w: f32, g: &Geom) -> Rect { Rect::from_min_max(pos2(n.center.x - w / 2.0, n.center.y - g.label_gap - g.label_h), pos2(n.center.x + w / 2.0, n.center.y - g.label_gap)) }
    pub fn below_rect(n: &Node, w: f32, g: &Geom) -> Rect { Rect::from_min_max(pos2(n.center.x - w / 2.0, n.center.y + g.label_gap), pos2(n.center.x + w / 2.0, n.center.y + g.label_gap + g.below_h)) }
    /// `(station, from, to)` for every line that runs through the name band or the chip band of a station (at the widths the
    /// painter uses). Empty = good.
    pub fn labels_on_lines(&self, g: &Geom) -> Vec<(u32, u32, u32)> {
        let mut out = vec![];
        for n in &self.nodes {
            for r in [Self::label_rect(n, n.label_w, g), Self::below_rect(n, n.below_w, g)] {
                for e in &self.edges { if e.path.windows(2).any(|w| seg_hits_rect(w[0], w[1], r.expand(LINE_PAD))) { out.push((n.id, e.from, e.to)); } }
            }
        }
        out
    }
    /// How many times two lines properly cross (touching at a shared station or running along each other is not a crossing).
    pub fn crossings(&self) -> usize {
        let mut n = 0;
        for (i, a) in self.edges.iter().enumerate() {
            for b in &self.edges[i + 1..] {
                for s in a.path.windows(2) { for t in b.path.windows(2) { if segs_cross(s[0], s[1], t[0], t[1]) { n += 1; } } }
            }
        }
        n
    }
}

struct Place<'a> {
    col: &'a [usize],
    needs: &'a [Vec<usize>],
    row: Vec<Option<i32>>,
    /// Station cells.
    st: HashMap<(usize, i32), usize>,
    /// Cells a line runs through, with the `(from, to)` steps of that line.
    blk: HashMap<(usize, i32), Vec<(usize, usize)>>,
    /// Gap (between column g and g+1) in which the line of a need changes row.
    gap: HashMap<(usize, usize), usize>,
    maxrow: Option<i32>,
}

impl Place<'_> {
    fn free_for(&self, c: usize, r: i32, from: usize, to: usize) -> bool {
        !self.st.contains_key(&(c, r)) && self.blk.get(&(c, r)).is_none_or(|v| v.iter().all(|&(a, b)| a == from || b == to))
    }
    /// Gap in which need `n` of step `s` (at row `r`) can change row, preferring the one nearest `s`; None = no clear way.
    fn route(&self, n: usize, s: usize, r: i32) -> Option<usize> {
        let (cn, cs) = (self.col[n], self.col[s]);
        let rn = self.row[n]?;
        if cs == cn + 1 { return Some(cn); }
        if rn == r { return (cn + 1..cs).all(|k| self.free_for(k, r, n, s)).then_some(cs - 1); }
        (cn..cs).rev().find(|&g| (cn + 1..=g).all(|k| self.free_for(k, rn, n, s)) && (g + 1..cs).all(|k| self.free_for(k, r, n, s)))
    }
    fn valid(&self, s: usize, r: i32) -> bool {
        let c = self.col[s];
        !self.st.contains_key(&(c, r)) && !self.blk.contains_key(&(c, r)) && self.needs[s].iter().all(|&n| self.route(n, s, r).is_some())
    }
    /// Nearest valid row to `ideal`, down first on a tie.
    fn pick(&self, s: usize, ideal: i32) -> i32 {
        for d in 0..4000 {
            for r in [ideal + d, ideal - d] { if self.valid(s, r) { return r; } }
        }
        ideal
    }
    /// First valid row at or below `start`.
    fn pick_from(&self, s: usize, start: i32) -> i32 { (start..start + 4000).find(|&r| self.valid(s, r)).unwrap_or(start) }
    fn commit(&mut self, s: usize, r: i32) {
        let cs = self.col[s];
        self.row[s] = Some(r);
        self.st.insert((cs, r), s);
        self.maxrow = Some(self.maxrow.map_or(r, |m| m.max(r)));
        for n in self.needs[s].clone() {
            let g = self.route(n, s, r).unwrap_or(self.col[n]);
            self.gap.insert((n, s), g);
            let (cn, rn) = (self.col[n], self.row[n].unwrap_or(r));
            let mut cells = vec![];
            if rn == r { cells.extend((cn + 1..cs).map(|k| (k, r))); } else {
                cells.extend((cn + 1..=g).map(|k| (k, rn)));
                cells.extend((g + 1..cs).map(|k| (k, r)));
            }
            for c in cells { self.blk.entry(c).or_default().push((n, s)); }
        }
    }
    /// A root is placed when the first step that needs it is: on a fresh row below everything so far.
    fn ensure(&mut self, n: usize) {
        if self.row[n].is_none() {
            let r = self.maxrow.map_or(0, |m| m + 1);
            self.commit(n, r);
        }
    }
    /// Lower median of the needs' rows.
    fn med(&self, s: usize) -> i32 {
        let mut v: Vec<i32> = self.needs[s].iter().filter_map(|&n| self.row[n]).collect();
        v.sort();
        v[(v.len() - 1) / 2]
    }
}

fn visit(i: usize, needs: &mut [Vec<usize>], state: &mut [u8], order: &mut Vec<usize>, ids: &[u32], bad: &mut Vec<(u32, u32)>) {
    state[i] = 1;
    let mut keep = vec![];
    for j in needs[i].clone() {
        if state[j] == 1 { bad.push((ids[i], ids[j])); continue; }
        if state[j] == 0 { visit(j, needs, state, order, ids, bad); }
        keep.push(j);
    }
    needs[i] = keep;
    state[i] = 2;
    order.push(i);
}

pub fn build(steps: &[(u32, Vec<u32>)], g: &Geom) -> Metro { build_parts(steps, &|_| 0, g) }

/// The timeline map: `part(id)` puts each step in a part of the time line (0 done, 1 now, 2 next, 3 later); the parts run left to
/// right, each over its own columns (`Metro::parts`), and inside a part a step still sits right of what it needs. A step that needs
/// a step of a later part moves into that part (lines always run left to right).
pub fn build_parts(steps: &[(u32, Vec<u32>)], part: &dyn Fn(u32) -> u8, g: &Geom) -> Metro {
    let mut ids: Vec<u32> = vec![];
    let mut idx: HashMap<u32, usize> = HashMap::new();
    let mut raw: Vec<&Vec<u32>> = vec![];
    for (id, nd) in steps {
        if idx.contains_key(id) { continue; }
        idx.insert(*id, ids.len());
        ids.push(*id);
        raw.push(nd);
    }
    let n = ids.len();
    if n == 0 { return Metro::default(); }
    let mut bad = vec![];
    let mut needs: Vec<Vec<usize>> = vec![vec![]; n];
    for i in 0..n {
        for &nd in raw[i] {
            match idx.get(&nd) {
                Some(&j) if j != i => { if !needs[i].contains(&j) { needs[i].push(j); } }
                _ => bad.push((ids[i], nd)),
            }
        }
    }
    let (mut state, mut order) = (vec![0u8; n], vec![]);
    for i in 0..n { if state[i] == 0 { visit(i, &mut needs, &mut state, &mut order, &ids, &mut bad); } }
    // `order` lists needs before the steps that need them. Part = own part, or a later one a need is in.
    let mut ph = vec![0u8; n];
    for &i in &order { ph[i] = needs[i].iter().map(|&j| ph[j]).fold(part(ids[i]), u8::max); }
    // Columns: part by part, each starting right of the one before; inside a part, 1 + the deepest need of the same part.
    let mut col = vec![0usize; n];
    let mut parts: Vec<(u8, usize, usize)> = vec![];
    let mut start = 0usize;
    for p in ph.iter().copied().collect::<std::collections::BTreeSet<u8>>() {
        let mut last = start;
        for &i in order.iter().filter(|&&i| ph[i] == p) {
            col[i] = needs[i].iter().map(|&j| col[j] + 1).fold(start, usize::max);
            last = last.max(col[i]);
        }
        parts.push((p, start, last));
        start = last + 1;
    }
    let mut deps: Vec<Vec<usize>> = vec![vec![]; n];
    for i in 0..n { for &j in &needs[i] { deps[j].push(i); } }
    // Trunk = a step the board goes on through; not a dead end, not a root that only feeds dead ends.
    let trunk: Vec<bool> = (0..n).map(|i| !deps[i].is_empty() && !(needs[i].is_empty() && deps[i].iter().all(|&d| deps[d].is_empty()))).collect();
    let maxc = *col.iter().max().unwrap_or(&0);

    let mut p = Place { col: &col, needs: &needs, row: vec![None; n], st: HashMap::new(), blk: HashMap::new(), gap: HashMap::new(), maxrow: None };
    // Phase 1: the trunk, column by column; siblings with the same wish are centred on it.
    for c in 1..=maxc {
        let here: Vec<usize> = (0..n).filter(|&i| col[i] == c && trunk[i] && !needs[i].is_empty()).collect();
        for &s in &here { for nd in needs[s].clone() { p.ensure(nd); } }
        let mut v: Vec<(i32, usize)> = here.iter().map(|&s| (p.med(s), s)).collect();
        v.sort();
        let mut i = 0;
        while i < v.len() {
            let d = v[i].0;
            let mut j = i;
            while j < v.len() && v[j].0 == d { j += 1; }
            let k = (j - i) as i32;
            for (t, &(_, s)) in v[i..j].iter().enumerate() {
                let r = p.pick(s, d - (k - 1) / 2 + t as i32);
                p.commit(s, r);
            }
            i = j;
        }
    }
    // Phase 2: everything else, in column order: on the need's row when free, else below the trunk's band.
    let band = (0..n).filter(|&i| trunk[i]).filter_map(|i| p.row[i]).max();
    let mut rest: Vec<usize> = (0..n).filter(|&i| p.row[i].is_none() && !needs[i].is_empty()).collect();
    rest.sort_by_key(|&i| (col[i], i));
    for s in rest {
        for nd in needs[s].clone() { p.ensure(nd); }
        let d = p.med(s);
        let r = if p.valid(s, d) { d } else {
            match band { Some(b) => p.pick_from(s, (b + 1).max(d)), None => p.pick(s, d) }
        };
        p.commit(s, r);
    }
    for i in 0..n { p.ensure(i); }

    let rows: Vec<i32> = p.row.iter().map(|r| r.unwrap_or(0)).collect();
    let top = *rows.iter().min().unwrap_or(&0);
    let rows: Vec<usize> = rows.iter().map(|r| (r - top) as usize).collect();
    let maxr = *rows.iter().max().unwrap_or(&0);
    let gap = p.gap.clone();

    let cx = |c: usize| g.x0 + c as f32 * g.col_w;
    let cy = |r: usize| g.y0 + r as f32 * g.row_h;
    let nodes: Vec<Node> = (0..n).map(|i| {
        let center = pos2(cx(col[i]), cy(rows[i]));
        Node { id: ids[i], col: col[i], row: rows[i], center, ring: Rect::from_center_size(center, vec2(g.ring * 2.0, g.ring * 2.0)), hit: Rect::from_center_size(center, vec2(g.hit_w, g.hit_h)), label_w: g.hit_w, below_w: g.hit_w }
    }).collect();
    let avail = (g.col_w - 2.0 * g.margin).max(1.0);
    let mut edges = vec![];
    for s in 0..n {
        for &nd in &needs[s] {
            let (a, z) = (nodes[nd].center, nodes[s].center);
            let gp = gap.get(&(nd, s)).copied().unwrap_or(col[nd]);
            let path = if a.y == z.y { vec![a, z] } else {
                let x1 = cx(gp + 1) - g.margin;
                let x0 = x1 - (z.y - a.y).abs().min(avail);
                vec![a, pos2(x0, a.y), pos2(x1, z.y), z]
            };
            edges.push(Edge { from: ids[nd], to: ids[s], path });
        }
    }
    // Names and chips shrink (the painter cuts the text) until no line touches their band.
    let mut nodes = nodes;
    let clear = |r: &dyn Fn(f32) -> Rect| { let mut w = g.hit_w; while w > g.min_label && edges.iter().any(|e| e.path.windows(2).any(|s| seg_hits_rect(s[0], s[1], r(w).expand(LINE_PAD)))) { w -= 4.0; } w.max(g.min_label) };
    for nd in nodes.iter_mut() {
        let c = nd.clone();
        nd.label_w = clear(&|w| Metro::label_rect(&c, w, g));
        nd.below_w = clear(&|w| Metro::below_rect(&c, w, g));
    }
    let size = vec2(2.0 * g.x0 + maxc as f32 * g.col_w, 2.0 * g.y0 + maxr as f32 * g.row_h);
    Metro { nodes, edges, size, bad, parts }
}

/// Drops every need that another need of the same step already leads to (3 -> 5 -> 9 makes "9 needs 3" a repeat), so a board on the
/// plain stage rule (a step needs every step before its stage) draws as chains. Unknown ids are kept so `build` reports them.
pub fn reduce(steps: &[(u32, Vec<u32>)]) -> Vec<(u32, Vec<u32>)> {
    let map: HashMap<u32, &Vec<u32>> = steps.iter().map(|(i, n)| (*i, n)).collect();
    // Everything `id` needs, directly or not (a cycle can't loop: each id is visited once).
    let up = |id: u32| {
        let mut seen: std::collections::HashSet<u32> = Default::default();
        let mut todo: Vec<u32> = map.get(&id).map(|n| n.to_vec()).unwrap_or_default();
        while let Some(x) = todo.pop() { if seen.insert(x) { if let Some(n) = map.get(&x) { todo.extend(n.iter().copied()); } } }
        seen
    };
    let ups: HashMap<u32, std::collections::HashSet<u32>> = steps.iter().map(|(i, _)| (*i, up(*i))).collect();
    steps.iter().map(|(id, needs)| {
        let keep = needs.iter().copied().filter(|n| !needs.iter().any(|m| m != n && m != id && ups.get(m).is_some_and(|u| u.contains(n) && !ups.get(n).is_some_and(|un| un.contains(m))))).collect();
        (*id, keep)
    }).collect()
}

/// Segment `a`-`b` touches rect `r` (Liang-Barsky).
fn seg_hits_rect(a: Pos2, b: Pos2, r: Rect) -> bool {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    let d = b - a;
    for (p, q) in [(-d.x, a.x - r.min.x), (d.x, r.max.x - a.x), (-d.y, a.y - r.min.y), (d.y, r.max.y - a.y)] {
        if p == 0.0 { if q < 0.0 { return false; } } else {
            let t = q / p;
            if p < 0.0 { if t > t1 { return false; } t0 = t0.max(t); } else { if t < t0 { return false; } t1 = t1.min(t); }
        }
    }
    true
}

fn segs_cross(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    let o = |p: Pos2, q: Pos2, r: Pos2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
    let e = 1e-3;
    ((d1 > e && d2 < -e) || (d1 < -e && d2 > e)) && ((d3 > e && d4 < -e) || (d3 < -e && d4 > e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mockup() -> Vec<(u32, Vec<u32>)> {
        vec![(1, vec![]), (2, vec![]), (3, vec![1]), (4, vec![3]), (5, vec![3]), (6, vec![3]), (7, vec![3]), (8, vec![1]), (9, vec![4, 5, 7]), (10, vec![2]), (11, vec![9])]
    }
    fn cr(m: &Metro, id: u32) -> (usize, usize) { let n = m.node(id).unwrap(); (n.col, n.row) }

    #[test]
    fn mockup_graph_matches_the_mockup() {
        let m = build(&mockup(), &Geom::default());
        // mockup: depth = column, row = {1:1,3:1,5:1,9:1,11:1,4:0,7:2,8:3,6:3,2:4,10:4}
        let want = [(1, 0, 1), (2, 0, 4), (3, 1, 1), (8, 1, 3), (10, 1, 4), (4, 2, 0), (5, 2, 1), (7, 2, 2), (6, 2, 3), (9, 3, 1), (11, 4, 1)];
        for (id, c, r) in want { assert_eq!(cr(&m, id), (c, r), "step {id}"); }
        assert!(m.bad.is_empty());
        assert_eq!(m.edges.len(), 11);
    }

    #[test]
    fn mockup_graph_has_no_line_through_a_station_and_no_crossing() {
        let m = build(&mockup(), &Geom::default());
        assert_eq!(m.lines_through_stations(), vec![]);
        assert_eq!(m.crossings(), 0);
        // every bend is 45 degrees (all heights fit in a gap) and every path is horizontal / one diagonal / horizontal
        for e in &m.edges {
            assert!(e.path.len() == 2 || e.path.len() == 4);
            if e.path.len() == 4 { assert!(((e.path[2].x - e.path[1].x) - (e.path[2].y - e.path[1].y).abs()).abs() < 0.01, "{}->{}", e.from, e.to); }
        }
        // the chain 1-3-5-9-11 is one straight line
        for (a, b) in [(1, 3), (3, 5), (5, 9), (9, 11)] { assert_eq!(m.edge(a, b).unwrap().path.len(), 2); }
        assert_eq!(m.nodes.len(), 11);
        let n11 = m.node(11).unwrap();
        assert!(m.size.x > n11.center.x && m.size.y > m.node(10).unwrap().center.y);
    }

    #[test]
    fn stage_rule_board_without_needs() {
        // stages [1,2] [3,4,5] [6]: every step needs the whole stage before it
        let steps = vec![(1, vec![]), (2, vec![]), (3, vec![1, 2]), (4, vec![1, 2]), (5, vec![1, 2]), (6, vec![3, 4, 5])];
        let m = build(&steps, &Geom::default());
        for (id, c) in [(1, 0), (2, 0), (3, 1), (4, 1), (5, 1), (6, 2)] { assert_eq!(cr(&m, id).0, c, "step {id}"); }
        // one station per cell, and no line through a station
        let mut cells: Vec<(usize, usize)> = m.nodes.iter().map(|n| (n.col, n.row)).collect();
        cells.sort();
        cells.dedup();
        assert_eq!(cells.len(), 6);
        assert_eq!(m.lines_through_stations(), vec![]);
        assert_eq!(m.edges.len(), 6 + 3);
        // a board with no needs at all: one column, one station per row, no lines
        let flat = build(&[(1, vec![]), (2, vec![]), (3, vec![])], &Geom::default());
        assert!(flat.edges.is_empty());
        assert!(flat.nodes.iter().all(|n| n.col == 0));
        let mut rows: Vec<usize> = flat.nodes.iter().map(|n| n.row).collect();
        rows.sort();
        assert_eq!(rows, vec![0, 1, 2]);
    }

    #[test]
    fn a_need_that_skips_columns_avoids_stations() {
        // 1 -> 2 -> 3 on a row, 4 needs 1 and 3: the 1->4 line must not run through 2 or 3
        let steps = vec![(1, vec![]), (2, vec![1]), (3, vec![2]), (4, vec![1, 3])];
        let m = build(&steps, &Geom::default());
        assert_eq!(cr(&m, 4).0, 3);
        assert_eq!(m.lines_through_stations(), vec![]);
        // chain stays on one row
        assert_eq!(cr(&m, 1).1, cr(&m, 2).1);
        assert_eq!(cr(&m, 2).1, cr(&m, 3).1);
        // a later station never lands on a row a line runs through: 5 (column 1) next to the chain
        let steps = vec![(1, vec![]), (2, vec![1]), (3, vec![2]), (4, vec![1, 3]), (5, vec![1]), (6, vec![5, 4])];
        let m = build(&steps, &Geom::default());
        assert_eq!(m.lines_through_stations(), vec![]);
    }

    #[test]
    fn steep_when_the_gap_is_too_narrow_and_scrolls_sideways() {
        // one step needed by many leaves: far rows need a steeper run, still inside the gap
        let mut steps = vec![(1, vec![]), (2, vec![1])];
        for i in 3..12 { steps.push((i, vec![2])); }
        steps.push((12, vec![3]));
        let g = Geom::default();
        let m = build(&steps, &g);
        assert_eq!(m.lines_through_stations(), vec![]);
        for e in &m.edges {
            let (lo, hi) = (e.from, e.to);
            let (a, z) = (m.node(lo).unwrap().center, m.node(hi).unwrap().center);
            for p in &e.path { assert!(p.x >= a.x - 0.01 && p.x <= z.x + 0.01); }
        }
        // a deep chain gets wide
        let chain: Vec<(u32, Vec<u32>)> = (1..=20).map(|i| (i, if i == 1 { vec![] } else { vec![i - 1] })).collect();
        let m = build(&chain, &g);
        assert!(m.size.x > 19.0 * g.col_w);
        assert!(m.nodes.iter().all(|n| n.row == 0));
    }

    #[test]
    fn bad_input_never_panics() {
        let steps = vec![(1, vec![1, 9]), (2, vec![3]), (3, vec![2]), (3, vec![]), (4, vec![2, 2])];
        let m = build(&steps, &Geom::default());
        assert_eq!(m.nodes.len(), 4);
        assert!(m.bad.contains(&(1, 1)) && m.bad.contains(&(1, 9)));
        assert!(m.bad.iter().any(|&(a, b)| (a, b) == (2, 3) || (a, b) == (3, 2)));
        assert_eq!(m.lines_through_stations(), vec![]);
        assert!(build(&[], &Geom::default()).nodes.is_empty());
    }

    #[test]
    fn reduce_drops_needs_another_need_already_covers() {
        // plain stage rule: 1 | 2 | 3 -> every step needs all before it; drawn as a chain
        let r = reduce(&[(1, vec![]), (2, vec![1]), (3, vec![1, 2]), (4, vec![1, 2, 3])]);
        assert_eq!(r, vec![(1, vec![]), (2, vec![1]), (3, vec![2]), (4, vec![3])]);
        // two parallel needs stay; unknown ids and cycles survive for `build` to report
        assert_eq!(reduce(&[(1, vec![]), (2, vec![]), (3, vec![1, 2])])[2].1, vec![1, 2]);
        assert_eq!(reduce(&[(1, vec![2, 9]), (2, vec![1])]).len(), 2);
        let m = build(&reduce(&[(1, vec![]), (2, vec![1]), (3, vec![1, 2]), (4, vec![1, 2, 3])]), &Geom::default());
        assert_eq!(m.edges.len(), 3);
    }

    fn graphs() -> Vec<Vec<(u32, Vec<u32>)>> {
        let mut many = vec![(1, vec![]), (2, vec![1])];
        for i in 3..12 { many.push((i, vec![2])); }
        many.push((12, vec![3, 9]));
        let long: Vec<(u32, Vec<u32>)> = (1..=30).map(|i| (i, if i == 1 { vec![] } else { vec![i - 1] })).collect();
        vec![mockup(), vec![(1, vec![]), (2, vec![]), (3, vec![1, 2]), (4, vec![1, 2]), (5, vec![1, 2]), (6, vec![3, 4, 5])], vec![(1, vec![]), (2, vec![1]), (3, vec![2]), (4, vec![1, 3]), (5, vec![1]), (6, vec![5, 4])], many, long]
    }

    #[test]
    fn names_and_chips_sit_clear_of_lines_and_of_the_row_above_and_below() {
        let g = Geom::default();
        // two stacked rows: the name band of the lower one starts below the chip band of the upper one
        assert!(2.0 * g.label_gap + g.label_h + g.below_h <= g.row_h, "bands of stacked rows overlap");
        assert!(g.x0 >= g.hit_w / 2.0, "the leftmost name would be cut off");
        for (k, steps) in graphs().iter().enumerate() {
            let m = build(&reduce(steps), &g);
            assert_eq!(m.labels_on_lines(&g), vec![], "graph {k}");
            for n in &m.nodes { assert!(n.label_w >= g.min_label && n.label_w <= g.hit_w && n.below_w >= g.min_label && n.below_w <= g.hit_w, "graph {k} step {}", n.id); }
        }
        // a line that comes in at 45 degrees next to a station does shorten that station's name
        let m = build(&mockup(), &g);
        assert!(m.nodes.iter().any(|n| n.label_w < g.hit_w || n.below_w < g.hit_w));
        // a lone chain has no diagonal: full width everywhere
        let chain = build(&[(1, vec![]), (2, vec![1]), (3, vec![2])], &g);
        assert!(chain.nodes.iter().all(|n| n.label_w == g.hit_w && n.below_w == g.hit_w));
    }

    #[test]
    fn rows_are_56_apart_by_default() {
        let m = build(&[(1, vec![]), (2, vec![]), (3, vec![])], &Geom::default());
        let ys: Vec<f32> = m.nodes.iter().map(|n| n.center.y).collect();
        assert_eq!(ys[1] - ys[0], 56.0);
        assert_eq!(ys[2] - ys[1], 56.0);
    }

    #[test]
    fn timeline_parts_run_left_to_right() {
        // demo board: 1 2 3 done, 4-8 now, 10 next, 9 11 later (mockups/board-metro-timeline.html)
        let part = |id: u32| match id { 1..=3 => 0, 4..=8 => 1, 10 => 2, _ => 3 };
        let g = Geom::default();
        let m = build_parts(&reduce(&mockup()), &part, &g);
        for (id, c) in [(1, 0), (2, 0), (3, 1), (4, 2), (5, 2), (6, 2), (7, 2), (8, 2), (10, 3), (9, 4), (11, 5)] { assert_eq!(cr(&m, id).0, c, "step {id}"); }
        assert_eq!(m.parts, vec![(0, 0, 1), (1, 2, 2), (2, 3, 3), (3, 4, 5)]);
        assert_eq!(m.lines_through_stations(), vec![]);
        assert_eq!(m.labels_on_lines(&g), vec![]);
        for e in &m.edges { assert!(m.node(e.from).unwrap().center.x < m.node(e.to).unwrap().center.x, "{}->{}", e.from, e.to); }
        // a done step whose need isn't done moves into that need's part; a part with no step has no columns
        let m = build_parts(&[(1, vec![]), (2, vec![1])], &|id| if id == 2 { 0 } else { 3 }, &g);
        assert_eq!(m.parts, vec![(3, 0, 1)]);
        assert!(m.node(1).unwrap().center.x < m.node(2).unwrap().center.x);
        // roots that only start in a later part (no needs) never panic and get a row
        let m = build_parts(&[(1, vec![]), (2, vec![]), (3, vec![2])], &|id| id as u8 - 1, &g);
        assert_eq!(m.nodes.len(), 3);
        assert_eq!(m.lines_through_stations(), vec![]);
    }

    #[test]
    fn hit_test_finds_the_station() {
        let m = build(&mockup(), &Geom::default());
        let n = m.node(5).unwrap();
        assert_eq!(m.hit_test(n.center), Some(5));
        assert_eq!(m.hit_test(pos2(-50.0, -50.0)), None);
    }
}
