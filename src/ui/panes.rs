// The two panes of the home view (spec: mockups/ui-compact.html #3): which view each shows, the order of the three columns
// (sidebar tree, pane A, pane B), where a view opens the first time, and which panes fit the window. Pure; tested below.
// A new view kind is one more `Sel` case plus its line in `home_of` / `code` / `parse`.
use super::Sel;
use crate::home::Col;

/// Below this window width only one pane shows: the one opened last.
pub const NARROW_W: f32 = 1300.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Panes {
    /// What pane A (0) and pane B (1) show; `Sel::None` = closed.
    pub views: [Sel; 2],
    /// The columns left to right.
    pub cols: [Col; 3],
    /// The pane opened last: the one shown when only one fits, and the one Esc closes.
    pub last: usize,
}

impl Default for Panes { fn default() -> Self { Panes { views: [Sel::None, Sel::None], cols: [Col::Tree, Col::Pane(0), Col::Pane(1)], last: 0 } } }

/// The pane a view opens in the first time: chats and the new-chat screen in pane A, the rest in pane B.
pub fn home_of(s: &Sel) -> usize { match s { Sel::None | Sel::New(_) | Sel::Session(_) => 0, Sel::Board(_) | Sel::Usage | Sel::Term(_) | Sel::Git(_) => 1 } }

/// Two views that can't both be open: the same chat, or two of a kind (one Dev board, one Usage, one terminal pane, one new chat).
fn same_slot(a: &Sel, b: &Sel) -> bool { match (a, b) { (Sel::None, _) | (_, Sel::None) => false, (Sel::Session(x), Sel::Session(y)) => x == y, _ => std::mem::discriminant(a) == std::mem::discriminant(b) } }

/// ui-prefs form of a view ("" = none; the new-chat screen isn't kept).
pub fn code(s: &Sel) -> String { match s { Sel::Session(id) => format!("s:{id}"), Sel::Board(p) => format!("b:{p}"), Sel::Usage => "usage".into(), Sel::Term(p) => format!("t:{p}"), Sel::Git(p) => format!("g:{p}"), Sel::None | Sel::New(_) => String::new() } }
pub fn parse(c: &str) -> Sel {
    if let Some(id) = c.strip_prefix("s:") { return Sel::Session(id.into()); }
    if let Some(p) = c.strip_prefix("b:") { return Sel::Board(p.into()); }
    if let Some(p) = c.strip_prefix("t:") { return Sel::Term(p.into()); }
    if let Some(p) = c.strip_prefix("g:") { return Sel::Git(p.into()); }
    if c == "usage" { Sel::Usage } else { Sel::None }
}
fn col_code(c: Col) -> &'static str { match c { Col::Tree => "tree", Col::Pane(0) => "a", Col::Pane(_) => "b" } }

impl Panes {
    /// The pane showing this view (the same chat / the same kind), if any.
    pub fn find(&self, s: &Sel) -> Option<usize> { (0..2).find(|&i| same_slot(&self.views[i], s)) }
    pub fn has(&self, s: &Sel) -> bool { self.find(s).is_some() }

    /// Open a view: where it already is (a Dev board tab switch stays in its pane), else in its first-time pane. Returns the pane.
    pub fn open(&mut self, s: Sel) -> usize {
        if s == Sel::None { return self.last; }
        let i = self.find(&s).unwrap_or_else(|| home_of(&s));
        self.views[i] = s;
        self.last = i;
        i
    }
    /// A chat row's "open beside": the chat goes to pane B (and leaves pane A if it was there).
    pub fn open_beside(&mut self, id: &str) {
        let s = Sel::Session(id.to_string());
        if self.views[0] == s { self.views[0] = Sel::None; }
        self.views[1] = s;
        self.last = 1;
    }
    /// Put a view in one pane, whatever its first-time pane (restore, a chat's remapped id). A copy in the other pane closes.
    pub fn set(&mut self, i: usize, s: Sel) {
        if same_slot(&self.views[1 - i], &s) { self.views[1 - i] = Sel::None; }
        self.views[i] = s;
        if self.views[i] != Sel::None { self.last = i; } else if self.last == i { self.last = 1 - i; }
    }

