//! Usage learning and clipboard history, both kept only on this PC.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::index::now_unix;

#[derive(Default, Serialize, Deserialize, Clone, Copy)]
pub struct Use {
    pub n: u32,
    pub t: u32,
    /// Opens in the morning, afternoon, evening and night.
    #[serde(default)]
    pub h: [u16; 4],
}

pub fn period_of(hour: u16) -> usize {
    match hour {
        5..=11 => 0,
        12..=16 => 1,
        17..=21 => 2,
        _ => 3,
    }
}

/// Two signals feed the ranking: how often / recently an item was opened, and what was picked for a query.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    items: HashMap<String, Use>,
    picks: HashMap<String, HashMap<String, u32>>,
    pub recent: Vec<Recent>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Recent {
    pub kind: String,
    pub name: String,
    pub target: String,
    pub args: String,
}

impl Usage {
    pub fn record(&mut self, key: &str, query: &str) {
        let now = now_unix();
        let entry = self.items.entry(key.to_string()).or_default();
        entry.n += 1;
        entry.t = now;
        let period = period_of(crate::results::local_hour(now));
        entry.h[period] = entry.h[period].saturating_add(1);
        let q = query.trim().to_lowercase();
        if !q.is_empty() {
            *self.picks.entry(q).or_default().entry(key.to_string()).or_default() += 1;
        }
        while self.items.len() > 400 {
            let Some(oldest) = self.items.iter().min_by_key(|(_, u)| u.t).map(|(k, _)| k.clone()) else { break };
            self.items.remove(&oldest);
        }
        while self.picks.len() > 300 {
            let Some(any) = self.picks.keys().next().cloned() else { break };
            self.picks.remove(&any);
        }
    }

    pub fn remember(&mut self, item: Recent) {
        self.recent.retain(|r| *r != item);
        self.recent.insert(0, item);
        self.recent.truncate(15);
    }

    pub fn boost(&self, key: &str, query: &str) -> f64 {
        let mut boost = 0.0;
        if let Some(u) = self.items.get(key) {
            let days = now_unix().saturating_sub(u.t) / 86_400;
            let recency = match days {
                0 => 1.0,
                1..=6 => 0.7,
                7..=29 => 0.4,
                _ => 0.15,
            };
            boost += (((1 + u.n) as f64).log2() * 90.0).min(350.0) * (0.4 + 0.6 * recency);
        }
        let q = query.trim().to_lowercase();
        if !q.is_empty() {
            if let Some(n) = self.picks.get(&q).and_then(|p| p.get(key)) {
                boost += (300.0 + *n as f64 * 60.0).min(600.0);
            } else if q.len() >= 2
                && self.picks.iter().any(|(past, p)| past.len() > q.len() && past.starts_with(&q) && p.contains_key(key))
            {
                boost += 220.0;
            }
        }
        boost
    }

    /// Most used / most recent keys with the prefix, best first. Habits for this time of day count extra.
    pub fn top(&self, prefix: &str, limit: usize, period: usize) -> Vec<&str> {
        let now = now_unix();
        let score = |u: &Use| {
            let habit = 200.0 * f64::from(u.h[period]) / f64::from(u.n.max(1));
            ((1 + u.n) as f64).log2() * 100.0 + habit - (now.saturating_sub(u.t) / 86_400).min(90) as f64
        };
        let mut keys: Vec<(&String, &Use)> = self.items.iter().filter(|(k, _)| k.starts_with(prefix)).collect();
        keys.sort_by(|a, b| score(b.1).total_cmp(&score(a.1)).then_with(|| a.0.cmp(b.0)));
        keys.into_iter().take(limit).map(|(k, _)| k.as_str()).collect()
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Clip {
    pub text: String,
    pub time: u32,
}

pub const MAX_CLIPS: usize = 50;
pub const MAX_CLIP_CHARS: usize = 8000;

pub fn add_clip(list: &mut Vec<Clip>, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_CLIP_CHARS {
        return false;
    }
    list.retain(|c| c.text != text);
    list.insert(0, Clip { text: text.to_string(), time: now_unix() });
    list.truncate(MAX_CLIPS);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_outrank_frequency() {
        let mut u = Usage::default();
        u.record("app:chrome", "ch");
        u.record("app:other", "");
        assert!(u.boost("app:chrome", "ch") > u.boost("app:other", "ch") + 200.0);
        assert_eq!(u.top("app:", 1, 0).len(), 1);
    }

    #[test]
    fn time_of_day_changes_the_order() {
        let mut u = Usage::default();
        u.items.insert("app:mail".into(), Use { n: 4, t: now_unix(), h: [4, 0, 0, 0] });
        u.items.insert("app:game".into(), Use { n: 5, t: now_unix(), h: [0, 0, 5, 0] });
        assert_eq!(u.top("app:", 1, 0), ["app:mail"]);
        assert_eq!(u.top("app:", 1, 2), ["app:game"]);
    }

    #[test]
    fn clips_are_deduplicated_and_capped() {
        let mut list = Vec::new();
        for i in 0..60 {
            add_clip(&mut list, &format!("item {i}"));
        }
        add_clip(&mut list, "item 40");
        assert_eq!(list.len(), MAX_CLIPS);
        assert_eq!(list[0].text, "item 40");
        assert_eq!(list.iter().filter(|c| c.text == "item 40").count(), 1);
        assert!(!add_clip(&mut list, "   "));
    }
}
