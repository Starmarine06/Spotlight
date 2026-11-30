//! Ranking engine shared by apps, system commands and Windows settings.
//!
//! Every whitespace-separated query token must match. Each token takes the best of several tiers
//! (exact > prefix > exe name > word prefix > acronym > keyword > substring > typo > subsequence).
//! Matched character ranges (char indices) are returned so the UI can highlight them.

pub type Range = (usize, usize);

#[derive(Debug, Clone)]
pub struct Match {
    pub score: f64,
    pub ranges: Vec<Range>,
}

/// Lowercases and strips common Latin accents, one output char per input char so ranges stay valid.
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

pub fn normalize(text: &str) -> Vec<char> {
    text.chars().map(fold).collect()
}

/// Word starts, treating camelCase humps and digit edges as boundaries ("PowerPoint" -> Power, Point).
fn boundary_starts(original: &[char]) -> Vec<usize> {
    let mut starts = Vec::new();
    for (i, &cur) in original.iter().enumerate() {
        if !cur.is_alphanumeric() {
            continue;
        }
        let prev = if i > 0 { original[i - 1] } else { ' ' };
        let prev_alnum = prev.is_alphanumeric();
        let hump = prev.is_lowercase() && cur.is_uppercase();
        let digit_edge = prev_alnum && cur.is_numeric() && !prev.is_numeric();
        if !prev_alnum || hump || digit_edge {
            starts.push(i);
        }
    }
    starts
}

