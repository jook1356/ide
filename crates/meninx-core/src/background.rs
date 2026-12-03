//! Background work that must not compete with the user's (`docs/branch-badge.md`): the
//! processes a thread starts inside [`run`] get a lower priority, so the session list's
//! checks never slow down a build or a test run.
//!
//! Only Windows lowers it for now (`BELOW_NORMAL_PRIORITY_CLASS`); see `docs/platforms.md`.

use std::cell::Cell;

thread_local! {
    static BACKGROUND: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with the processes it starts on this thread at a lower priority.
pub fn run<T>(f: impl FnOnce() -> T) -> T {
    let before = BACKGROUND.with(|b| b.replace(true));
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            BACKGROUND.with(|b| b.set(self.0));
        }
    }
    let _restore = Restore(before);
    f()
}

/// Whether this thread is inside [`run`].
pub fn active() -> bool {
    BACKGROUND.with(Cell::get)
}

/// The creation flags of a process started without a console window: `CREATE_NO_WINDOW`, plus
/// `BELOW_NORMAL_PRIORITY_CLASS` inside [`run`].
#[cfg(windows)]
pub fn no_window_flags() -> u32 {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    if active() {
        CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    } else {
        CREATE_NO_WINDOW
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_inside_run_and_restored_after() {
        assert!(!active());
        let inner = run(|| {
            let nested = run(active);
            (active(), nested)
        });
        assert_eq!(inner, (true, true));
        assert!(!active());
        #[cfg(windows)]
        {
            assert_eq!(no_window_flags(), 0x0800_0000);
            assert_eq!(run(no_window_flags), 0x0800_4000);
        }
    }
}
