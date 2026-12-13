// The dock of the home view: every open view (chat, a chat's Activity / Commands / Console / Plan tab, new chat, Dev board, Usage,
// terminal, Git) sits in a slot; a slot is either docked in the tile tree (`egui_tiles`: splits, tab groups, drag to rearrange)
// next to the sidebar, or popped out into its own window. Pure (no drawing); tested below.
// A new view kind is one more `Sel` case plus its line in `same_slot` / `code` / `parse`.
use super::Sel;
use crate::home_layout::Tab;
use eframe::egui;
use egui_tiles::{Container, Tile, TileId, Tree};

/// Below this window width only one pane shows beside the sidebar: the one opened last.
pub const NARROW_W: f32 = 1300.0;
/// Most views open at once (docked + popped out); the oldest docked one gives way after that.
pub const MAX_VIEWS: usize = 12;

/// A leaf of the dock tree: the sidebar (projects tree) or a view slot (index into `Panes::views`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Pane { Side, Slot(usize) }

#[derive(Clone, Debug, PartialEq)]
pub struct Panes {
    /// What each slot shows; `Sel::None` = free. A slot's index never changes while its view is open (widget ids hang on it).
    pub views: Vec<Sel>,
    /// Slots popped out into their own window (same length as `views`).
    pub float: Vec<bool>,
    /// Where the sidebar and the docked slots sit. Always holds `Pane::Side`.
    pub tree: Tree<Pane>,
    /// The slot opened last: the one shown alone in a narrow window, and the one Esc closes.
    pub last: usize,
}

fn tree_id() -> egui::Id { egui::Id::new("catz_dock") }
fn side_only() -> Tree<Pane> { Tree::new_horizontal(tree_id(), vec![Pane::Side]) }

impl Default for Panes { fn default() -> Self { Panes { views: vec![], float: vec![], tree: side_only(), last: 0 } } }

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

fn tab_code(t: Tab) -> &'static str { match t { Tab::Activity => "activity", Tab::Commands => "commands", Tab::Console => "console", Tab::Plan => "plan", Tab::Terminal => "terminal" } }
pub fn tab_parse(c: &str) -> Option<Tab> { Tab::ALL.into_iter().find(|t| tab_code(*t) == c) }

