// Dev board "metro" layout, pure part: from `(step id, needs)` build a column and row per step, a line path per need, hit rects and
// the total size. No painting, no IO, no locks (look: mockups/board-deps-2.html #1 "Metro"). The painter adds its scroll offset
// (long boards scroll sideways: `Metro::size` is the content size).
//
// Column = 0 for a step without needs, else 1 + the deepest need's column (`build_parts`: the same inside each part of the time line,
// done / now / next / later, the parts side by side). Rows (the part that takes care):
//  * a chain stays on one row: a step takes the (lower) median row of its needs when that cell is free;
//  * steps that lead on (the "trunk") are placed first, siblings centred on the parent's row; dead-end steps and roots that only
//    feed dead ends are placed after, on their need's row when free, else below the trunk's band, so the chains stay in the middle;
//  * a step with no line at all comes last: the first free row under the top step of its own column;
//  * a need that skips columns runs on a row that is free in every column it passes (it changes row inside a gap between columns),
//    and no later station takes a row a line already runs through, so no line goes through a station;
//  * a station is a pill (`Geom::pill_w` x `pill_h`) centred on its cell; a line runs from the right edge of the needed step's pill to
//    the left edge of the pill that needs it: straight on a row, or along a vertical "rail" inside one gap between two columns.
//    Every line of one step that turns in the same gap shares that step's rail (one trunk with branches, not a fan of diagonals);
//    rails of different steps in one gap sit side by side.
// Bad input never panics: unknown ids, self-needs and cycle-closing needs are dropped and listed in `Metro::bad`.
#![allow(dead_code)]
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::HashMap;

/// Geometry in content-space points. Station centres sit on a grid: `x0 + col * col_w`, `y0 + row * row_h`.
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    pub col_w: f32,
    pub row_h: f32,
    pub x0: f32,
    pub y0: f32,
    /// A station's pill (ring, number, name and state word inside); it is also the click rect and what other lines must not touch.
    pub pill_w: f32,
    pub pill_h: f32,
    /// `FOLD`'s own, narrower pill; a column that holds only that one is as narrow.
    pub fold_w: f32,
}
impl Default for Geom {
    fn default() -> Self { Geom { col_w: 286.0, row_h: 40.0, x0: 132.0, y0: 20.0, pill_w: 250.0, pill_h: 28.0, fold_w: 104.0 } }
}

/// The station that stands for all folded finished steps ("3 done"); never a step's id.
pub const FOLD: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub struct Node {
    pub id: u32,
    pub col: usize,
    pub row: usize,
    pub center: Pos2,
    /// The pill: drawn there, clicked there, and no other line runs through it.
    pub hit: Rect,
}

/// One need: the line from `from` (the needed step) to `to` (the step that needs it). `path` runs from the right edge of `from`'s
/// pill to the left edge of `to`'s, every segment horizontal or vertical.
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
    /// `(left edge, width)` of each column's pills.
    pub cols: Vec<(f32, f32)>,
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
                if e.path.windows(2).any(|w| seg_hits_rect(w[0], w[1], n.hit)) { out.push((e.from, e.to, n.id)); }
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

