use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PENDING_OWNER_NOTES: usize = 128;
const MAX_NOTE_TEXT_CHARS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerNoteItem {
    pub id: String,
    pub client_tag: String,
    pub text: String,
    pub mode: String,
    pub from: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct OwnerNotesQueue {
    notes: Mutex<VecDeque<OwnerNoteItem>>,
}

pub fn normalize_client_tag(raw: Option<&str>) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn normalize_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "steer" => "steer".to_string(),
        _ => "note".to_string(),
    }
}

fn normalize_from(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "owner".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl OwnerNotesQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(
        &self,
        client_tag: Option<&str>,
        text: String,
        mode: &str,
        from: &str,
    ) -> OwnerNoteItem {
        let normalized_tag = normalize_client_tag(client_tag);
        let clipped_text: String = text.trim().chars().take(MAX_NOTE_TEXT_CHARS).collect();
        let item = OwnerNoteItem {
            id: format!("note_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            client_tag: normalized_tag,
            text: clipped_text,
            mode: normalize_mode(mode),
            from: normalize_from(from),
            created_at_ms: now_unix_ms(),
        };

        let mut guard = self.notes.lock().unwrap_or_else(|p| p.into_inner());
        while guard.len() >= MAX_PENDING_OWNER_NOTES {
            guard.pop_front();
        }
        guard.push_back(item.clone());
        item
    }

    pub fn cancel(&self, id: &str) -> bool {
        let target = id.trim();
        if target.is_empty() {
            return false;
        }
        let mut guard = self.notes.lock().unwrap_or_else(|p| p.into_inner());
        let before = guard.len();
        guard.retain(|n| n.id != target);
        guard.len() < before
    }

    /// Drains ONLY notes belonging to `client_tag` (normalized; `None` -> `"default"`).
    /// Notes addressed to other client tags remain untouched in the queue.
    pub fn drain_for_client(&self, client_tag: Option<&str>) -> Vec<OwnerNoteItem> {
        let target_tag = normalize_client_tag(client_tag);
        let mut guard = self.notes.lock().unwrap_or_else(|p| p.into_inner());
        let mut drained = Vec::new();
        let mut kept = VecDeque::with_capacity(guard.len());
        for item in guard.drain(..) {
            if item.client_tag == target_tag {
                drained.push(item);
            } else {
                kept.push_back(item);
            }
        }
        *guard = kept;
        drained
    }

    pub fn list_recent(&self, limit: usize) -> Vec<OwnerNoteItem> {
        let cap = limit.clamp(1, MAX_PENDING_OWNER_NOTES);
        let guard = self.notes.lock().unwrap_or_else(|p| p.into_inner());
        guard.iter().rev().take(cap).cloned().collect()
    }

    pub fn pending_count(&self) -> usize {
        self.notes.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_strictly_isolated_by_client_tag_and_support_cancel() {
        let q = OwnerNotesQueue::new();
        let n_gem = q.enqueue(Some("Gemini"), "先检查测试结果".into(), "note", "owner");
        let n_gem_cancel = q.enqueue(Some("gemini"), "这条要撤销".into(), "steer", "owner");
        let _n_muse = q.enqueue(Some("muse"), "Muse 专用指令".into(), "steer", "owner");
        let _n_default = q.enqueue(None, "默认客户端指令".into(), "note", "");

        assert_eq!(q.pending_count(), 4);
        assert!(q.cancel(&n_gem_cancel.id));
        assert!(!q.cancel("note_nonexistent"));
        assert_eq!(q.pending_count(), 3);

        // Muse & default clients must NOT receive Gemini's note
        let muse_notes = q.drain_for_client(Some("muse"));
        assert_eq!(muse_notes.len(), 1);
        assert_eq!(muse_notes[0].text, "Muse 专用指令");

        let default_notes = q.drain_for_client(None);
        assert_eq!(default_notes.len(), 1);
        assert_eq!(default_notes[0].text, "默认客户端指令");
        assert_eq!(default_notes[0].from, "owner");

        // Gemini still has its own note untouched
        let gem_notes = q.drain_for_client(Some("gemini"));
        assert_eq!(gem_notes.len(), 1);
        assert_eq!(gem_notes[0].id, n_gem.id);
        assert_eq!(gem_notes[0].text, "先检查测试结果");

        // Queue is now empty
        assert_eq!(q.pending_count(), 0);
        assert!(q.drain_for_client(Some("gemini")).is_empty());
    }
}
