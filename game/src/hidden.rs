use crate::{rank, ChatInfo};

/// "2 need you, 1 working" for the chats the roster hides; None when none of them is either.
pub(crate) fn hidden_summary<'a>(chats: impl Iterator<Item = &'a ChatInfo>) -> Option<String> {
    let (mut you, mut busy) = (0, 0);
    for c in chats { match rank(c) { 0 => you += 1, 2 => busy += 1, _ => {} } }
    let mut parts = Vec::new();
    if you > 0 { parts.push(format!("{you} need you")); }
    if busy > 0 { parts.push(format!("{busy} working")); }
    if parts.is_empty() { None } else { Some(parts.join(", ")) }
}

/// The "+N more" tooltip summary counts hidden chats that are working and that need you.
#[test]
fn hidden_summary_counts_busy_and_you() {
    use crate::world::Level;
    let mk = |level: Level, live: bool| ChatInfo { level, live, ..Default::default() };
    let v = [mk(Level::You, true), mk(Level::Busy, true), mk(Level::Busy, false), mk(Level::Ready, true), mk(Level::You, true)];
    let refs: Vec<&ChatInfo> = v.iter().collect();
    assert_eq!(hidden_summary(refs.iter().copied()), Some("2 need you, 1 working".to_string()));
    assert_eq!(hidden_summary(refs[3..4].iter().copied()), None);
    assert_eq!(hidden_summary(refs[1..2].iter().copied()), Some("1 working".to_string()));
    assert_eq!(hidden_summary(std::iter::empty()), None);
    assert_eq!(hidden_summary(refs[0..1].iter().copied()), Some("1 need you".to_string()));
}
