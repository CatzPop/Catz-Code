// The dock of the home view: every open view (chat, a chat's Activity / Commands / Console / Plan tab, new chat, Dev board, Usage,
// terminal, Git) sits in a slot; a slot is either docked in the layout tree next to the sidebar (rows, columns and tab groups the
// user builds by dragging), or popped out into its own window. Pure (no drawing, no egui state); tested below. `dock.rs` draws it.
// A new view kind is one more `Sel` case plus its line in `same_slot` / `code` / `parse`.
use super::Sel;
use crate::home_layout::Tab;
use eframe::egui::{pos2, Pos2, Rect};

/// Below this window width only one pane shows beside the sidebar: the one opened last.
pub const NARROW_W: f32 = 1300.0;
/// Most views open at once (docked + popped out); the oldest docked one gives way after that.
pub const MAX_VIEWS: usize = 12;
/// Gap between two panes (the edge the user drags to resize).
pub const GAP: f32 = 4.0;
/// Narrowest / shortest an edge drag makes a pane.
pub const MIN_W: f32 = 220.0;
pub const MIN_H: f32 = 120.0;
/// Height of a tab group's strip.
pub const STRIP_H: f32 = 28.0;

/// A leaf of the layout: the sidebar (projects tree) or a view slot (index into `Panes::views`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Pane { Side, Slot(usize) }

/// The layout tree. `Split`: its children side by side (`row`) or stacked, each with a share of the room. `Tabs`: several panes in
/// one place, one shown. Kept tidy by `norm`: no empty or one-child containers, no row directly inside a row.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Node { Leaf(Pane), Split { row: bool, kids: Vec<Node>, shares: Vec<f32> }, Tabs { kids: Vec<Pane>, active: usize } }

/// Where on a target a dragged pane is dropped: an edge (it splits the target) or the middle (it joins the target as a tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone { Left, Right, Top, Bottom, Center }
/// What a dragged pane is dropped on: a pane (or the tab group it is in), or an edge of the whole dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target { Root, Pane(Pane) }
/// A drop the pointer is over: where the pane would go and the rectangle it would take (the preview).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop { pub target: Target, pub zone: Zone, pub rect: Rect }
/// `--shot --dock tabs|rows|grid`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange { Tabs, Rows, Grid }

/// A tab group's strip: its tabs in order and the one shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip { pub rect: Rect, pub tabs: Vec<Pane>, pub active: usize }
/// The edge between two neighbours of a row / column. `path`: the way to their `Split` from the root; `at`: the first of the two.
/// `lo..hi`: the room the two share along the split. `side`: one of them is the sidebar at its fixed width (true = the first).
#[derive(Clone, Debug, PartialEq)]
pub struct Gap { pub rect: Rect, pub path: Vec<usize>, pub at: usize, pub row: bool, pub lo: f32, pub hi: f32, pub side: Option<bool> }
/// The layout in pixels: every visible pane (its own rectangle, and its place's: the same, or with the tab strip), the strips, the edges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed { pub panes: Vec<(Pane, Rect, Rect)>, pub strips: Vec<Strip>, pub gaps: Vec<Gap> }

fn split(row: bool, kids: Vec<Node>) -> Node { Node::Split { row, shares: vec![1.0; kids.len()], kids } }

