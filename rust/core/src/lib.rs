//! The Cloche engine. Platform-neutral, safe Rust: no OS types, no unsafe.
//! Every shell (WinUI, GTK, SwiftUI) reaches it through core-ffi or directly.
#![forbid(unsafe_code)]

pub mod admission;
pub mod beta;
pub mod files;
pub mod guest;
pub mod invite;
pub mod media;
pub mod protocol;
pub mod sframe;
pub mod text;

/// Holds app state. One per UI session.
#[derive(Debug, Default)]
pub struct Engine {
    count: u64,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn greet(&self, who: &str) -> String {
        let who = who.trim();
        if who.is_empty() {
            "Hello from Rust!".to_owned()
        } else {
            format!("Hello, {who}, from Rust!")
        }
    }

    pub fn increment(&mut self) -> u64 {
        self.count = self.count.saturating_add(1);
        self.count
    }

    pub fn count(&self) -> u64 {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greet_named_and_blank() {
        let e = Engine::new();
        assert_eq!(e.greet("Ada"), "Hello, Ada, from Rust!");
        assert_eq!(e.greet("   "), "Hello from Rust!");
    }

    #[test]
    fn increment_counts_up() {
        let mut e = Engine::new();
        assert_eq!(e.increment(), 1);
        assert_eq!(e.increment(), 2);
        assert_eq!(e.count(), 2);
    }
}
