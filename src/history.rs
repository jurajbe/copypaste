//! The list of remembered copies. Lives only in memory.

use std::time::Duration;
use zeroize::Zeroizing;

pub const MAX_ENTRIES: usize = 20;
pub const MAX_BYTES: usize = 200 * 1024 * 1024;

#[derive(Clone, PartialEq)]
pub enum Content {
    /// Wiped from memory when dropped.
    Text(Zeroizing<String>),
    Png {
        data: Vec<u8>,
        width: usize,
        height: usize,
    },
}

impl Content {
    pub fn text(text: impl Into<String>) -> Self {
        Content::Text(Zeroizing::new(text.into()))
    }

    fn len(&self) -> usize {
        match self {
            Content::Text(t) => t.len(),
            Content::Png { data, .. } => data.len(),
        }
    }
}

pub struct Entry {
    pub id: u64,
    pub content: Content,
    /// Set for passwords only.
    pub expires_at: Option<Duration>,
}

impl Entry {
    pub fn is_secret(&self) -> bool {
        self.expires_at.is_some()
    }

    /// One line describing the entry. Never reveals a password.
    pub fn label(&self, now: Duration) -> String {
        if let Some(at) = self.expires_at {
            let left = at.saturating_sub(now).as_secs_f64().ceil();
            return format!("••••••••••   gone in {left}s");
        }
        match &self.content {
            Content::Text(t) => {
                let mut line = String::new();
                for word in t.split_whitespace() {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.extend(word.chars().take(200));
                    if line.len() >= 200 {
                        break;
                    }
                }
                line
            }
            Content::Png { width, height, .. } => format!("Image  {width} × {height}"),
        }
    }

    fn matches(&self, query_lowercase: &str) -> bool {
        match &self.content {
            _ if self.is_secret() => false,
            Content::Text(t) => t.to_lowercase().contains(query_lowercase),
            Content::Png { .. } => "image".contains(query_lowercase),
        }
    }
}

/// Newest first.
#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    next_id: u64,
}

impl History {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Adds a copy at the top, or moves it there if it is already known.
    /// Returns its entry, or `None` if it is too big to keep.
    pub fn push(&mut self, content: Content, mut expires_at: Option<Duration>) -> Option<&Entry> {
        if content.len() > MAX_BYTES {
            return None;
        }
        let id = match self.entries.iter().position(|e| e.content == content) {
            Some(i) => {
                let old = self.entries.remove(i);
                // Once known to be a password, it stays one.
                expires_at = expires_at.or(old.expires_at);
                old.id
            }
            None => {
                self.next_id += 1;
                self.next_id
            }
        };
        self.entries.insert(
            0,
            Entry {
                id,
                content,
                expires_at,
            },
        );
        self.entries.truncate(MAX_ENTRIES);
        while self.entries.iter().map(|e| e.content.len()).sum::<usize>() > MAX_BYTES {
            self.entries.pop();
        }
        self.entries.first()
    }

    pub fn move_to_top(&mut self, id: u64) {
        if let Some(i) = self.entries.iter().position(|e| e.id == id) {
            self.entries[..=i].rotate_right(1);
        }
    }

    pub fn mark_secret(&mut self, id: u64, expires_at: Duration) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.expires_at.get_or_insert(expires_at);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Drops passwords whose time is up. Returns whether any were dropped.
    pub fn expire(&mut self, now: Duration) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|e| e.expires_at.is_none_or(|at| now < at));
        self.entries.len() != before
    }

    /// IDs of matching entries, newest first. Passwords only show up when not
    /// searching, so that searching can't be used to guess them.
    pub fn search(&self, query: &str) -> Vec<u64> {
        let query = query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|e| query.is_empty() || e.matches(&query))
            .map(|e| e.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(h: &History) -> Vec<String> {
        let now = Duration::ZERO;
        h.entries().iter().map(|e| e.label(now)).collect()
    }

    #[test]
    fn keeps_the_newest_twenty() {
        let mut h = History::default();
        for i in 0..25 {
            h.push(Content::text(format!("item {i}")), None);
        }
        assert_eq!(h.entries().len(), 20);
        assert_eq!(labels(&h)[0], "item 24");
        assert_eq!(labels(&h)[19], "item 5");
    }

    #[test]
    fn copying_a_duplicate_moves_it_up() {
        let mut h = History::default();
        for t in ["a", "b", "c", "a"] {
            h.push(Content::text(t), None);
        }
        assert_eq!(labels(&h), ["a", "c", "b"]);
    }

    #[test]
    fn move_to_top_keeps_the_rest_in_order() {
        let mut h = History::default();
        for t in ["a", "b", "c", "d"] {
            h.push(Content::text(t), None);
        }
        let b = h.search("b")[0];
        h.move_to_top(b);
        assert_eq!(labels(&h), ["b", "d", "c", "a"]);
    }

    #[test]
    fn drops_oldest_when_over_the_size_cap() {
        let image = |tag: u8| Content::Png {
            data: vec![tag; MAX_BYTES / 2 - 10],
            width: 1,
            height: 1,
        };
        let mut h = History::default();
        h.push(image(1), None);
        h.push(image(2), None);
        h.push(Content::text("small text over the cap"), None);
        assert_eq!(h.entries().len(), 2);
        let too_big = Content::Png {
            data: vec![0; MAX_BYTES + 1],
            width: 1,
            height: 1,
        };
        assert!(h.push(too_big, None).is_none());
        assert_eq!(h.entries().len(), 2);
    }

    #[test]
    fn passwords_are_masked_and_unsearchable() {
        let mut h = History::default();
        h.push(Content::text("hunter2"), Some(Duration::from_secs(30)));
        assert_eq!(
            h.entries()[0].label(Duration::from_secs(8)),
            "••••••••••   gone in 22s"
        );
        assert!(h.search("hunter").is_empty());
        assert_eq!(h.search("").len(), 1);
    }

    #[test]
    fn labels_are_one_short_line() {
        let mut h = History::default();
        h.push(
            Content::text(format!("  a\n\tb {}", "x".repeat(5000))),
            None,
        );
        let label = &labels(&h)[0];
        assert!(label.starts_with("a b xxx") && label.len() < 420);
    }
}