impl Node {
    fn leaves(&self, out: &mut Vec<Pane>) {
        match self { Node::Leaf(p) => out.push(*p), Node::Split { kids, .. } => for k in kids { k.leaves(out); }, Node::Tabs { kids, .. } => out.extend(kids.iter().copied()) }
    }
    /// This node is the place of `p`: its leaf, or the tab group it is in.
    fn holds(&self, p: Pane) -> bool { match self { Node::Leaf(q) => *q == p, Node::Tabs { kids, .. } => kids.contains(&p), Node::Split { .. } => false } }
    /// Only the panes `ok` accepts (the tab shown stays the same pane when it is kept). Not tidy: follow with `norm`.
    fn retain(self, ok: &mut dyn FnMut(Pane) -> bool) -> Option<Node> {
        match self {
            Node::Leaf(p) => ok(p).then_some(Node::Leaf(p)),
            Node::Tabs { kids, active } => {
                let shown = kids.get(active).copied();
                let kids: Vec<Pane> = kids.into_iter().filter(|k| ok(*k)).collect();
                let active = shown.and_then(|a| kids.iter().position(|k| *k == a)).unwrap_or(active);
                Some(Node::Tabs { kids, active })
            }
            Node::Split { row, kids, shares } => {
                let (mut ks, mut ss) = (vec![], vec![]);
                for (i, k) in kids.into_iter().enumerate() { if let Some(k) = k.retain(ok) { ks.push(k); ss.push(shares.get(i).copied().unwrap_or(1.0)); } }
                Some(Node::Split { row, kids: ks, shares: ss })
            }
        }
    }
    /// Tidy: empty containers go, a container with one child becomes that child, a row inside a row (column inside a column) is
    /// folded into it (its share divided among its children), shares are positive numbers, the shown tab exists.
    fn norm(self) -> Option<Node> {
        match self {
            Node::Leaf(_) => Some(self),
            Node::Tabs { kids, active } => match kids.len() { 0 => None, 1 => Some(Node::Leaf(kids[0])), n => Some(Node::Tabs { active: active.min(n - 1), kids }) },
            Node::Split { row, kids, shares } => {
                let (mut ks, mut ss) = (vec![], vec![]);
                for (i, k) in kids.into_iter().enumerate() {
                    let s = shares.get(i).copied().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
                    match k.norm() {
                        None => {}
                        Some(Node::Split { row: r2, kids: k2, shares: s2 }) if r2 == row => { let sum: f32 = s2.iter().sum(); for (k, x) in k2.into_iter().zip(s2) { ks.push(k); ss.push(s * x / sum); } }
                        Some(k) => { ks.push(k); ss.push(s); }
                    }
                }
                match ks.len() { 0 => None, 1 => ks.pop(), _ => Some(Node::Split { row, kids: ks, shares: ss }) }
            }
        }
    }
    /// `p` put at `zone` of the place of `anchor`: an edge splits that place in two halves, the middle makes (or joins) a tab group.
    fn with(self, anchor: Pane, p: Pane, zone: Zone) -> Node {
        if self.holds(anchor) {
            return match (zone, self) {
                (Zone::Center, Node::Leaf(a)) => Node::Tabs { kids: vec![a, p], active: 1 },
                (Zone::Center, Node::Tabs { mut kids, .. }) => { kids.push(p); Node::Tabs { active: kids.len() - 1, kids } }
                (z, me) => { let new = Node::Leaf(p); Node::Split { row: matches!(z, Zone::Left | Zone::Right), kids: if matches!(z, Zone::Left | Zone::Top) { vec![new, me] } else { vec![me, new] }, shares: vec![1.0, 1.0] } }
            };
        }
        match self { Node::Split { row, kids, shares } => Node::Split { row, kids: kids.into_iter().map(|k| k.with(anchor, p, zone)).collect(), shares }, n => n }
    }
    /// `p`'s place among its siblings (children of a row / column, or tabs of a group): (index, how many).
    fn place_of(&self, p: Pane) -> Option<(usize, usize)> {
        match self {
            Node::Leaf(_) => None,
            Node::Tabs { kids, .. } => kids.iter().position(|k| *k == p).map(|at| (at, kids.len())),
            Node::Split { kids, .. } => kids.iter().position(|k| matches!(k, Node::Leaf(q) if *q == p)).map(|at| (at, kids.len())).or_else(|| kids.iter().find_map(|k| k.place_of(p))),
        }
    }
    /// Swap `p` with its neighbour at `to` (an index `place_of` allows).
    fn swap(&mut self, p: Pane, to: usize) {
        match self {
            Node::Leaf(_) => {}
            Node::Tabs { kids, active } => if let Some(at) = kids.iter().position(|k| *k == p) { kids.swap(at, to); *active = to; },
            Node::Split { kids, shares, .. } => match kids.iter().position(|k| matches!(k, Node::Leaf(q) if *q == p)) {
                Some(at) => { kids.swap(at, to); if shares.len() == kids.len() { shares.swap(at, to); } }
                None => for k in kids { k.swap(p, to); },
            },
        }
    }
    /// Show `p` in its tab group (nothing when it isn't in one).
    fn activate(&mut self, p: Pane) {
        match self { Node::Leaf(_) => {}, Node::Tabs { kids, active } => if let Some(at) = kids.iter().position(|k| *k == p) { *active = at; }, Node::Split { kids, .. } => for k in kids { k.activate(p); } }
    }
    fn group_of(&self, p: Pane) -> Option<&Vec<Pane>> {
        match self { Node::Leaf(_) => None, Node::Tabs { kids, .. } => kids.contains(&p).then_some(kids), Node::Split { kids, .. } => kids.iter().find_map(|k| k.group_of(p)) }
    }
    fn lay(&self, r: Rect, side_px: Option<f32>, path: &mut Vec<usize>, out: &mut Placed) {
        match self {
            Node::Leaf(p) => out.panes.push((*p, r, r)),
            Node::Tabs { kids, active } => {
                let Some(shown) = kids.get((*active).min(kids.len().saturating_sub(1))) else { return };
                let cut = (r.top() + STRIP_H).min(r.bottom());
                out.strips.push(Strip { rect: Rect::from_min_max(r.min, pos2(r.right(), cut)), tabs: kids.clone(), active: (*active).min(kids.len() - 1) });
                out.panes.push((*shown, Rect::from_min_max(pos2(r.left(), cut), r.max), r));
            }
            Node::Split { row, kids, shares } => {
                let n = kids.len();
                let share = |i: usize| shares.get(i).copied().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
                let (lo, hi) = if *row { (r.left(), r.right()) } else { (r.top(), r.bottom()) };
                let avail = (hi - lo - GAP * n.saturating_sub(1) as f32).max(0.0);
                // The sidebar at its own width (tree mode): only as a direct child of a row; the others share what is left.
                let side_at = if *row && n > 1 { side_px.and_then(|_| kids.iter().position(|k| matches!(k, Node::Leaf(Pane::Side)))) } else { None };
                let sizes: Vec<f32> = match (side_at, side_px) {
                    (Some(at), Some(px)) => {
                        let least = MIN_W.min(avail * 0.5);
                        let want = px.clamp(least, (avail - MIN_W * (n - 1) as f32).max(avail * 0.3).max(least));
                        let rest: f32 = (0..n).filter(|i| *i != at).map(share).sum();
                        (0..n).map(|i| if i == at { want } else { (avail - want) * share(i) / rest }).collect()
                    }
                    _ => { let sum: f32 = (0..n).map(share).sum(); (0..n).map(|i| avail * share(i) / sum).collect() }
                };
                let mut a = lo;
                for i in 0..n {
                    let b = a + sizes[i];
                    let at = |a: f32, b: f32| if *row { Rect::from_min_max(pos2(a, r.top()), pos2(b, r.bottom())) } else { Rect::from_min_max(pos2(r.left(), a), pos2(r.right(), b)) };
                    path.push(i); kids[i].lay(at(a, b), side_px, path, out); path.pop();
                    if i + 1 < n { out.gaps.push(Gap { rect: at(b, b + GAP), path: path.clone(), at: i, row: *row, lo: a, hi: b + GAP + sizes[i + 1], side: if side_at == Some(i) { Some(true) } else if side_at == Some(i + 1) { Some(false) } else { None } }); }
                    a = b + GAP;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Panes {
    /// What each slot shows; `Sel::None` = free. A slot's index never changes while its view is open (widget ids hang on it).
    pub views: Vec<Sel>,
    /// Slots popped out into their own window (same length as `views`).
    pub float: Vec<bool>,
    /// Where the sidebar and the docked slots sit. Always holds `Pane::Side` once, and every open docked slot once.
    pub root: Node,
    /// The slot opened last: the one shown alone in a narrow window, and the one Esc closes.
    pub last: usize,
}

impl Default for Panes { fn default() -> Self { Panes { views: vec![], float: vec![], root: Node::Leaf(Pane::Side), last: 0 } } }

/// Two views that can't both be open: the same chat, the same tab of the same chat, or two of a kind (one Dev board, one Usage, one terminal pane, one Git, one new chat).
fn same_slot(a: &Sel, b: &Sel) -> bool {
    match (a, b) {
        (Sel::None, _) | (_, Sel::None) => false,
        (Sel::Session(x), Sel::Session(y)) => x == y,
        (Sel::Tab(x, t), Sel::Tab(y, u)) => x == y && t == u,
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}
/// The main chat views: a chat opened from the tree takes the place of the chat (or new-chat screen) already open.
fn is_chat(s: &Sel) -> bool { matches!(s, Sel::Session(_) | Sel::New(_)) }

fn tab_code(t: Tab) -> &'static str { match t { Tab::Activity => "activity", Tab::Code => "code", Tab::Commands => "commands", Tab::Console => "console", Tab::Plan => "plan", Tab::Terminal => "terminal", Tab::Water => "water" } }
pub fn tab_parse(c: &str) -> Option<Tab> { Tab::ALL.into_iter().find(|t| tab_code(*t) == c) }

/// ui-prefs form of a view ("" = none; the new-chat screen isn't kept).
pub fn code(s: &Sel) -> String {
    match s { Sel::Session(id) => format!("s:{id}"), Sel::Tab(id, t) => format!("i:{}:{id}", tab_code(*t)), Sel::Board(p) => format!("b:{p}"), Sel::Usage => "usage".into(), Sel::Builds => "builds".into(), Sel::Term(p) => format!("t:{p}"), Sel::Git(p) => format!("g:{p}"), Sel::None | Sel::New(_) => String::new() }
}
pub fn parse(c: &str) -> Sel {
    if let Some(id) = c.strip_prefix("s:") { return Sel::Session(id.into()); }
    if let Some(r) = c.strip_prefix("i:") { return r.split_once(':').and_then(|(t, id)| Some(Sel::Tab(id.into(), tab_parse(t)?))).unwrap_or(Sel::None); }
    if let Some(p) = c.strip_prefix("b:") { return Sel::Board(p.into()); }
    if let Some(p) = c.strip_prefix("t:") { return Sel::Term(p.into()); }
    if let Some(p) = c.strip_prefix("g:") { return Sel::Git(p.into()); }
    match c { "usage" => Sel::Usage, "builds" => Sel::Builds, _ => Sel::None }
}

impl Panes {
    fn view(&self, i: usize) -> &Sel { self.views.get(i).unwrap_or(&Sel::None) }
    pub fn is_open(&self, i: usize) -> bool { *self.view(i) != Sel::None }
    pub fn is_float(&self, i: usize) -> bool { self.float.get(i).copied().unwrap_or(false) }
    /// The slot showing this view (the same chat / the same kind), if any.
    pub fn find(&self, s: &Sel) -> Option<usize> { (0..self.views.len()).find(|&i| same_slot(&self.views[i], s)) }
    /// Open slots, docked or not.
    pub fn open(&self) -> Vec<usize> { (0..self.views.len()).filter(|&i| self.is_open(i)).collect() }
    /// Open slots that sit in the dock (not popped out).
    pub fn docked(&self) -> Vec<usize> { self.open().into_iter().filter(|&i| !self.is_float(i)).collect() }
    /// Open slots in their own window.
    pub fn floats(&self) -> Vec<usize> { self.open().into_iter().filter(|&i| self.is_float(i)).collect() }

    /// Every pane in the layout, in reading order.
    pub fn leaves(&self) -> Vec<Pane> { let mut v = vec![]; self.root.leaves(&mut v); v }
    fn has(&self, p: Pane) -> bool { self.leaves().contains(&p) }
    fn take_root(&mut self) -> Node { std::mem::replace(&mut self.root, Node::Leaf(Pane::Side)) }
    /// The tab group `p` is in (None = it has its place to itself).
    pub fn group_of(&self, p: Pane) -> Option<&Vec<Pane>> { self.root.group_of(p) }

    /// A free slot (reused, else a new one at the end). Past `MAX_VIEWS` the oldest docked view that isn't the last opened closes.
    fn alloc(&mut self) -> usize {
        if self.open().len() >= MAX_VIEWS { if let Some(old) = self.docked().into_iter().find(|&i| i != self.last) { self.close(old); } }
        if let Some(i) = (0..self.views.len()).find(|&i| !self.is_open(i)) { return i; }
        self.views.push(Sel::None); self.float.push(false);
        self.views.len() - 1
    }
    /// Put slot `i` into the dock: at the right end of the top row (a root that isn't a row is wrapped in one).
    fn dock(&mut self, i: usize) {
        if self.has(Pane::Slot(i)) { return; }
        let leaf = Node::Leaf(Pane::Slot(i));
        match &mut self.root {
            Node::Split { row: true, kids, shares } => { let avg = shares.iter().sum::<f32>() / shares.len().max(1) as f32; kids.push(leaf); shares.push(if avg > 0.0 { avg } else { 1.0 }); }
            _ => { let r = self.take_root(); self.root = split(true, vec![r, leaf]); }
        }
    }
    /// Take slot `i` out of the dock (containers left with one child fold away).
    fn undock(&mut self, i: usize) {
        self.root = self.take_root().retain(&mut |p| p != Pane::Slot(i)).and_then(Node::norm).unwrap_or(Node::Leaf(Pane::Side));
        self.ensure_side();
    }
    fn ensure_side(&mut self) {
        if self.has(Pane::Side) { return; }
        let r = self.take_root();
        self.root = split(true, vec![Node::Leaf(Pane::Side), r]).norm().unwrap_or(Node::Leaf(Pane::Side));
    }
    fn close(&mut self, i: usize) {
        if i >= self.views.len() { return; }
        self.undock(i);
        self.views[i] = Sel::None; self.float[i] = false;
        if self.last == i { self.last = self.docked().last().copied().or(self.open().last().copied()).unwrap_or(0); }
    }

    /// The slot a view opens in: where it already is (a Dev board tab switch stays in its pane); a chat takes the place of the chat
    /// opened last (so picking chats in the tree doesn't pile up panes); anything else gets a new pane at the right. Returns the slot
    /// (allocated, still empty, when new).
    pub fn target(&mut self, s: &Sel) -> usize {
        if *s == Sel::None { return self.last; }
        if let Some(i) = self.find(s) { return i; }
        if is_chat(s) {
            // only a docked chat gives way: a popped-out one keeps what it shows
            if !self.is_float(self.last) && is_chat(self.view(self.last)) { return self.last; }
            if let Some(i) = self.docked().into_iter().find(|&i| is_chat(&self.views[i])) { return i; }
        }
        self.alloc()
    }
    /// Open a view by the rules of `target`. Returns its slot.
    pub fn open_view(&mut self, s: Sel) -> usize {
        if s == Sel::None { return self.last; }
        let i = self.target(&s);
        self.set(i, s);
        i
    }
    /// A view in a new pane of its own (a tab pulled out of a chat); where it is already open, that pane. Returns its slot.
    pub fn open_new(&mut self, s: Sel) -> usize { let i = match self.find(&s) { Some(i) => i, None => self.alloc() }; self.set(i, s); i }
    /// A chat row's "open beside": the chat in a pane of its own (it stays where it is when already open).
    pub fn open_beside(&mut self, id: &str) { self.open_new(Sel::Session(id.to_string())); }
    /// Put a view in one slot (restore, a chat's remapped id, a tab switch); `Sel::None` closes it. A copy of the view elsewhere
    /// closes. A view hidden behind another tab of its group comes to the front.
    pub fn set(&mut self, i: usize, s: Sel) {
        if s == Sel::None { self.close(i); return; }
        while self.views.len() <= i { self.views.push(Sel::None); self.float.push(false); }
        for o in 0..self.views.len() { if o != i && same_slot(&self.views[o], &s) { self.close(o); } }
        self.views[i] = s;
        if !self.float[i] { self.dock(i); self.root.activate(Pane::Slot(i)); }
        self.last = i;
    }
    /// Pop a docked view out into its own window, or dock a popped-out one again.
    pub fn set_float(&mut self, i: usize, float: bool) {
        if !self.is_open(i) || self.float[i] == float { return; }
        self.float[i] = float;
        if float { self.undock(i); if self.last == i { self.last = self.docked().last().copied().unwrap_or(i); } } else { self.dock(i); self.last = i; }
    }

    /// The one slot drawn beside the sidebar instead of the whole dock: in a window narrower than `NARROW_W` with several docked
    /// views, the one opened last. (The new-chat screen is a pane like any other: it opens in the chat's place and the layout stays.)
    pub fn solo(&self, width: f32) -> Option<usize> {
        let d = self.docked();
        if d.len() > 1 && width < NARROW_W { return Some(if d.contains(&self.last) { self.last } else { d[d.len() - 1] }); }
        None
    }

    /// Can this pane move one place towards the start (-1) / the end (+1) of its row, column or tab group?
    pub fn can_move(&self, p: Pane, dir: i32) -> bool { self.root.place_of(p).is_some_and(|(at, n)| { let q = at as i32 + dir; q >= 0 && (q as usize) < n }) }
    /// Swap the pane with its neighbour on that side (the header's ‹ ›).
    pub fn move_pane(&mut self, p: Pane, dir: i32) {
        if !self.can_move(p, dir) { return; }
        if let Some((at, _)) = self.root.place_of(p) { self.root.swap(p, (at as i32 + dir) as usize); }
    }
    /// Show `p` in its tab group (a click on its tab).
    pub fn activate(&mut self, p: Pane) { self.root.activate(p); if let Pane::Slot(i) = p { if self.is_open(i) { self.last = i; } } }

    /// A dragged pane dropped: `p` goes to `zone` of `target`. An edge splits the target in two halves (an edge of the whole dock:
    /// a quarter of it); the middle makes the two a tab group. The sidebar is never part of a tab group. Dropped on its own tab
    /// group's edge, a pane leaves the group and sits beside it. Anything that makes no sense changes nothing.
    pub fn place(&mut self, p: Pane, target: Target, zone: Zone) {
        if let Pane::Slot(i) = p { if !self.is_open(i) || self.is_float(i) { return; } }
        let anchor = match target {
            Target::Root => None,
            Target::Pane(t) if t == p => match self.group_of(p).and_then(|g| g.iter().copied().find(|q| *q != p)) { Some(q) if zone != Zone::Center => Some(q), _ => return },
            Target::Pane(t) => Some(t),
        };
        if zone == Zone::Center && (p == Pane::Side || anchor.is_none() || anchor == Some(Pane::Side)) { return; }
        if anchor.is_some_and(|a| !self.has(a)) { return; }
        if zone == Zone::Center && anchor.is_some_and(|a| self.group_of(a).is_some_and(|g| g.contains(&p))) { self.root.activate(p); return; }
        let rest = self.take_root().retain(&mut |q| q != p).and_then(Node::norm);
        let made = match (rest, anchor) {
            (None, _) => Node::Leaf(p),
            (Some(r), Some(a)) => r.with(a, p, zone),
            (Some(r), None) => { let new = Node::Leaf(p); let first = matches!(zone, Zone::Left | Zone::Top); Node::Split { row: matches!(zone, Zone::Left | Zone::Right), kids: if first { vec![new, r] } else { vec![r, new] }, shares: if first { vec![1.0, 3.0] } else { vec![3.0, 1.0] } } }
        };
        self.root = made.norm().unwrap_or(Node::Leaf(Pane::Side));
        if let Pane::Slot(i) = p { self.last = i; }
        self.sanitize();
    }

    /// The layout in pixels inside `rect`. `side_px`: the sidebar's own width (tree mode), kept while it is a child of a row.
    pub fn layout(&self, rect: Rect, side_px: Option<f32>) -> Placed {
        let mut out = Placed::default();
        self.root.lay(rect, side_px, &mut vec![], &mut out);
        out
    }

    /// The edge `g` dragged to `pos` (x in a row, y in a column): its two neighbours trade room, neither below the minimum. When
    /// the edge is the fixed-width sidebar's, nothing changes here and the sidebar's new width is returned.
    pub fn resize(&mut self, g: &Gap, pos: f32) -> Option<f32> {
        let total = g.hi - g.lo - GAP;
        if total < 2.0 { return None; }
        let least = if g.row { MIN_W } else { MIN_H }.min(total * 0.5);
        let a = (pos - GAP * 0.5 - g.lo).clamp(least, total - least);
        match g.side { Some(true) => return Some(a), Some(false) => return Some(total - a), None => {} }
        let mut n = &mut self.root;
        for i in &g.path { let Node::Split { kids, .. } = n else { return None }; n = kids.get_mut(*i)?; }
        if let Node::Split { kids, shares, .. } = n { if g.at + 1 < kids.len() && shares.len() == kids.len() { let s = shares[g.at] + shares[g.at + 1]; shares[g.at] = s * a / total; shares[g.at + 1] = s - shares[g.at]; } }
        None
    }

    /// Where a pane dragged to `pos` would be dropped. `what`: the pane dragged (None = one that isn't in the dock yet, a tab
    /// pulled out of a chat). The outer `EDGE` pixels of the dock are its own edges; a tab strip and the middle of a pane mean "as
    /// a tab here"; the outer quarter of a pane means "split it on that side". None = nothing would change there.
    pub fn drop_at(&self, placed: &Placed, dock: Rect, pos: Pos2, what: Option<Pane>) -> Option<Drop> {
        const EDGE: f32 = 12.0;
        if !dock.contains(pos) { return None; }
        let part = |r: Rect, z: Zone, f: f32| match z {
            Zone::Left => Rect::from_min_max(r.min, pos2(r.left() + r.width() * f, r.bottom())),
            Zone::Right => Rect::from_min_max(pos2(r.right() - r.width() * f, r.top()), r.max),
            Zone::Top => Rect::from_min_max(r.min, pos2(r.right(), r.top() + r.height() * f)),
            Zone::Bottom => Rect::from_min_max(pos2(r.left(), r.bottom() - r.height() * f), r.max),
            Zone::Center => r,
        };
        // an edge of the whole dock (only when it differs from an edge of the one pane there)
        if placed.panes.len() > 1 {
            let z = if pos.x < dock.left() + EDGE { Some(Zone::Left) } else if pos.x > dock.right() - EDGE { Some(Zone::Right) } else if pos.y < dock.top() + EDGE { Some(Zone::Top) } else if pos.y > dock.bottom() - EDGE { Some(Zone::Bottom) } else { None };
            if let Some(z) = z { return Some(Drop { target: Target::Root, zone: z, rect: part(dock, z, 0.25) }); }
        }
        let same_group = |a: Pane| what.is_some_and(|w| w == a || self.group_of(a).is_some_and(|g| g.contains(&w)));
        for s in &placed.strips {
            if !s.rect.contains(pos) { continue; }
            let shown = s.tabs[s.active];
            if what == Some(Pane::Side) || same_group(shown) { return None; }
            let place = placed.panes.iter().find(|p| p.0 == shown).map_or(s.rect, |p| p.2);
            return Some(Drop { target: Target::Pane(shown), zone: Zone::Center, rect: place });
        }
        for (p, own, place) in &placed.panes {
            if !place.contains(pos) { continue; }
            let (fx, fy) = ((pos.x - place.left()) / place.width().max(1.0), (pos.y - place.top()) / place.height().max(1.0));
            let (d, edge) = [(fx, Zone::Left), (1.0 - fx, Zone::Right), (fy, Zone::Top), (1.0 - fy, Zone::Bottom)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
            let tabs_ok = what != Some(Pane::Side) && *p != Pane::Side;
            let zone = if d < 0.25 || !tabs_ok { edge } else { Zone::Center };
            // on itself: only out of its tab group, to that group's edge; on its own group's middle: it is there already
            if what == Some(*p) && (zone == Zone::Center || own == place) { return None; }
            if zone == Zone::Center && same_group(*p) { return None; }
            return Some(Drop { target: Target::Pane(*p), zone, rect: part(*place, zone, 0.5) });
        }
        None
    }

    /// `--shot --dock tabs|rows|grid`: every docked view in one tab group / one column / a grid beside the sidebar (what dragging
    /// can build; a shot can't drag).
    pub fn arrange(&mut self, how: Arrange) {
        let kids: Vec<Pane> = self.docked().into_iter().map(Pane::Slot).collect();
        if kids.is_empty() { return; }
        let leaves = |ps: &[Pane]| ps.iter().map(|p| Node::Leaf(*p)).collect::<Vec<_>>();
        let group = match how {
            Arrange::Tabs => Node::Tabs { kids, active: 0 },
            Arrange::Rows => split(false, leaves(&kids)),
            Arrange::Grid => { let cols = (kids.len() as f32).sqrt().ceil() as usize; split(false, kids.chunks(cols.max(1)).map(|c| split(true, leaves(c))).collect()) }
        };
        self.root = Node::Split { row: true, kids: vec![Node::Leaf(Pane::Side), group], shares: vec![1.0, 3.0] };
        self.sanitize();
    }

    /// Make the pieces agree (after loading prefs, and after any edit of the layout): it holds the sidebar once (never in a tab
    /// group) and exactly the open, docked slots, once each; everything else is dropped or docked; the tree is tidy.
    pub fn sanitize(&mut self) {
        self.float.resize(self.views.len(), false);
        let mut seen = std::collections::HashSet::new();
        let (views, float) = (&self.views, &self.float);
        let root = std::mem::replace(&mut self.root, Node::Leaf(Pane::Side));
        let side_tabbed = root.group_of(Pane::Side).is_some();
        let kept = root.retain(&mut |p| match p { Pane::Side => !side_tabbed, Pane::Slot(i) => views.get(i).is_some_and(|v| *v != Sel::None) && !float.get(i).copied().unwrap_or(false) } && seen.insert(p));
        self.root = kept.and_then(Node::norm).unwrap_or(Node::Leaf(Pane::Side));
        self.ensure_side();
        for i in self.docked() { self.dock(i); }
        if !self.is_open(self.last) { self.last = self.docked().last().copied().or(self.open().last().copied()).unwrap_or(0); }
    }

    /// ui-prefs `dock`: `{"views": [codes], "float": [bools], "layout": <Node>, "last": n}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "views": self.views.iter().map(code).collect::<Vec<_>>(), "float": self.float, "layout": serde_json::to_value(&self.root).unwrap_or(serde_json::Value::Null), "last": self.last })
    }
    /// From ui-prefs: the `dock` object (the build before this one kept an `egui_tiles` tree there under `tree`: its views open in one row); else
    /// the two panes of an older build (`panes`: views a/b + the column order); else (before panes) the one `lastSel` panel.
    /// Anything that doesn't parse or doesn't add up falls back to the default layout.
    pub fn from_prefs(v: &serde_json::Value) -> Self {
        let mut p = Panes::default();
        let (d, o) = (&v["dock"], &v["panes"]);
        if d.is_object() {
            p.views = d["views"].as_array().into_iter().flatten().take(64).map(|c| c.as_str().map_or(Sel::None, parse)).collect();
            p.float = d["float"].as_array().into_iter().flatten().map(|f| f.as_bool().unwrap_or(false)).collect();
            if let Ok(n) = serde_json::from_value::<Node>(d["layout"].clone()) { p.root = n; }
            p.last = d["last"].as_u64().unwrap_or(0) as usize;
            p.sanitize();
        } else if o.is_object() {
            let views: Vec<Sel> = (0..2).map(|i| o["views"][i].as_str().map_or(Sel::None, parse)).collect();
            let cols: Vec<&str> = o["cols"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
            let order: Vec<&str> = if cols.len() == 3 && ["tree", "a", "b"].iter().all(|c| cols.contains(c)) { cols } else { vec!["tree", "a", "b"] };
            p.views = views; p.float = vec![false; 2];
            let mut kids = vec![];
            for c in order { match c { "tree" => kids.push(Pane::Side), "a" if p.is_open(0) => kids.push(Pane::Slot(0)), "b" if p.is_open(1) => kids.push(Pane::Slot(1)), _ => {} } }
            p.root = split(true, kids.into_iter().map(Node::Leaf).collect());
            p.last = o["last"].as_u64().map_or(0, |l| (l as usize).min(1));
            p.sanitize();
        } else if let Some(c) = v["lastSel"].as_str() { p.open_view(parse(c)); }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(id: &str) -> Sel { Sel::Session(id.into()) }
    /// The panes of the top row, left to right (empty when the root isn't one flat row).
    fn row(p: &Panes) -> Vec<Pane> {
        match &p.root {
            Node::Leaf(x) => vec![*x], // a lone pane is the root itself
            Node::Split { row: true, kids, .. } if kids.iter().all(|k| matches!(k, Node::Leaf(_))) => p.leaves(),
            _ => vec![],
        }
    }
    use Pane::{Side, Slot};
    const DOCK: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1200.0, 800.0));
    fn three() -> Panes { let mut p = Panes::default(); p.open_view(s("a")); p.open_view(Sel::Usage); p.open_view(Sel::Git(String::new())); p }
    fn rect_of(p: &Panes, x: Pane) -> Rect { p.layout(DOCK, None).panes.iter().find(|q| q.0 == x).unwrap().1 }

    #[test]
    fn open_rules() {
        let mut p = Panes::default();
        assert_eq!(row(&p), [Side]);
        assert_eq!(p.open_view(s("a")), 0);
        assert_eq!(p.open_view(Sel::Board(String::new())), 1);
        assert_eq!(row(&p), [Side, Slot(0), Slot(1)]);
        // another chat from the tree replaces the chat; the board stays
        p.open_view(s("b"));
        assert_eq!(p.views, [s("b"), Sel::Board(String::new())]);
        // a board tab switch stays in the board's pane; Usage gets its own
        assert_eq!(p.open_view(Sel::Board("x".into())), 1);
        assert_eq!(p.open_view(Sel::Usage), 2);
        assert_eq!(p.open_view(Sel::Term("proj".into())), 3);
        assert_eq!(row(&p), [Side, Slot(0), Slot(1), Slot(2), Slot(3)]);
        // with a side view opened last, a chat still goes to the chat pane
        assert_eq!(p.open_view(s("c")), 0);
        assert_eq!(p.last, 0);
    }

    #[test]
    fn chat_tabs_are_views_of_their_own() {
        let mut p = Panes::default();
        p.open_view(s("a"));
        assert_eq!(p.open_view(Sel::Tab("a".into(), Tab::Activity)), 1);
        assert_eq!(p.open_view(Sel::Tab("a".into(), Tab::Console)), 2);
        assert_eq!(p.open_view(Sel::Tab("b".into(), Tab::Activity)), 3); // another chat's Activity is another pane
        assert_eq!(p.open_view(Sel::Tab("a".into(), Tab::Activity)), 1); // the same one is found again
        assert_eq!(p.open_view(s("c")), 0); // a tab pane is not "the chat pane"
        // a tab pulled out of the tab row: a new pane; pulled out again, the same one
        let t = p.open_new(Sel::Tab("c".into(), Tab::Terminal));
        assert!(p.docked().contains(&t) && p.leaves().contains(&Slot(t)));
        assert_eq!(p.open_new(Sel::Tab("c".into(), Tab::Terminal)), t);
        assert_eq!(parse(&code(&Sel::Tab("a:b".into(), Tab::Plan))), Sel::Tab("a:b".into(), Tab::Plan));
        assert_eq!(parse("i:nope:x"), Sel::None);
    }

    #[test]
    fn open_beside_and_reopen_stays() {
        let mut p = Panes::default();
        p.open_view(s("a"));
        p.open_beside("b");
        assert_eq!(p.views, [s("a"), s("b")]);
        // clicking the chat that is already beside keeps it there (never twice)
        assert_eq!(p.open_view(s("b")), 1);
        p.open_beside("a");
        assert_eq!(p.views, [s("a"), s("b")]);
        p.open_beside("c");
        assert_eq!(row(&p), [Side, Slot(0), Slot(1), Slot(2)]);
    }

    #[test]
    fn close_frees_the_slot_and_its_place() {
        let mut p = three();
        p.set(1, Sel::None);
        assert_eq!(row(&p), [Side, Slot(0), Slot(2)]);
        assert_eq!(p.docked(), [0, 2]);
        // the freed slot is reused; the others kept their index
        assert_eq!(p.open_view(Sel::Board(String::new())), 1);
        assert_eq!(p.views[2], Sel::Git(String::new()));
        for i in 0..3 { p.set(i, Sel::None); }
        assert_eq!(row(&p), [Side]);
        assert!(p.open().is_empty());
        // a view put into a slot closes its copy elsewhere
        p.set(0, Sel::Usage); p.set(1, Sel::Usage);
        assert_eq!(p.views[..2], [Sel::None, Sel::Usage]);
    }

    #[test]
    fn pop_out_and_dock_again() {
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Usage);
        p.set_float(0, true);
        assert_eq!((p.floats(), p.docked()), (vec![0], vec![1]));
        assert_eq!(row(&p), [Side, Slot(1)]);
        assert_eq!(p.find(&s("a")), Some(0)); // still open: clicking it again doesn't open a second copy
        // a chat picked in the tree never replaces the popped-out one: it gets a docked pane (also when the pop-out was opened last)
        assert_eq!(p.open_view(s("b")), 2);
        let mut only = Panes::default(); only.open_view(s("x")); only.set_float(0, true);
        assert_eq!(only.last, 0);
        assert_eq!(only.open_view(s("y")), 1);
        assert_eq!((only.views.clone(), only.docked(), only.floats()), (vec![s("x"), s("y")], vec![1], vec![0]));
        assert_eq!(only.open_view(Sel::New("p".into())), 1); // new chat takes the docked chat's pane, not the window
        p.set_float(0, false);
        assert_eq!(row(&p), [Side, Slot(1), Slot(2), Slot(0)]);
        // closing a popped-out view
        p.set_float(1, true); p.set(1, Sel::None);
        assert!(!p.is_float(1) && !p.is_open(1));
        // popping out the only docked view leaves the sidebar alone in the dock
        let mut q = Panes::default(); q.open_view(Sel::Usage); q.set_float(0, true);
        assert_eq!(row(&q), [Side]);
    }

    #[test]
    fn move_panes_and_the_sidebar() {
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Board(String::new()));
        assert!(!p.can_move(Side, -1) && p.can_move(Side, 1) && !p.can_move(Slot(1), 1));
        p.move_pane(Slot(1), -1);
        assert_eq!(row(&p), [Side, Slot(1), Slot(0)]);
        p.move_pane(Side, 1);
        assert_eq!(row(&p), [Slot(1), Side, Slot(0)]);
        p.move_pane(Slot(1), -1); // can't: nothing changes
        assert_eq!(row(&p), [Slot(1), Side, Slot(0)]);
        // the sidebar keeps its place when panes close and open
        p.set(1, Sel::None);
        assert_eq!(row(&p), [Side, Slot(0)]);
    }

    #[test]
    fn solo_in_a_narrow_window_only() {
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Board(String::new()));
        assert_eq!(p.solo(1600.0), None);
        assert_eq!(p.solo(1280.0), Some(1)); // the last opened
        p.open_view(s("b"));
        assert_eq!(p.solo(1280.0), Some(0));
        // the new-chat screen takes the chat's pane and the layout stays as it is (the board keeps its place beside it)
        let before = p.root.clone();
        assert_eq!(p.open_view(Sel::New("proj".into())), 0);
        assert_eq!((p.solo(1800.0), &p.root), (None, &before));
        p.open_view(s("c"));
        assert_eq!((p.solo(1800.0), &p.root), (None, &before));
        let mut one = Panes::default(); one.open_view(s("a"));
        assert_eq!(one.solo(900.0), None);
    }

    #[test]
    fn view_limit() {
        let mut p = Panes::default();
        for i in 0..MAX_VIEWS + 3 { p.open_beside(&format!("c{i}")); }
        assert_eq!(p.open().len(), MAX_VIEWS);
        assert!(p.find(&s(&format!("c{}", MAX_VIEWS + 2))).is_some());
    }

    #[test]
    fn drop_on_an_edge_splits_in_halves() {
        let mut p = three(); // [Side, 0, 1, 2]
        p.place(Slot(2), Target::Pane(Slot(0)), Zone::Bottom);
        // 2 left the row and sits under 0, in the room 0 had
        assert_eq!(p.leaves(), [Side, Slot(0), Slot(2), Slot(1)]);
        let (a, b) = (rect_of(&p, Slot(0)), rect_of(&p, Slot(2)));
        assert!(a.left() == b.left() && a.bottom() < b.top() && (a.height() - b.height()).abs() < 1.0);
        // left of a pane in the same row: the row just gets one more child (no row inside a row)
        p.place(Slot(1), Target::Pane(Side), Zone::Left);
        assert!(matches!(&p.root, Node::Split { row: true, kids, .. } if kids.len() == 3 && kids[0] == Node::Leaf(Slot(1)) && kids[1] == Node::Leaf(Side)));
        // dropping a pane on itself, or anything on a pane that isn't there: nothing changes
        let was = p.clone();
        p.place(Slot(0), Target::Pane(Slot(0)), Zone::Left);
        p.place(Slot(0), Target::Pane(Slot(9)), Zone::Left);
        p.place(Slot(9), Target::Pane(Slot(0)), Zone::Left);
        assert_eq!(p, was);
    }

    #[test]
    fn drop_in_the_middle_makes_tabs() {
        let mut p = three();
        p.place(Slot(2), Target::Pane(Slot(0)), Zone::Center);
        assert_eq!(p.group_of(Slot(0)), Some(&vec![Slot(0), Slot(2)]));
        let l = p.layout(DOCK, None);
        // the dropped one is shown; the strip sits over it
        assert_eq!(l.strips.len(), 1);
        assert_eq!((l.strips[0].tabs.clone(), l.strips[0].active), (vec![Slot(0), Slot(2)], 1));
        assert!(l.panes.iter().any(|q| q.0 == Slot(2)) && !l.panes.iter().any(|q| q.0 == Slot(0)));
        let own = l.panes.iter().find(|q| q.0 == Slot(2)).unwrap();
        assert_eq!(own.1.top(), l.strips[0].rect.bottom());
        assert_eq!(own.2.top(), l.strips[0].rect.top());
        // a click on the other tab, ‹ › inside the group, a third tab
        p.activate(Slot(0));
        assert!(p.layout(DOCK, None).panes.iter().any(|q| q.0 == Slot(0)));
        assert!(p.can_move(Slot(0), 1) && !p.can_move(Slot(0), -1));
        p.place(Slot(1), Target::Pane(Slot(2)), Zone::Center);
        assert_eq!(p.group_of(Slot(1)).map(|g| g.len()), Some(3));
        // opening a view hidden behind another tab brings it to the front
        p.open_view(s("a"));
        assert!(p.layout(DOCK, None).panes.iter().any(|q| q.0 == Slot(0)));
        // out of the group, to the group's own edge
        p.place(Slot(0), Target::Pane(Slot(0)), Zone::Right);
        assert_eq!(p.group_of(Slot(0)), None);
        assert_eq!(p.group_of(Slot(1)).map(|g| g.len()), Some(2));
        // closing all but one tab folds the group away
        p.set(1, Sel::None);
        assert_eq!(row(&p), [Side, Slot(2), Slot(0)]);
        // the sidebar is never a tab
        let was = p.clone();
        p.place(Side, Target::Pane(Slot(0)), Zone::Center);
        p.place(Slot(0), Target::Pane(Side), Zone::Center);
        assert_eq!(p, was);
    }

    #[test]
    fn drop_on_the_docks_edge() {
        let mut p = three();
        p.place(Slot(1), Target::Root, Zone::Bottom);
        let (r, a) = (rect_of(&p, Slot(1)), rect_of(&p, Slot(0)));
        assert!(r.width() > 1190.0 && (r.height() - 800.0 * 0.25).abs() < 4.0 && a.bottom() < r.top());
        p.place(Slot(2), Target::Root, Zone::Left);
        assert_eq!(p.leaves()[0], Slot(2));
        assert!((rect_of(&p, Slot(2)).height() - 800.0).abs() < 0.1);
    }

    #[test]
    fn layout_fills_the_room_and_edges_resize() {
        let mut p = three();
        let l = p.layout(DOCK, None);
        assert_eq!((l.panes.len(), l.gaps.len(), l.strips.len()), (4, 3, 0));
        let w: f32 = l.panes.iter().map(|q| q.1.width()).sum();
        assert!((w + 3.0 * GAP - 1200.0).abs() < 0.01);
        // the edge between 0 and 1 dragged right by 50
        let (g, before) = (l.gaps[1].clone(), rect_of(&p, Slot(0)));
        assert_eq!(p.resize(&g, g.rect.center().x + 50.0), None);
        assert!((rect_of(&p, Slot(0)).width() - before.width() - 50.0).abs() < 0.5);
        assert!((rect_of(&p, Slot(2)).width() - before.width()).abs() < 0.5, "the others keep their width");
        // never below the minimum
        p.resize(&g, 5000.0);
        assert!((rect_of(&p, Slot(1)).width() - MIN_W).abs() < 0.5);
        // the sidebar at a fixed width: it keeps it, and its edge reports the new width instead of changing shares
        let l = p.layout(DOCK, Some(300.0));
        assert!((l.panes[0].1.width() - 300.0).abs() < 0.01);
        let was = p.clone();
        assert_eq!(p.resize(&l.gaps[0], 350.0 + GAP * 0.5), Some(350.0));
        assert_eq!(p, was);
        // a tiny window never panics
        p.layout(Rect::from_min_max(Pos2::ZERO, pos2(90.0, 40.0)), Some(300.0));
        // a column: stacked panes trade height
        p.place(Slot(2), Target::Pane(Slot(1)), Zone::Bottom);
        let l = p.layout(DOCK, None);
        let g = l.gaps.iter().find(|g| !g.row).unwrap().clone();
        p.resize(&g, 200.0);
        assert!((rect_of(&p, Slot(1)).height() - (200.0 - GAP * 0.5)).abs() < 0.5);
    }

    #[test]
    fn drop_zones() {
        let mut p = three();
        let l = p.layout(DOCK, None);
        let r = rect_of(&p, Slot(1));
        let at = |p: &Panes, l: &Placed, x: f32, y: f32, what| p.drop_at(l, DOCK, pos2(x, y), what).map(|d| (d.target, d.zone));
        // the middle of another pane: a tab; its outer quarter: a split on that side
        assert_eq!(at(&p, &l, r.center().x, 400.0, Some(Slot(0))), Some((Target::Pane(Slot(1)), Zone::Center)));
        assert_eq!(at(&p, &l, r.left() + 20.0, 400.0, Some(Slot(0))), Some((Target::Pane(Slot(1)), Zone::Left)));
        assert_eq!(at(&p, &l, r.center().x, 700.0, Some(Slot(0))), Some((Target::Pane(Slot(1)), Zone::Bottom)));
        let d = p.drop_at(&l, DOCK, pos2(r.center().x, 700.0), Some(Slot(0))).unwrap();
        assert!((d.rect.height() - r.height() * 0.5).abs() < 0.1 && d.rect.bottom() == r.bottom());
        // on itself: nothing; outside the dock: nothing; the sidebar: edges only, never a tab
        assert_eq!(at(&p, &l, r.center().x, 400.0, Some(Slot(1))), None);
        assert_eq!(at(&p, &l, 5000.0, 400.0, Some(Slot(0))), None);
        let side = rect_of(&p, Side);
        assert!(matches!(at(&p, &l, side.center().x, 400.0, Some(Slot(0))), Some((Target::Pane(Side), z)) if z != Zone::Center));
        assert!(matches!(at(&p, &l, r.center().x, 400.0, Some(Side)), Some((Target::Pane(Slot(1)), z)) if z != Zone::Center));
        // the dock's own edge; a pane that isn't docked yet (a tab pulled out of a chat) can go anywhere
        assert_eq!(at(&p, &l, 600.0, 796.0, Some(Slot(0))), Some((Target::Root, Zone::Bottom)));
        assert_eq!(at(&p, &l, r.center().x, 400.0, None), Some((Target::Pane(Slot(1)), Zone::Center)));
        // a tab group: its strip takes a tab; a member dropped on the group's middle or strip changes nothing, on its edge it leaves
        p.place(Slot(2), Target::Pane(Slot(1)), Zone::Center);
        let l = p.layout(DOCK, None);
        let sr = l.strips[0].rect;
        assert_eq!(at(&p, &l, sr.center().x, sr.center().y, Some(Slot(0))), Some((Target::Pane(Slot(2)), Zone::Center)));
        assert_eq!(at(&p, &l, sr.center().x, sr.center().y, Some(Slot(1))), None);
        assert_eq!(at(&p, &l, sr.center().x, 400.0, Some(Slot(1))), None);
        assert_eq!(at(&p, &l, sr.right() - 30.0, 400.0, Some(Slot(2))), Some((Target::Pane(Slot(2)), Zone::Right)));
    }

    #[test]
    fn prefs_round_trip_and_old_prefs() {
        let mut p = Panes::default();
        p.open_view(s("abc")); p.open_view(Sel::Term("D:\\x".into())); p.open_view(Sel::Tab("abc".into(), Tab::Activity)); p.move_pane(Side, 1); p.set_float(1, true);
        let v = serde_json::json!({ "dock": p.to_json() });
        let q = Panes::from_prefs(&v);
        assert_eq!(q, p);
        assert_eq!(row(&q), [Slot(0), Side, Slot(2)]);
        // the new-chat screen is not kept
        let mut n = Panes::default(); n.open_view(Sel::New("p".into()));
        let n2 = Panes::from_prefs(&serde_json::json!({ "dock": n.to_json() }));
        assert!(n2.open().is_empty());
        assert_eq!(row(&n2), [Side]);
        // an older build's two panes and column order
        let old = serde_json::json!({ "panes": { "views": ["s:id1", "usage"], "cols": ["b", "tree", "a"], "last": 1 } });
        let o = Panes::from_prefs(&old);
        assert_eq!((o.views.clone(), row(&o), o.last), (vec![s("id1"), Sel::Usage], vec![Slot(1), Side, Slot(0)], 1));
        // prefs from before panes: the one panel that was open
        assert_eq!(Panes::from_prefs(&serde_json::json!({ "lastSel": "b:D:\\p" })).views, [Sel::Board("D:\\p".into())]);
        assert_eq!(Panes::from_prefs(&serde_json::json!({})), Panes::default());
        // the dock of the build before this one (an `egui_tiles` tree under "tree"): the same views, in one row
        let tiles = serde_json::json!({ "dock": { "views": ["s:a", "usage"], "float": [false, false], "last": 1, "tree": { "root": 3, "tiles": { "tiles": {} } } } });
        let t = Panes::from_prefs(&tiles);
        assert_eq!((row(&t), t.last), (vec![Side, Slot(0), Slot(1)], 1));
    }

    #[test]
    fn nested_layouts_round_trip() {
        for how in [Arrange::Tabs, Arrange::Rows, Arrange::Grid] {
            let mut p = three();
            p.arrange(how);
            assert_eq!(p.leaves().len(), 4, "{how:?}");
            let q = Panes::from_prefs(&serde_json::json!({ "dock": p.to_json() }));
            assert_eq!(q, p, "{how:?}");
            // closing one keeps the group; closing all but one folds it away
            let mut r = q.clone(); r.set(1, Sel::None); r.set(2, Sel::None);
            assert_eq!(row(&r), [Side, Slot(0)], "{how:?}");
        }
    }

    #[test]
    fn broken_prefs_fall_back() {
        // a layout that names slots that aren't open, twice, and no sidebar: the open views are docked again beside a new sidebar
        let bad = serde_json::json!({ "dock": { "views": ["s:a", "", "usage"], "last": 0, "layout": { "Split": { "row": false, "kids": [{ "Leaf": { "Slot": 0 } }, { "Leaf": { "Slot": 0 } }, { "Leaf": { "Slot": 1 } }, { "Tabs": { "kids": [], "active": 4 } }], "shares": [0.0, -1.0] } } } });
        let q = Panes::from_prefs(&bad);
        assert_eq!(q.docked(), [0, 2]);
        let mut l = q.leaves(); l.sort_by_key(|p| match p { Side => 0, Slot(i) => i + 1 });
        assert_eq!(l, [Side, Slot(0), Slot(2)]);
        assert!(q.layout(DOCK, None).panes.iter().all(|p| p.1.width() > 50.0 && p.1.height() > 50.0));
        // garbage instead of a layout
        let g = Panes::from_prefs(&serde_json::json!({ "dock": { "views": ["usage"], "layout": { "root": 7, "tiles": "x" }, "last": 99, "float": ["no"] } }));
        assert_eq!((g.docked(), row(&g), g.last), (vec![0], vec![Side, Slot(0)], 0));
        // the sidebar saved inside a tab group: taken out
        let t = Panes::from_prefs(&serde_json::json!({ "dock": { "views": ["usage"], "layout": { "Tabs": { "kids": ["Side", { "Slot": 0 }], "active": 0 } } } }));
        assert_eq!(row(&t), [Side, Slot(0)]);
    }
}