fn words(name: &[char]) -> Vec<(usize, &[char])> {
    let mut out = Vec::new();
    let mut start = None;
    for i in 0..=name.len() {
        let alnum = i < name.len() && name[i].is_alphanumeric();
        match (alnum, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, &name[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn damerau_within(a: &[char], b: &[char], max: usize) -> bool {
    if a.len().abs_diff(b.len()) > max {
        return false;
    }
    let cols = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * cols];
    for i in 0..=a.len() {
        d[i * cols] = i;
    }
    for j in 0..cols {
        d[j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..cols {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[(i - 1) * cols + j] + 1)
                .min(d[i * cols + j - 1] + 1)
                .min(d[(i - 1) * cols + j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[(i - 2) * cols + j - 2] + 1);
            }
            d[i * cols + j] = v;
        }
    }
    d[(a.len() + 1) * cols - 1] <= max
}

/// fzf-like subsequence match: rewards word boundaries and consecutive runs.
fn subsequence(token: &[char], name: &[char], bounds: &[usize]) -> Option<(f64, Vec<Range>)> {
    let first = *token.first()?;
    let mut best: Option<(i64, Vec<usize>)> = None;
    for s in (0..name.len()).filter(|&s| name[s] == first).take(8) {
        let mut positions = vec![s];
        let mut score: i64 = 16 + if bounds.contains(&s) { 24 } else { 0 } + if s == 0 { 30 } else { 0 };
        let mut prev = s;
        let mut k = 1;
        let mut j = s + 1;
        while j < name.len() && k < token.len() {
            if name[j] == token[k] {
                positions.push(j);
                score += 16;
                if j == prev + 1 {
                    score += 18;
                } else {
                    score -= (j - prev - 1).min(10) as i64;
                }
                if bounds.contains(&j) {
                    score += 24;
                }
                prev = j;
                k += 1;
            }
            j += 1;
        }
        if k == token.len() && best.as_ref().map_or(true, |b| score > b.0) {
            best = Some((score, positions));
        }
    }
    best.map(|(score, positions)| {
        // 300..2400: always below substring matches for a given name.
        let s = (300 + score * 12).min(2400) as f64;
        (s, positions.into_iter().map(|p| (p, p + 1)).collect())
    })
}

fn find(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

struct Prepared {
    name: Vec<char>,
    bounds: Vec<usize>,
    exe: Vec<char>,
    keywords: Vec<Vec<char>>,
}

fn token_match(token: &[char], p: &Prepared) -> Option<Match> {
    let name = &p.name[..];
    let len = name.len();
    let n = token.len();
    let penalty = (len.min(60) * 2) as f64;
    let m = |score: f64, ranges: Vec<Range>| Some(Match { score, ranges });

    if name == token {
        return m(10000.0, vec![(0, len)]);
    }
    if name.starts_with(token) {
        return m(8000.0 - penalty, vec![(0, n)]);
    }
    // The executable name is what people actually type ("code", "winword", "chrome", "wt").
    if !p.exe.is_empty() {
        if p.exe == token {
            return m(7500.0 - penalty, vec![]);
        }
        if n >= 2 && p.exe.starts_with(token) {
            return m(5200.0 - penalty, vec![]);
        }
    }
    let ws = words(name);
    for (i, (start, w)) in ws.iter().enumerate() {
        if w.starts_with(token) {
            return m(6000.0 - (i.min(5) * 150) as f64 - penalty, vec![(*start, start + n)]);
        }
    }
    // Acronym over word starts: "vsc" -> Visual Studio Code.
    if n >= 2 && p.bounds.len() >= 2 {
        let initials: Vec<char> = p.bounds.iter().map(|&b| name[b]).collect();
        if let Some(at) = find(&initials, token) {
            if at == 0 || n >= 3 {
                let ranges = p.bounds[at..at + n].iter().map(|&b| (b, b + 1)).collect();
                return m(5600.0 - (at * 120) as f64 - penalty, ranges);
            }
        }
    }
    for kw in &p.keywords {
        if kw == token {
            return m(4600.0, vec![]);
        }
        if n >= 2 && kw.starts_with(token) {
            return m(3600.0, vec![]);
        }
    }
    if let Some(at) = find(name, token) {
        return m(3200.0 - (at * 20) as f64 - penalty, vec![(at, at + n)]);
    }
    // Typos ("firefx") and loose abbreviations ("excl"): weak alone, convincing together.
    let mut typo: Option<Match> = None;
    if n >= 4 {
        let allowed = if n >= 8 { 2 } else { 1 };
        for (start, w) in &ws {
            if w.len() < n - allowed {
                continue;
            }
            let slice = &w[..n.min(w.len())];
            if damerau_within(token, slice, allowed) || damerau_within(token, w, allowed) {
                typo = Some(Match {
                    score: 2300.0 - penalty,
                    ranges: vec![(*start, start + n.min(w.len()))],
                });
                break;
            }
        }
    }
    let fuzzy = if n >= 2 { subsequence(token, name, &p.bounds) } else { None };
    match (typo, fuzzy) {
        (Some(t), Some((s, _))) => m(t.score.max(s - penalty / 2.0) + 250.0, t.ranges),
        (Some(t), None) => Some(t),
        (None, Some((s, r))) => m(s - penalty / 2.0, r),
        (None, None) => None,
    }
}

/// Scores one candidate against the query. `exe` is the executable base name, `keywords` extra search words.
pub fn match_candidate(query: &str, name: &str, exe: &str, keywords: &[&str]) -> Option<Match> {
    let raw: Vec<char> = normalize(query.trim());
    let tokens: Vec<&[char]> = raw.split(|c| c.is_whitespace()).filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return Some(Match { score: 1.0, ranges: vec![] });
    }
    let original: Vec<char> = name.chars().collect();
    let prepared = Prepared {
        name: normalize(name),
        bounds: boundary_starts(&original),
        exe: normalize(exe),
        keywords: keywords.iter().map(|k| normalize(k)).collect(),
    };

    let mut total = 0.0;
    let mut ranges = Vec::new();
    for token in &tokens {
        let m = token_match(token, &prepared)?;
        total += m.score;
        ranges.extend(m.ranges);
    }
    let mut score = total / tokens.len() as f64;
    if tokens.len() > 1 {
        if prepared.name == raw {
            score += 3000.0;
        } else if prepared.name.starts_with(&raw) {
            score += 1500.0;
        }
    }
    Some(Match { score, ranges: merge(ranges) })
}

pub fn merge(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort();
    let mut out: Vec<Range> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(q: &str, name: &str, exe: &str) -> f64 {
        match_candidate(q, name, exe, &[]).map_or(0.0, |m| m.score)
    }

    #[test]
    fn tiers_are_ordered() {
        assert!(score("code", "Visual Studio Code", "code") > score("code", "Xcode Helper", ""));
        assert!(score("vsc", "Visual Studio Code", "code") > 4000.0);
        assert!(score("winword", "Word", "winword") > 7000.0);
        assert!(score("firefx", "Firefox", "firefox") > 1000.0);
        assert!(score("calcualtor", "Calculator", "calc") > 1000.0);
        assert_eq!(score("zzzz", "Notepad", "notepad"), 0.0);
        assert!(score("pp", "PowerPoint", "") > 0.0);
    }

    #[test]
    fn keywords_and_ranges() {
        assert!(match_candidate("reboot", "Restart", "", &["reboot"]).is_some());
        let m = match_candidate("note", "Notepad", "", &[]).unwrap();
        assert_eq!(m.ranges, vec![(0, 4)]);
        assert_eq!(merge(vec![(2, 4), (0, 3)]), vec![(0, 4)]);
    }
}
