//! Defers automatic blur only for an active Ctrl gesture. Explicit hide clears it.
use std::time::{Duration, Instant};

const DROP_HANDOFF: Duration = Duration::from_millis(96);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum BlurHold {
    #[default]
    Off,
    Held,
    Released(Instant),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Step { Stop, Retain, Hide }

impl BlurHold {
    pub fn active(self) -> bool { self != Self::Off }

    pub fn tick(&mut self, now: Instant, eligible: bool, active: bool, down: bool) -> Step {
        if !self.active() || !eligible || active {
            *self = Self::Off;
            return Step::Stop;
        }
        if down {
            *self = Self::Held;
            return Step::Retain;
        }
        match *self {
            Self::Held => {
                // Ctrl up may arrive just before the shell submits its drop.
                *self = Self::Released(now + DROP_HANDOFF);
                Step::Retain
            }
            Self::Released(deadline) if now < deadline => Step::Retain,
            _ => {
                *self = Self::Off;
                Step::Hide
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn holds_unfocused_through_drop_and_releases_without_local_key_up() {
        let t = Instant::now();
        let mut state = BlurHold::Held;
        assert_eq!(state.tick(t, true, false, true), Step::Retain);
        assert_eq!(state.tick(t, true, false, false), Step::Retain);
        assert_eq!(state.tick(t + DROP_HANDOFF - Duration::from_millis(1), true, false, false), Step::Retain);
        assert_eq!(state.tick(t + DROP_HANDOFF, true, false, false), Step::Hide);
        assert!(!state.active());
    }
    #[test]
    fn focus_reacquisition_and_changed_policy_cancel_without_hiding() {
        let t=Instant::now();
        for (eligible, active) in [(true,true),(false,false)] {
            let mut state=BlurHold::Held;
            assert_eq!(state.tick(t,eligible,active,true), Step::Stop);
            assert!(!state.active());
        }
        let mut state=BlurHold::Off;
        assert_eq!(state.tick(t,true,false,true),Step::Stop,"idle state cannot start polling");
    }
}