    /// Which panes are drawn: the new-chat screen alone while it is open; in a window narrower than `NARROW_W`, only the one opened last.
    pub fn shown(&self, width: f32) -> [bool; 2] {
        let open = [self.views[0] != Sel::None, self.views[1] != Sel::None];
        if let Some(i) = (0..2).find(|&i| matches!(self.views[i], Sel::New(_))) { return [i == 0, i == 1]; }
        if open[0] && open[1] && width < NARROW_W { let l = self.last.min(1); return [l == 0, l == 1]; }
        open
    }
    /// The drawn columns in order (closed panes left out).
    fn drawn(&self, shown: [bool; 2]) -> Vec<Col> { self.cols.iter().copied().filter(|c| match c { Col::Tree => true, Col::Pane(i) => shown[*i] }).collect() }
    /// Can this column move one place left (-1) / right (+1) among the drawn ones?
    pub fn can_move(&self, c: Col, dir: i32, shown: [bool; 2]) -> bool {
        let d = self.drawn(shown);
        d.iter().position(|x| *x == c).is_some_and(|p| { let q = p as i32 + dir; q >= 0 && (q as usize) < d.len() })
    }
    /// Swap the column with its drawn neighbour on that side (a closed pane in between keeps its place).
    pub fn move_col(&mut self, c: Col, dir: i32, shown: [bool; 2]) {
        if !self.can_move(c, dir, shown) { return; }
        let d = self.drawn(shown);
        let p = d.iter().position(|x| *x == c).unwrap();
        let other = d[(p as i32 + dir) as usize];
        let (a, b) = (self.cols.iter().position(|x| *x == c).unwrap(), self.cols.iter().position(|x| *x == other).unwrap());
        self.cols.swap(a, b);
    }

