//! Autosave machine. U10 owns this.
//!
//! Explicit states, latest-wins debounce, flush points. No filesystem work happens in a handler.

use rune::Tx;

use crate::app::AppState;

#[derive(Default)]
pub enum SaveMachine {
    #[default]
    Idle,
    Dirty {
        attempt: u64,
    },
    Writing {
        attempt: u64,
    },
}

/// Write any dirty document now (blur, ⌘S, section change, close, quit).
pub fn flush(_s: &mut AppState, _tx: &mut Tx) {}