/// ui-prefs form of a view ("" = none; the new-chat screen isn't kept).
pub fn code(s: &Sel) -> String {
    match s { Sel::Session(id) => format!("s:{id}"), Sel::Tab(id, t) => format!("i:{}:{id}", tab_code(*t)), Sel::Board(p) => format!("b:{p}"), Sel::Usage => "usage".into(), Sel::Term(p) => format!("t:{p}"), Sel::Git(p) => format!("g:{p}"), Sel::None | Sel::New(_) => String::new() }
}
pub fn parse(c: &str) -> Sel {
    if let Some(id) = c.strip_prefix("s:") { return Sel::Session(id.into()); }
    if let Some(r) = c.strip_prefix("i:") { return r.split_once(':').and_then(|(t, id)| Some(Sel::Tab(id.into(), tab_parse(t)?))).unwrap_or(Sel::None); }
    if let Some(p) = c.strip_prefix("b:") { return Sel::Board(p.into()); }
    if let Some(p) = c.strip_prefix("t:") { return Sel::Term(p.into()); }
    if let Some(p) = c.strip_prefix("g:") { return Sel::Git(p.into()); }
    if c == "usage" { Sel::Usage } else { Sel::None }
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

    fn tile_of(&self, p: Pane) -> Option<TileId> { self.tree.tiles.find_pane(&p) }
    /// A free slot (reused, else a new one at the end). Past `MAX_VIEWS` the oldest docked view that isn't the last opened closes.
    fn alloc(&mut self) -> usize {
        if self.open().len() >= MAX_VIEWS { if let Some(old) = self.docked().into_iter().find(|&i| i != self.last) { self.close(old); } }
        if let Some(i) = (0..self.views.len()).find(|&i| !self.is_open(i)) { return i; }
        self.views.push(Sel::None); self.float.push(false);
        self.views.len() - 1
    }
    /// Put slot `i` into the dock: at the right end of the top row (a root that isn't a row is wrapped in one).
    fn dock(&mut self, i: usize) {
        if self.tile_of(Pane::Slot(i)).is_some() { return; }
        let t = self.tree.tiles.insert_pane(Pane::Slot(i));
        match self.tree.root {
            None => self.tree.root = Some(t),
            Some(r) => {
                if let Some(Tile::Container(Container::Linear(l))) = self.tree.tiles.get_mut(r) { if l.dir == egui_tiles::LinearDir::Horizontal { l.add_child(t); return; } }
                self.tree.root = Some(self.tree.tiles.insert_horizontal_tile(vec![r, t]));
            }
        }
    }
    /// Take slot `i` out of the dock (containers left with one child fold away).
    fn undock(&mut self, i: usize) {
        let Some(t) = self.tile_of(Pane::Slot(i)) else { return };
        if self.tree.root == Some(t) { self.tree.root = None; }
        self.tree.remove_recursively(t);
        self.tree.simplify(&simplify());
        self.ensure_side();
    }
    fn ensure_side(&mut self) {
        if self.tile_of(Pane::Side).is_some() && self.tree.root.is_some() { return; }
        let t = self.tree.tiles.insert_pane(Pane::Side);
        self.tree.root = Some(match self.tree.root { Some(r) => self.tree.tiles.insert_horizontal_tile(vec![t, r]), None => self.tree.tiles.insert_horizontal_tile(vec![t]) });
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
    /// A view in a new pane of its own (a tab pulled out of a chat). Returns its slot.
    pub fn open_new(&mut self, s: Sel) -> usize { let i = self.alloc(); self.set(i, s); i }
    /// The id the dock tracks a docked slot's drag by (`egui_tiles` asks egui which id is being dragged).
    pub fn drag_id(&self, i: usize) -> Option<egui::Id> { self.tile_of(Pane::Slot(i)).map(|t| t.egui_id(self.tree.id())) }
    /// A chat row's "open beside": the chat in a pane of its own (it stays where it is when already open).
    pub fn open_beside(&mut self, id: &str) {
        let s = Sel::Session(id.to_string());
        let i = match self.find(&s) { Some(i) => i, None => self.alloc() };
        self.set(i, s);
    }
    /// Put a view in one slot (restore, a chat's remapped id, a tab switch); `Sel::None` closes it. A copy of the view elsewhere closes.
    pub fn set(&mut self, i: usize, s: Sel) {
        if s == Sel::None { self.close(i); return; }
        while self.views.len() <= i { self.views.push(Sel::None); self.float.push(false); }
        for o in 0..self.views.len() { if o != i && same_slot(&self.views[o], &s) { self.close(o); } }
        self.views[i] = s;
        if !self.float[i] { self.dock(i); }
        self.last = i;
    }
    /// Pop a docked view out into its own window, or dock a popped-out one again.
    pub fn set_float(&mut self, i: usize, float: bool) {
        if !self.is_open(i) || self.float[i] == float { return; }
        self.float[i] = float;
        if float { self.undock(i); if self.last == i { self.last = self.docked().last().copied().unwrap_or(i); } } else { self.dock(i); self.last = i; }
    }

    /// The one slot drawn beside the sidebar instead of the whole dock: the new-chat screen while it is open; in a window narrower
    /// than `NARROW_W` with several docked views, the one opened last.
    pub fn solo(&self, width: f32) -> Option<usize> {
        let d = self.docked();
        if let Some(i) = d.iter().copied().find(|&i| matches!(self.views[i], Sel::New(_))) { return Some(i); }
        if d.len() > 1 && width < NARROW_W { return Some(if d.contains(&self.last) { self.last } else { d[d.len() - 1] }); }
        None
    }

    /// A tile's place among its siblings (children of a row, a column or a tab group).
    fn siblings(&self, p: Pane) -> Option<(TileId, Vec<TileId>, usize)> {
        let t = self.tile_of(p)?;
        let parent = self.tree.tiles.parent_of(t)?;
        let kids = match self.tree.tiles.get(parent)? { Tile::Container(Container::Linear(l)) => l.children.clone(), Tile::Container(Container::Tabs(tb)) => tb.children.clone(), _ => return None };
        let at = kids.iter().position(|k| *k == t)?;
        Some((parent, kids, at))
    }
    /// Can this pane move one place towards the start (-1) / the end (+1) of its row, column or tab group?
    pub fn can_move(&self, p: Pane, dir: i32) -> bool { self.siblings(p).is_some_and(|(_, kids, at)| { let q = at as i32 + dir; q >= 0 && (q as usize) < kids.len() }) }
    /// Swap the pane with its neighbour on that side (the header's ‹ ›; dragging the header does the rest).
    pub fn move_pane(&mut self, p: Pane, dir: i32) {
        if !self.can_move(p, dir) { return; }
        let Some((parent, _, at)) = self.siblings(p) else { return };
        let to = (at as i32 + dir) as usize;
        match self.tree.tiles.get_mut(parent) { Some(Tile::Container(Container::Linear(l))) => l.children.swap(at, to), Some(Tile::Container(Container::Tabs(tb))) => tb.children.swap(at, to), _ => {} }
    }

    /// `--shot --dock tabs|rows|grid`: every docked view in one tab group / one column / a grid beside the sidebar (what dragging
    /// can build; a shot can't drag).
    pub fn arrange(&mut self, kind: egui_tiles::ContainerKind) {
        let mut tiles = egui_tiles::Tiles::default();
        let side = tiles.insert_pane(Pane::Side);
        let kids: Vec<TileId> = self.docked().into_iter().map(|i| tiles.insert_pane(Pane::Slot(i))).collect();
        let group = tiles.insert_container(Container::new(kind, kids));
        let root = tiles.insert_horizontal_tile(vec![side, group]);
        self.tree = Tree::new(tree_id(), root, tiles);
        self.sanitize();
    }

    /// Make the pieces agree (after loading prefs, and after the tree was edited by dragging): the tree holds the sidebar once and
    /// exactly the open, docked slots; everything else is dropped or docked.
    pub fn sanitize(&mut self) {
        self.float.resize(self.views.len(), false);
        let mut seen = std::collections::HashSet::new();
        let bad: Vec<TileId> = self.tree.tiles.iter().filter_map(|(id, t)| match t { Tile::Pane(p) => { let ok = match p { Pane::Side => true, Pane::Slot(i) => self.is_open(*i) && !self.is_float(*i) } && seen.insert(*p); if ok { None } else { Some(*id) } } _ => None }).collect();
        for t in bad { if self.tree.root == Some(t) { self.tree.root = None; } self.tree.remove_recursively(t); }
        self.tree.simplify(&simplify());
        self.ensure_side();
        for i in self.docked() { self.dock(i); }
        if !self.is_open(self.last) { self.last = self.docked().last().copied().or(self.open().last().copied()).unwrap_or(0); }
    }

    /// ui-prefs `dock`: `{"views": [codes], "float": [bools], "tree": <egui_tiles tree>, "last": n}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "views": self.views.iter().map(code).collect::<Vec<_>>(), "float": self.float, "tree": serde_json::to_value(&self.tree).unwrap_or(serde_json::Value::Null), "last": self.last })
    }
    /// From ui-prefs: the `dock` object; else the two panes of an older build (`panes`: views a/b + the column order); else (before
    /// panes) the one `lastSel` panel. Anything that doesn't parse or doesn't add up falls back to the default layout.
    pub fn from_prefs(v: &serde_json::Value) -> Self {
        let mut p = Panes::default();
        let (d, o) = (&v["dock"], &v["panes"]);
        if d.is_object() {
            p.views = d["views"].as_array().into_iter().flatten().take(64).map(|c| c.as_str().map_or(Sel::None, parse)).collect();
            p.float = d["float"].as_array().into_iter().flatten().map(|f| f.as_bool().unwrap_or(false)).collect();
            if let Ok(t) = serde_json::from_value::<Tree<Pane>>(d["tree"].clone()) { if tree_ok(&t) { p.tree = t; p.tree.tiles.recompute_next_tile_id(); } }
            p.last = d["last"].as_u64().unwrap_or(0) as usize;
            p.sanitize();
        } else if o.is_object() {
            let views: Vec<Sel> = (0..2).map(|i| o["views"][i].as_str().map_or(Sel::None, parse)).collect();
            let cols: Vec<&str> = o["cols"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
            let order: Vec<&str> = if cols.len() == 3 && ["tree", "a", "b"].iter().all(|c| cols.contains(c)) { cols } else { vec!["tree", "a", "b"] };
            p.views = views; p.float = vec![false; 2];
            let mut kids = vec![];
            for c in order { match c { "tree" => kids.push(Pane::Side), "a" if p.is_open(0) => kids.push(Pane::Slot(0)), "b" if p.is_open(1) => kids.push(Pane::Slot(1)), _ => {} } }
            p.tree = Tree::new_horizontal(tree_id(), kids);
            p.last = o["last"].as_u64().map_or(0, |l| (l as usize).min(1));
            p.sanitize();
        } else if let Some(c) = v["lastSel"].as_str() { p.open_view(parse(c)); }
        p
    }
}

/// How the dock tree tidies itself: empty containers and containers with one child fold away, a lone pane has no tab strip.
pub fn simplify() -> egui_tiles::SimplificationOptions { egui_tiles::SimplificationOptions { all_panes_must_have_tabs: false, ..Default::default() } }

/// A loaded tree is usable when it has a root, every container's children exist, and nothing is reachable twice (no cycles).
fn tree_ok(t: &Tree<Pane>) -> bool {
    let Some(root) = t.root else { return false };
    let (mut seen, mut todo) = (std::collections::HashSet::new(), vec![root]);
    while let Some(id) = todo.pop() {
        if !seen.insert(id) || seen.len() > 512 { return false; }
        match t.tiles.get(id) { None => return false, Some(Tile::Container(c)) => todo.extend(c.children().copied()), Some(Tile::Pane(_)) => {} }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(id: &str) -> Sel { Sel::Session(id.into()) }
    /// The panes of the top row, left to right (None when the root isn't one flat row).
    fn row(p: &Panes) -> Vec<Pane> {
        if let Some(Tile::Pane(x)) = p.tree.root.and_then(|r| p.tree.tiles.get(r)) { return vec![*x]; } // a lone pane is the root itself
        let Some(Tile::Container(Container::Linear(l))) = p.tree.root.and_then(|r| p.tree.tiles.get(r)) else { return vec![] };
        l.children.iter().filter_map(|c| p.tree.tiles.get_pane(c).copied()).collect()
    }
    use Pane::{Side, Slot};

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
        // a tab pulled out of the tab row: a new pane the dock can drag
        let t = p.open_new(Sel::Tab("c".into(), Tab::Terminal));
        assert!(p.drag_id(t).is_some() && p.docked().contains(&t));
        p.set_float(t, true);
        assert!(p.drag_id(t).is_none());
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
    fn close_frees_the_slot_and_the_tile() {
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Usage); p.open_view(Sel::Git(String::new()));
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
    fn solo_in_a_narrow_window_and_for_new_chat() {
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Board(String::new()));
        assert_eq!(p.solo(1600.0), None);
        assert_eq!(p.solo(1280.0), Some(1)); // the last opened
        p.open_view(s("b"));
        assert_eq!(p.solo(1280.0), Some(0));
        p.open_view(Sel::New("proj".into())); // takes the chat's pane, drawn alone
        assert_eq!(p.solo(1800.0), Some(0));
        p.open_view(s("c"));
        assert_eq!(p.solo(1800.0), None);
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
    fn prefs_round_trip_and_old_prefs() {
        let mut p = Panes::default();
        p.open_view(s("abc")); p.open_view(Sel::Term("D:\\x".into())); p.open_view(Sel::Tab("abc".into(), Tab::Activity)); p.move_pane(Side, 1); p.set_float(1, true);
        let v = serde_json::json!({ "dock": p.to_json() });
        let q = Panes::from_prefs(&v);
        assert_eq!((q.views.clone(), q.float.clone(), q.last, row(&q)), (p.views.clone(), p.float.clone(), p.last, row(&p)));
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
    }

    #[test]
    fn nested_layouts_round_trip() {
        for kind in [egui_tiles::ContainerKind::Tabs, egui_tiles::ContainerKind::Vertical, egui_tiles::ContainerKind::Grid] {
            let mut p = Panes::default();
            p.open_view(s("a")); p.open_view(Sel::Usage); p.open_view(Sel::Git(String::new()));
            p.arrange(kind);
            let q = Panes::from_prefs(&serde_json::json!({ "dock": p.to_json() }));
            assert_eq!(q, p, "{kind:?}");
            // closing one keeps the group; closing all but one folds it away
            let mut r = q.clone(); r.set(1, Sel::None); r.set(2, Sel::None);
            assert_eq!(row(&r), [Side, Slot(0)], "{kind:?}");
        }
    }

    #[test]
    fn broken_prefs_fall_back() {
        // a tree that names slots that aren't open, twice, and no sidebar: the open views are docked again beside a new sidebar
        let mut p = Panes::default();
        p.open_view(s("a")); p.open_view(Sel::Usage);
        let mut j = p.to_json();
        j["views"] = serde_json::json!(["s:a", "", "usage"]); // slot 1 is now empty, slot 2 isn't in the tree
        let q = Panes::from_prefs(&serde_json::json!({ "dock": j }));
        assert_eq!(q.docked(), [0, 2]);
        assert!(row(&q).contains(&Side) && row(&q).contains(&Slot(0)) && row(&q).contains(&Slot(2)) && !row(&q).contains(&Slot(1)));
        // garbage instead of a tree
        let g = Panes::from_prefs(&serde_json::json!({ "dock": { "views": ["usage"], "tree": { "root": 7, "tiles": "x" }, "last": 99, "float": ["no"] } }));
        assert_eq!((g.docked(), row(&g), g.last), (vec![0], vec![Side, Slot(0)], 0));
        // a root that points at a missing tile
        let mut j2 = p.to_json(); j2["tree"]["root"] = serde_json::json!(4242);
        assert_eq!(row(&Panes::from_prefs(&serde_json::json!({ "dock": j2 }))), [Side, Slot(0), Slot(1)]);
    }
}