    /// ui-prefs: `{"views": [a, b], "cols": ["tree","a","b"], "last": 0}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "views": [code(&self.views[0]), code(&self.views[1])], "cols": self.cols.iter().map(|c| col_code(*c)).collect::<Vec<_>>(), "last": self.last })
    }
    /// From ui-prefs: the `panes` object, else (prefs from before panes) the one `lastSel` panel, in its first-time pane.
    pub fn from_prefs(v: &serde_json::Value) -> Self {
        let mut p = Panes::default();
        let o = &v["panes"];
        if o.is_object() {
            for i in 0..2 { if let Some(c) = o["views"][i].as_str() { p.views[i] = parse(c); } }
            let cols: Vec<Col> = o["cols"].as_array().into_iter().flatten().filter_map(|c| match c.as_str()? { "tree" => Some(Col::Tree), "a" => Some(Col::Pane(0)), "b" => Some(Col::Pane(1)), _ => None }).collect();
            let all = [Col::Tree, Col::Pane(0), Col::Pane(1)];
            if cols.len() == 3 && all.iter().all(|c| cols.contains(c)) { p.cols = [cols[0], cols[1], cols[2]]; }
            p.last = o["last"].as_u64().map_or(0, |l| (l as usize).min(1));
        } else if let Some(c) = v["lastSel"].as_str() { p.open(parse(c)); }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(id: &str) -> Sel { Sel::Session(id.into()) }
    const BOTH: [bool; 2] = [true, true];

    #[test]
    fn first_time_rules() {
        let mut p = Panes::default();
        assert_eq!(p.open(s("a")), 0);
        assert_eq!(p.open(Sel::Board(String::new())), 1);
        assert_eq!(p.views, [s("a"), Sel::Board(String::new())]);
        // another chat replaces the chat in A; the board stays
        p.open(s("b"));
        assert_eq!(p.views, [s("b"), Sel::Board(String::new())]);
        // Usage takes B (one pane for the side views), a board tab switch stays where the board is
        p.open(Sel::Usage);
        assert_eq!(p.views[1], Sel::Usage);
        p.open(Sel::Board("x".into()));
        assert_eq!(p.views[1], Sel::Board("x".into()));
        p.open(Sel::Board("y".into()));
        assert_eq!(p.views[1], Sel::Board("y".into()));
        assert_eq!(p.last, 1);
        assert_eq!(p.open(Sel::Term("proj".into())), 1);
    }

    #[test]
    fn open_beside_and_reopen_stays() {
        let mut p = Panes::default();
        p.open(s("a"));
        p.open_beside("b");
        assert_eq!(p.views, [s("a"), s("b")]);
        // clicking the chat that is already beside keeps it there (never twice)
        assert_eq!(p.open(s("b")), 1);
        assert_eq!(p.views, [s("a"), s("b")]);
        // open beside the chat that is in A: it moves over, A closes
        p.open_beside("a");
        assert_eq!(p.views, [Sel::None, s("a")]);
        assert_eq!(p.shown(2000.0), [false, true]);
    }

    #[test]
    fn a_view_stays_in_the_pane_it_was_put_in() {
        let mut p = Panes::default();
        p.set(0, Sel::Usage); // e.g. restored from prefs
        assert_eq!(p.open(Sel::Usage), 0);
        p.set(1, Sel::Usage); // moved over: the copy in A closes
        assert_eq!(p.views, [Sel::None, Sel::Usage]);
    }

    #[test]
    fn close_and_last() {
        let mut p = Panes::default();
        p.open(s("a")); p.open(Sel::Usage);
        assert_eq!(p.last, 1);
        p.set(1, Sel::None);
        assert_eq!((p.views[1].clone(), p.last), (Sel::None, 0));
        p.set(0, Sel::None);
        assert_eq!(p.shown(2000.0), [false, false]);
    }

    #[test]
    fn narrow_window_and_new_chat() {
        let mut p = Panes::default();
        p.open(s("a")); p.open(Sel::Board(String::new()));
        assert_eq!(p.shown(1600.0), BOTH);
        assert_eq!(p.shown(1280.0), [false, true]); // the last opened
        p.open(s("b"));
        assert_eq!(p.shown(1280.0), [true, false]);
        // new chat: full width while open, the board comes back after
        p.open(Sel::New("proj".into()));
        assert_eq!(p.shown(1800.0), [true, false]);
        p.open(s("c"));
        assert_eq!(p.shown(1800.0), BOTH);
    }

    #[test]
    fn move_columns() {
        let mut p = Panes::default();
        p.open(s("a")); p.open(Sel::Board(String::new()));
        assert!(!p.can_move(Col::Tree, -1, BOTH) && p.can_move(Col::Tree, 1, BOTH));
        assert!(!p.can_move(Col::Pane(1), 1, BOTH));
        p.move_col(Col::Pane(1), -1, BOTH);
        assert_eq!(p.cols, [Col::Tree, Col::Pane(1), Col::Pane(0)]);
        p.move_col(Col::Tree, 1, BOTH);
        assert_eq!(p.cols, [Col::Pane(1), Col::Tree, Col::Pane(0)]);
        // a move that can't happen changes nothing
        p.move_col(Col::Pane(1), -1, BOTH);
        assert_eq!(p.cols, [Col::Pane(1), Col::Tree, Col::Pane(0)]);
        // with B closed, A swaps with the tree (B keeps its place)
        p.set(1, Sel::None);
        p.move_col(Col::Pane(0), -1, [true, false]);
        assert_eq!(p.cols, [Col::Pane(1), Col::Pane(0), Col::Tree]);
    }

    #[test]
    fn prefs_round_trip_and_old_prefs() {
        let mut p = Panes::default();
        p.open(s("abc")); p.open(Sel::Term("D:\\x".into())); p.move_col(Col::Pane(0), -1, BOTH);
        let v = serde_json::json!({ "panes": p.to_json() });
        assert_eq!(Panes::from_prefs(&v), p);
        // the new-chat screen is not kept
        let mut n = Panes::default(); n.open(Sel::New("p".into()));
        assert_eq!(Panes::from_prefs(&serde_json::json!({ "panes": n.to_json() })).views, [Sel::None, Sel::None]);
        // prefs from before panes: the one panel that was open, in its first-time pane
        assert_eq!(Panes::from_prefs(&serde_json::json!({ "lastSel": "b:D:\\p" })).views, [Sel::None, Sel::Board("D:\\p".into())]);
        assert_eq!(Panes::from_prefs(&serde_json::json!({ "lastSel": "s:id1" })).views, [s("id1"), Sel::None]);
        assert_eq!(Panes::from_prefs(&serde_json::json!({})), Panes::default());
        // broken column lists fall back to the default order
        assert_eq!(Panes::from_prefs(&serde_json::json!({ "panes": { "cols": ["a", "a", "tree"] } })).cols, Panes::default().cols);
    }
}
