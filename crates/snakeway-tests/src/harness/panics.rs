//! A process-wide panic counter for tests that must prove no panic happened.
//!
//! The in-process proxy runs each connection in its own task. A panic in a
//! task stays in its join handle, the listener keeps serving, and the test
//! sees nothing. The counter wraps the panic hook, so it sees every panic in
//! the process. Nextest runs each test in its own process, so the count
//! belongs to one test.

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

static INSTALL: Once = Once::new();
static PANICS: AtomicUsize = AtomicUsize::new(0);

/// Installs the counter once, keeping the existing hook, and returns the
/// count so far.
pub fn panics_so_far() -> usize {
    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.fetch_add(1, Ordering::SeqCst);
            previous(info);
        }));
    });
    PANICS.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::panics_so_far;

    #[test]
    fn a_panic_in_another_thread_raises_the_count() {
        // Arrange
        let before = panics_so_far();

        // Act
        let joined = std::thread::spawn(|| panic!("counted panic")).join();

        // Assert
        assert!(joined.is_err());
        assert_eq!(panics_so_far(), before + 1);
    }
}
