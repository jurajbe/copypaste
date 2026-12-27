//! Turns clipboard changes into history, and says when to wipe the clipboard.
//!
//! `now` is always time since an arbitrary fixed point. `change` is the
//! system's clipboard change counter.

use crate::history::{Content, History};
use crate::secret;
use std::time::Duration;

pub const SECRET_LIFETIME: Duration = Duration::from_secs(30);

pub enum Snapshot {
    /// The clipboard was emptied.
    Cleared,
    /// Something we don't keep, such as files.
    Ignored,
    Copy {
        content: Content,
        /// The source says it is a password.
        tagged_secret: bool,
    },
}

/// A password currently sitting on the system clipboard.
struct Exposed {
    change: isize,
    expires_at: Duration,
}

#[derive(Default)]
pub struct Engine {
    pub history: History,
    /// The entry that is on the system clipboard right now.
    current: Option<u64>,
    exposed: Option<Exposed>,
}

impl Engine {
    pub fn observe(&mut self, change: isize, snapshot: Snapshot, now: Duration) {
        let previous = self.current.take();
        self.exposed = None;
        match snapshot {
            Snapshot::Ignored => {}
            // Password managers clean up after themselves by blanking the
            // clipboard, so whatever was on it should be forgotten here too.
            Snapshot::Cleared => {
                if let Some(id) = previous {
                    self.history.remove(id);
                }
            }
            Snapshot::Copy {
                content,
                tagged_secret,
            } => {
                let secret = tagged_secret
                    || matches!(&content, Content::Text(t) if secret::looks_like_secret(t));
                let expires_at = secret.then(|| now + SECRET_LIFETIME);
                if let Some(entry) = self.history.push(content, expires_at) {
                    self.current = Some(entry.id);
                    self.exposed = entry
                        .expires_at
                        .map(|expires_at| Exposed { change, expires_at });
                }
            }
        }
    }

    /// The secret tag for the current copy showed up after its content did.
    pub fn tag_current_as_secret(&mut self, change: isize, now: Duration) {
        if self.exposed.is_none()
            && let Some(id) = self.current
        {
            let expires_at = now + SECRET_LIFETIME;
            self.history.mark_secret(id, expires_at);
            self.exposed = Some(Exposed { change, expires_at });
        }
    }

    /// We put this entry back on the clipboard. Its deadline doesn't move.
    pub fn restored(&mut self, id: u64, change: isize) {
        self.history.move_to_top(id);
        self.current = Some(id);
        self.exposed = self
            .history
            .get(id)
            .and_then(|e| e.expires_at)
            .map(|expires_at| Exposed { change, expires_at });
    }

    /// Drops expired passwords. Returns whether the list changed.
    pub fn expire(&mut self, now: Duration) -> bool {
        self.history.expire(now)
    }

    /// Whether the clipboard holds an expired password and must be wiped now.
    /// Independent of the history, where the entry may have been deleted.
    pub fn must_wipe(&self, change: isize, now: Duration) -> bool {
        self.holds_secret(change) && self.exposed.as_ref().is_some_and(|e| now >= e.expires_at)
    }

    pub fn holds_secret(&self, change: isize) -> bool {
        self.exposed.as_ref().is_some_and(|e| e.change == change)
    }

    pub fn wiped(&mut self) {
        self.current = None;
        self.exposed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "xK9#mQ2$vL7@pW4!";

    fn at(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn copy(text: &str, tagged_secret: bool) -> Snapshot {
        Snapshot::Copy {
            content: Content::text(text),
            tagged_secret,
        }
    }

    #[test]
    fn password_leaves_history_and_clipboard_after_30s() {
        let mut e = Engine::default();
        e.observe(1, copy("hello", false), at(0));
        e.observe(2, copy("plain word", true), at(10));
        assert!(!e.expire(at(39)) && !e.must_wipe(2, at(39)));
        assert!(e.must_wipe(2, at(40)));
        assert!(e.expire(at(40)));
        assert_eq!(e.history.entries().len(), 1);
    }

    #[test]
    fn never_wipes_something_copied_later() {
        let mut e = Engine::default();
        e.observe(1, copy(PASSWORD, false), at(0));
        // Counter moved on, whether or not we have looked at it yet.
        assert!(!e.must_wipe(2, at(60)));
        e.observe(2, copy("hello", false), at(5));
        assert!(!e.must_wipe(2, at(60)));
    }

    #[test]
    fn pasting_a_password_does_not_extend_it() {
        let mut e = Engine::default();
        e.observe(1, copy(PASSWORD, false), at(0));
        e.observe(2, copy("hello", false), at(5));
        let id = e.history.entries()[1].id;
        e.restored(id, 3);
        assert_eq!(e.history.entries()[0].id, id);
        assert!(!e.must_wipe(3, at(29)));
        assert!(e.must_wipe(3, at(30)));
    }

    #[test]
    fn deleting_a_password_still_wipes_the_clipboard() {
        let mut e = Engine::default();
        e.observe(1, copy(PASSWORD, false), at(0));
        e.history.clear();
        assert!(e.must_wipe(1, at(30)));
    }

    #[test]
    fn proton_clearing_the_clipboard_forgets_that_copy_only() {
        let mut e = Engine::default();
        e.observe(1, copy("keep me", false), at(0));
        e.observe(2, copy("undetectable", false), at(1));
        e.observe(3, Snapshot::Cleared, at(16));
        assert_eq!(e.history.entries().len(), 1);
        // A second clear, or one after files, must not eat older entries.
        e.observe(4, Snapshot::Cleared, at(17));
        assert_eq!(e.history.entries().len(), 1);
    }

    #[test]
    fn late_tag_turns_a_copy_into_a_secret() {
        let mut e = Engine::default();
        e.observe(1, copy("undetectable", false), at(0));
        e.tag_current_as_secret(1, at(0));
        assert!(e.history.entries()[0].is_secret());
        assert!(e.must_wipe(1, at(30)));
    }

    #[test]
    fn untagged_recopy_of_a_known_password_stays_secret() {
        let mut e = Engine::default();
        e.observe(1, copy("undetectable", true), at(0));
        e.observe(2, copy("undetectable", false), at(10));
        assert!(e.must_wipe(2, at(30)));
    }
}
