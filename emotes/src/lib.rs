//! Bounded in-memory emote catalog and message fragment expansion (P3).

use rillcast_core::platform::ChatFragment;
use std::collections::{HashMap, VecDeque};

const MAX_CATALOG_EMOTES: usize = 4096;

/// Emote metadata resolved from native or third-party providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteEntry {
    pub id: String,
    pub code: String,
    pub url: String,
}

/// Bounded emote lookup table. Evicts oldest entries when capacity is reached.
#[derive(Debug, Default)]
pub struct EmoteCatalog {
    by_code: HashMap<String, EmoteEntry>,
    order: VecDeque<String>,
}

impl EmoteCatalog {
    pub fn insert(&mut self, entry: EmoteEntry) {
        if !self.by_code.contains_key(&entry.code) {
            if self.by_code.len() >= MAX_CATALOG_EMOTES
                && let Some(oldest) = self.order.pop_front()
            {
                self.by_code.remove(&oldest);
            }
            self.order.push_back(entry.code.clone());
        }
        self.by_code.insert(entry.code.clone(), entry);
    }

    pub fn get(&self, code: &str) -> Option<&EmoteEntry> {
        self.by_code.get(code)
    }

    /// Expands plain text fragments into emote fragments when tokens match catalog entries.
    pub fn expand_fragments(&self, fragments: Vec<ChatFragment>) -> Vec<ChatFragment> {
        if self.by_code.is_empty() {
            return fragments;
        }
        let mut out = Vec::with_capacity(fragments.len());
        for frag in fragments {
            match frag {
                ChatFragment::Text { text } => self.expand_text(&text, &mut out),
                other => out.push(other),
            }
        }
        out
    }

    fn expand_text(&self, text: &str, out: &mut Vec<ChatFragment>) {
        let mut pending = String::new();
        for token in text.split_inclusive(char::is_whitespace) {
            let trimmed = token.trim_end_matches(char::is_whitespace);
            let trailing = &token[trimmed.len()..];
            if let Some(entry) = self.by_code.get(trimmed) {
                if !pending.is_empty() {
                    out.push(ChatFragment::Text {
                        text: std::mem::take(&mut pending),
                    });
                }
                out.push(ChatFragment::Emote {
                    id: entry.id.clone(),
                    name: entry.code.clone(),
                    url: Some(entry.url.clone()),
                });
                if !trailing.is_empty() {
                    pending.push_str(trailing);
                }
            } else {
                pending.push_str(token);
            }
        }
        if !pending.is_empty() {
            out.push(ChatFragment::Text { text: pending });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_emotes_and_evicts_oldest_past_capacity() {
        let mut catalog = EmoteCatalog::default();
        catalog.insert(EmoteEntry {
            id: "e1".into(),
            code: "OMEGALUL".into(),
            url: "https://example.invalid/e1.webp".into(),
        });
        let frags = catalog.expand_fragments(vec![ChatFragment::Text {
            text: "hi OMEGALUL !".into(),
        }]);
        assert_eq!(frags.len(), 3);
        assert!(matches!(&frags[1], ChatFragment::Emote { name, .. } if name == "OMEGALUL"));

        for i in 0..MAX_CATALOG_EMOTES {
            catalog.insert(EmoteEntry {
                id: format!("id-{i}"),
                code: format!("code-{i}"),
                url: String::new(),
            });
        }
        assert!(catalog.get("OMEGALUL").is_none());
    }
}