/// `build_parts` with the pills as wide as a pane of `avail` points allows: the whole map when its pills keep a readable width, else the
/// columns up to part 2 (now and next) with the edge of what follows, else (many columns) the narrowest pill and the map scrolls.
/// Finished steps the user unfolded or clicked (part 0) come on top: they don't change the other pills' width.
pub fn build_fit(steps: &[(u32, Vec<u32>)], part: &dyn Fn(u32) -> u8, avail: f32) -> Metro {
    let (gap, margin, peek) = (44.0f32, 4.0f32, 26.0f32);
    let (min, good, max) = (250.0f32, 330.0f32, 440.0f32);
    let base = Geom { pill_h: 30.0, ..Default::default() };
    let geom = |w: f32| Geom { pill_w: w, col_w: w + gap, x0: margin + w / 2.0, ..base };
    let m = build_parts(steps, part, &geom(min));
    // The folded station's own narrow column; a clicked finished step without needs shares it and makes it a whole pill wide.
    let narrow = m.cols.iter().filter(|c| c.1 < min).count();
    let count = |to: u8| m.parts.iter().filter(|p| p.0 >= 1 && p.0 <= to).map(|p| p.2 + 1 - p.1).sum::<usize>();
    let (all, near) = (count(3), count(2));
    let folded = steps.iter().any(|s| s.0 == FOLD);
    let room = avail - 2.0 * margin - if narrow > 0 || (folded && all > 0) { base.fold_w + gap } else { 0.0 };
    let fit = |n: usize, rest: f32| (room - rest - (n as f32 - 1.0) * gap) / n as f32;
    let w = if all == 0 { fit((m.cols.len() - narrow).max(1), 0.0) }
        else if near == 0 || near == all || fit(all, 0.0) >= good { fit(all, 0.0) }
        else { fit(near, gap + peek) };
    build_parts(steps, part, &geom(w.clamp(min, max).floor()))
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
    // What is left has no line: right under its column's top station, not below the tallest column.
    let first = p.row.iter().flatten().min().copied().unwrap_or(0);
    for i in 0..n {
        if p.row[i].is_some() { continue; }
        let top = p.st.keys().filter(|k| k.0 == col[i]).map(|k| k.1).min().unwrap_or(first);
        let r = p.pick_from(i, top);
        p.commit(i, r);
    }

    let rows: Vec<i32> = p.row.iter().map(|r| r.unwrap_or(0)).collect();
    let top = *rows.iter().min().unwrap_or(&0);
    let rows: Vec<usize> = rows.iter().map(|r| (r - top) as usize).collect();
    let maxr = *rows.iter().max().unwrap_or(&0);
    let gap = p.gap.clone();

    let room = (g.col_w - g.pill_w).max(4.0);
    let mut cols: Vec<(f32, f32)> = vec![];
    for c in 0..=maxc {
        let w = if (0..n).any(|i| col[i] == c && ids[i] != FOLD) { g.pill_w } else { g.fold_w };
        cols.push((cols.last().map_or(g.x0 - g.pill_w / 2.0, |l| l.0 + l.1 + room), w));
    }
    let cy = |r: usize| g.y0 + r as f32 * g.row_h;
    let nodes: Vec<Node> = (0..n).map(|i| {
        let w = if ids[i] == FOLD { g.fold_w } else { g.pill_w };
        let center = pos2(cols[col[i]].0 + w / 2.0, cy(rows[i]));
        Node { id: ids[i], col: col[i], row: rows[i], center, hit: Rect::from_center_size(center, vec2(w, g.pill_h)) }
    }).collect();
    // Rails: one per (gap, step whose lines turn there), side by side across the gap in the order of their step's row.
    let turn = |nd: usize, s: usize| rows[nd] != rows[s];
    let gap_of = |nd: usize, s: usize| gap.get(&(nd, s)).copied().unwrap_or(col[nd]);
    let mut rails: HashMap<usize, Vec<usize>> = HashMap::new();
    for s in 0..n { for &nd in &needs[s] { if turn(nd, s) { let v = rails.entry(gap_of(nd, s)).or_default(); if !v.contains(&nd) { v.push(nd); } } } }
    for v in rails.values_mut() { v.sort_by_key(|&nd| (rows[nd], nd)); }
    let rail_x = |gp: usize, nd: usize| {
        let v = &rails[&gp];
        let k = v.iter().position(|&x| x == nd).unwrap_or(0);
        cols[gp].0 + cols[gp].1 + room * (k + 1) as f32 / (v.len() + 1) as f32
    };
    let mut edges = vec![];
    for s in 0..n {
        for &nd in &needs[s] {
            let a = pos2(nodes[nd].hit.right(), nodes[nd].center.y);
            let z = pos2(nodes[s].hit.left(), nodes[s].center.y);
            let path = if !turn(nd, s) { vec![a, z] } else { let x = rail_x(gap_of(nd, s), nd); vec![a, pos2(x, a.y), pos2(x, z.y), z] };
            edges.push(Edge { from: ids[nd], to: ids[s], path });
        }
    }
    let end = cols.last().map_or(0.0, |l| l.0 + l.1);
    let size = vec2(end + g.x0 - g.pill_w / 2.0, 2.0 * g.y0 + maxr as f32 * g.row_h);
    Metro { nodes, edges, size, bad, parts, cols }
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
        // every path is straight, or horizontal / vertical rail / horizontal
        for e in &m.edges {
            assert!(e.path.len() == 2 || e.path.len() == 4);
            assert!(e.path.windows(2).all(|w| w[0].x == w[1].x || w[0].y == w[1].y), "{}->{}", e.from, e.to);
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
    fn pills_never_touch_and_lines_run_between_them() {
        let g = Geom::default();
        assert!(g.pill_h < g.row_h && g.pill_w < g.col_w, "stacked or side-by-side pills would touch");
        assert!(g.x0 >= g.pill_w / 2.0, "the leftmost pill would be cut off");
        for (k, steps) in graphs().iter().enumerate() {
            let m = build(&reduce(steps), &g);
            assert_eq!(m.lines_through_stations(), vec![], "graph {k}");
            for (i, a) in m.nodes.iter().enumerate() { for b in &m.nodes[i + 1..] { assert!(!a.hit.intersects(b.hit), "graph {k}: {} and {}", a.id, b.id); } }
            for e in &m.edges {
                let (a, z) = (m.node(e.from).unwrap(), m.node(e.to).unwrap());
                assert_eq!((e.path[0], *e.path.last().unwrap()), (pos2(a.hit.right(), a.center.y), pos2(z.hit.left(), z.center.y)), "graph {k}");
                // a rail sits inside a gap, never under a pill
                for p in &e.path[1..e.path.len() - 1] { assert!(m.nodes.iter().all(|n| !(p.x > n.hit.left() && p.x < n.hit.right())), "graph {k}: {}->{}", e.from, e.to); }
            }
        }
        // one step fanning out to many: all its lines share one rail (one x for every vertical run)
        let mut fan = vec![(1, vec![])];
        for i in 2..7 { fan.push((i, vec![1])); }
        let m = build(&fan, &g);
        let xs: std::collections::BTreeSet<i32> = m.edges.iter().filter(|e| e.path.len() == 4).map(|e| e.path[1].x as i32).collect();
        assert_eq!(xs.len(), 1);
    }

    #[test]
    fn rows_are_40_apart_by_default() {
        let m = build(&[(1, vec![]), (2, vec![]), (3, vec![])], &Geom::default());
        let ys: Vec<f32> = m.nodes.iter().map(|n| n.center.y).collect();
        assert_eq!(ys[1] - ys[0], 40.0);
        assert_eq!(ys[2] - ys[1], 40.0);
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
        for e in &m.edges { assert!(m.node(e.from).unwrap().hit.right() < m.node(e.to).unwrap().hit.left(), "{}->{}", e.from, e.to); }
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
    fn a_step_without_a_line_sits_with_its_column() {
        // 1 done, 2-8 now, 9 next (needs 2 3 4); 10 and 11 next without needs: right under 9, not below the seven rows of "now"
        let part = |id: u32| match id { 1 => 0, 2..=8 => 1, _ => 2 };
        let mut steps: Vec<(u32, Vec<u32>)> = vec![(1, vec![])];
        steps.extend((2..=8).map(|i| (i, vec![1])));
        steps.extend([(9, vec![2, 3, 4]), (10, vec![]), (11, vec![])]);
        let m = build_parts(&steps, &part, &Geom::default());
        let (c, r) = cr(&m, 9);
        assert_eq!((cr(&m, 10), cr(&m, 11)), ((c, r + 1), (c, r + 2)));
        assert_eq!(m.lines_through_stations(), vec![]);
        // 12 (later) needs 5: its line runs through the "next" column, and 10 and 11 keep off that row
        steps.push((12, vec![5]));
        let m = build_parts(&steps, &|id| if id == 12 { 3 } else { part(id) }, &Geom::default());
        assert_eq!(m.lines_through_stations(), vec![]);
        assert!((cr(&m, 10).0, cr(&m, 11).0) == (c, c) && cr(&m, 10).1 != cr(&m, 11).1);
        // alone in its column: on the map's top row
        let m = build_parts(&[(1, vec![]), (2, vec![1]), (3, vec![1]), (4, vec![])], &|id| if id == 4 { 2 } else { 0 }, &Geom::default());
        assert_eq!(cr(&m, 4), (2, 0));
    }

    #[test]
    fn pills_take_the_width_of_the_pane() {
        // 1-3 folded away; 4-8 now, 9 next, 11 later
        let part = |id: u32| match id { FOLD => 0, 4..=8 => 1, 9 => 2, _ => 3 };
        let mut steps: Vec<(u32, Vec<u32>)> = vec![(FOLD, vec![])];
        steps.extend((4..=8).map(|i| (i, vec![FOLD])));
        steps.extend([(9, vec![4, 5, 7]), (11, vec![9])]);
        for avail in [700.0, 900.0, 1107.0, 1400.0, 2400.0] {
            let m = build_fit(&steps, &part, avail);
            assert_eq!(m.parts, vec![(0, 0, 0), (1, 1, 1), (2, 2, 2), (3, 3, 3)]);
            // now and next are in view, and what is later shows at least its edge (from 770 on: below, the smallest pills fill the pane)
            assert!(m.node(9).unwrap().hit.right() < avail, "{avail}");
            if avail >= 770.0 { assert!(m.node(11).unwrap().hit.left() < avail, "{avail}"); }
            // the folded pill is narrow and so is its column; the rails and arrows keep their room
            assert!(m.node(FOLD).unwrap().hit.width() < 110.0);
            for w in m.cols.windows(2) { assert!(w[1].0 - (w[0].0 + w[0].1) >= 40.0); }
            assert_eq!(m.lines_through_stations(), vec![]);
            for e in &m.edges { assert_eq!((e.path[0].x, e.path.last().unwrap().x), (m.node(e.from).unwrap().hit.right(), m.node(e.to).unwrap().hit.left())); }
        }
        // room for all of it: no sideways scrolling, and the pills are wider than the smallest
        let m = build_fit(&steps, &part, 1400.0);
        assert!(m.size.x <= 1400.0 && m.nodes[1].hit.width() > 330.0);
        // a map with only finished steps, folded or not, and an empty one
        assert_eq!(build_fit(&[(FOLD, vec![])], &|_| 0, 900.0).nodes.len(), 1);
        assert_eq!(build_fit(&[(1, vec![]), (2, vec![1])], &|_| 0, 900.0).nodes.len(), 2);
        assert!(build_fit(&[], &|_| 0, 900.0).nodes.is_empty());
        // a long chain keeps the smallest pill and scrolls
        let chain: Vec<(u32, Vec<u32>)> = (1..=20).map(|i| (i, if i == 1 { vec![] } else { vec![i - 1] })).collect();
        let m = build_fit(&chain, &|_| 1, 900.0);
        assert!(m.nodes[0].hit.width() == 250.0 && m.size.x > 900.0);
    }

    /// The folded station's own narrow column is not a pill column: what is left of the pane is all for the finished step beside it.
    #[test]
    fn a_kept_finished_step_gets_the_pane_beside_the_folded_station() {
        let w = |avail: f32| { let m = build_fit(&[(FOLD, vec![]), (2, vec![FOLD])], &|_| 0, avail); (m.node(2).unwrap().hit.width(), m.size.x) };
        assert_eq!(w(900.0).0, 440.0);
        assert_eq!(w(700.0).0, 440.0);
        assert!(w(500.0).0 > 330.0 && w(500.0).1 <= 500.0, "{:?}", w(500.0));
        // One without needs stands in the station's column, which is then a whole pill wide.
        let m = build_fit(&[(FOLD, vec![]), (1, vec![])], &|_| 0, 440.0);
        assert_eq!((m.cols.len(), m.cols[0].1), (1, 432.0));
    }

    /// Clicking a finished step without needs keeps it in the folded station's column; the other pills keep their width.
    #[test]
    fn a_kept_finished_step_does_not_widen_the_other_pills() {
        let part = |id: u32| match id { FOLD | 1 => 0, 4 => 1, 9 => 2, _ => 3 };
        let rest = [(4, vec![FOLD]), (9, vec![4]), (11, vec![9])];
        let w = |kept: bool, avail: f32| {
            let mut steps: Vec<(u32, Vec<u32>)> = vec![(FOLD, vec![])];
            if kept { steps.push((1, vec![])); }
            steps.extend(rest.iter().cloned());
            build_fit(&steps, &part, avail).node(4).unwrap().hit.width()
        };
        for avail in [800.0, 900.0, 1100.0, 1400.0, 1700.0] { assert_eq!(w(true, avail), w(false, avail), "{avail}"); }
    }

    #[test]
    fn hit_test_finds_the_station() {
        let m = build(&mockup(), &Geom::default());
        let n = m.node(5).unwrap();
        assert_eq!(m.hit_test(n.center), Some(5));
        assert_eq!(m.hit_test(pos2(-50.0, -50.0)), None);
    }
}
