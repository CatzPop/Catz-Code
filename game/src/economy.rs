// Matter income: a pure function from what happened since the last snapshot to Matter earned.

/// Tokens fed to the hole per 1 Matter.
pub const TOKENS_PER_MATTER: u64 = 50_000;
/// Matter for one chat that went Busy -> Ready.
pub const CHAT_DONE: u64 = 1;
/// Matter for one board step that turned Done.
pub const STEP_DONE: u64 = 3;

/// What happened since the last snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events { pub tokens: u64, pub chats_done: u32, pub steps_done: u32 }

/// Matter earned by `ev`. `carry` holds the tokens not yet worth a whole Matter (kept between calls, always < TOKENS_PER_MATTER after).
pub fn income(ev: Events, carry: &mut u64) -> u64 {
    *carry = carry.saturating_add(ev.tokens);
    let from_tokens = *carry / TOKENS_PER_MATTER;
    *carry %= TOKENS_PER_MATTER;
    from_tokens
        .saturating_add(ev.chats_done as u64 * CHAT_DONE)
        .saturating_add(ev.steps_done as u64 * STEP_DONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_earns_nothing() { let mut c = 0; assert_eq!(income(Events::default(), &mut c), 0); assert_eq!(c, 0); }

    #[test]
    fn chat_and_step_values() {
        let mut c = 0;
        assert_eq!(income(Events { chats_done: 2, steps_done: 1, ..Default::default() }, &mut c), 2 * CHAT_DONE + STEP_DONE);
    }

    #[test]
    fn tokens_carry_over() {
        let mut c = 0;
        let ev = Events { tokens: TOKENS_PER_MATTER / 4, ..Default::default() };
        let total: u64 = (0..8).map(|_| income(ev, &mut c)).sum();
        assert_eq!(total, 2);
        assert_eq!(c, 0);
        assert_eq!(income(Events { tokens: TOKENS_PER_MATTER * 3 + 5, ..Default::default() }, &mut c), 3);
        assert_eq!(c, 5);
    }

    #[test]
    fn exact_multiple_leaves_no_carry() {
        let mut c = 0;
        assert_eq!(income(Events { tokens: TOKENS_PER_MATTER * 2, ..Default::default() }, &mut c), 2);
        assert_eq!(c, 0);
        assert_eq!(income(Events { tokens: TOKENS_PER_MATTER - 1, ..Default::default() }, &mut c), 0);
        assert_eq!(c, TOKENS_PER_MATTER - 1);
    }

    #[test]
    fn no_overflow() { let mut c = u64::MAX; let _ = income(Events { tokens: u64::MAX, chats_done: u32::MAX, steps_done: u32::MAX }, &mut c); assert!(c < TOKENS_PER_MATTER); }
}
