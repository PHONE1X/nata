//! Pure state machine for reversible provisional text. The adapter verifies the
//! entire focused native text control plus its collapsed caret before each edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub text: Vec<u16>,
    pub caret: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub backspaces: usize,
    pub append: Vec<u16>,
    pub next: Snapshot,
    pub rendered: String,
}

#[derive(Clone, Debug)]
pub struct LiveState {
    baseline: Snapshot,
    rendered: String,
    uncertain: bool,
    touched: bool,
}

// Windows applications vary in Backspace semantics for clusters/surrogates.
// Keep provisional destructive editing to unambiguous single-BMP-unit text.
// Final (non-provisional) Unicode insertion still supports all Unicode.
pub fn safe_preview(text: &str) -> Option<String> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if clean.chars().count() > 4096
        || clean.chars().any(|c| {
            !matches!(c,
        '\u{0020}'..='\u{007e}' | '\u{00a0}' | '\u{0400}'..='\u{0482}'
        | '\u{048a}'..='\u{052f}' | '\u{2010}'..='\u{2027}' | '\u{20bd}' | '\u{2116}')
        })
    {
        return None;
    }
    Some(clean)
}

/// Capture once in priority order, never upgrade/rebind providers mid-recording.
pub enum Capture<N, A> {
    Native(N),
    Live(A),
    FinalOnly(A),
}
pub fn choose_capture<N, A>(
    native: impl FnOnce() -> Option<N>,
    live: impl FnOnce() -> Option<A>,
    final_only: impl FnOnce() -> Option<A>,
) -> Option<Capture<N, A>> {
    native()
        .map(Capture::Native)
        .or_else(|| live().map(Capture::Live))
        .or_else(|| final_only().map(Capture::FinalOnly))
}
#[cfg(test)]
mod strategy_tests {
    use super::*;
    #[test]
    fn provider_tiers_are_lazy_and_fail_closed() {
        assert!(matches!(
            choose_capture(|| Some(1), || panic!(), || None::<i32>),
            Some(Capture::Native(1))
        ));
        assert!(matches!(
            choose_capture(|| None::<i32>, || Some(2), || panic!()),
            Some(Capture::Live(2))
        ));
        assert!(matches!(
            choose_capture(|| None::<i32>, || None, || Some(3)),
            Some(Capture::FinalOnly(3))
        ));
        assert!(choose_capture(|| None::<i32>, || None::<i32>, || None).is_none());
    }
}

/// A virtual field within one browser HWND is not identified by the HWND.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderId {
    runtime: Vec<i32>,
    process: i32,
}
impl ProviderId {
    pub fn bind(runtime: &[i32], process: i32) -> Option<Self> {
        (process > 0 && !runtime.is_empty() && runtime.len() <= 128).then(|| Self {
            runtime: runtime.to_vec(),
            process,
        })
    }
    pub fn matches(&self, runtime: &[i32], process: i32) -> bool {
        self.process == process && self.runtime == runtime
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;
    #[test]
    fn rejects_missing_or_implausible_id() {
        assert!(ProviderId::bind(&[], 3).is_none());
        assert!(ProviderId::bind(&[1], 0).is_none());
        assert!(ProviderId::bind(&vec![1; 129], 3).is_none());
    }
    #[test]
    fn same_hwnd_does_not_authorize_another_field_or_process() {
        let a = ProviderId::bind(&[3, 8, 42], 123).unwrap();
        assert!(a.matches(&[3, 8, 42], 123));
        assert!(!a.matches(&[3, 8, 43], 123));
        assert!(!a.matches(&[3, 8, 42], 124));
    }
}

/// UTF-16 ranges for a provider-selected suffix must be a strict subset
/// of the currently owned draft, never of the baseline immediately before it.
pub fn owns_suffix(expected: &Snapshot, draft_units: usize, count: usize) -> bool {
    expected.caret <= expected.text.len()
        && draft_units <= expected.caret
        && count > 0
        && count <= draft_units
}

impl LiveState {
    pub fn new(baseline: Snapshot) -> Option<Self> {
        if baseline.caret > baseline.text.len() || baseline.text.len() > 32_000 {
            return None;
        }
        // Do not insert inside a surrogate pair.
        if baseline
            .text
            .get(baseline.caret)
            .is_some_and(|u| (0xdc00..=0xdfff).contains(u))
        {
            return None;
        }
        // Avoid joining the injected text to a preexisting combining mark/ZWJ etc.
        // Restrict both neighbouring units to a plain character or a document boundary.
        for unit in [
            baseline
                .caret
                .checked_sub(1)
                .and_then(|i| baseline.text.get(i)),
            baseline.text.get(baseline.caret),
        ]
        .into_iter()
        .flatten()
        {
            if char::from_u32(*unit as u32)
                .is_none_or(|c| !c.is_ascii() && safe_preview(&c.to_string()).is_none())
            {
                return None;
            }
        }
        Some(Self {
            baseline,
            rendered: String::new(),
            uncertain: false,
            touched: false,
        })
    }

    pub fn expected(&self) -> Snapshot {
        self.with_rendered(&self.rendered)
    }

    fn with_rendered(&self, rendered: &str) -> Snapshot {
        let insertion: Vec<u16> = rendered.encode_utf16().collect();
        let mut text = self.baseline.text[..self.baseline.caret].to_vec();
        text.extend_from_slice(&insertion);
        text.extend_from_slice(&self.baseline.text[self.baseline.caret..]);
        Snapshot {
            text,
            caret: self.baseline.caret + insertion.len(),
        }
    }

    pub fn plan(&self, actual: &Snapshot, new: &str) -> Result<Option<Change>, &'static str> {
        if self.uncertain {
            return Err("Не подтверждён предыдущий ввод");
        }
        if *actual != self.expected() {
            return Err("Текст или позиция курсора изменились");
        }
        let new =
            safe_preview(new).ok_or("Составные Unicode-символы: только окончательный ввод")?;
        if new == self.rendered {
            return Ok(None);
        }
        let old: Vec<u16> = self.rendered.encode_utf16().collect();
        let next: Vec<u16> = new.encode_utf16().collect();
        let prefix = old.iter().zip(&next).take_while(|(a, b)| a == b).count();
        Ok(Some(Change {
            backspaces: old.len() - prefix,
            append: next[prefix..].to_vec(),
            next: self.with_rendered(&new),
            rendered: new,
        }))
    }

    /// Reconcile the final only with the verified draft; never erase it first.
    /// The floor and minimum of one character intentionally match Linux 3dd72a2.
    pub fn final_plan(
        &self,
        actual: &Snapshot,
        text: &str,
    ) -> Result<Option<Change>, &'static str> {
        if self.uncertain || *actual != self.expected() {
            return Err("Поле или каретка изменились; итог сохранён отдельно");
        }
        let clean: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let same = self
            .rendered
            .chars()
            .zip(clean.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let old = self.rendered.chars().count();
        if old > 0 && same < (old * 55 / 100).max(1) {
            return Err(
                "Итог сильно отличается. Черновик оставлен, полный итог доступен для копирования",
            );
        }
        if clean == self.rendered {
            return Ok(None);
        }
        // Every provisional character is a single, noncombining UTF-16 unit.
        // Final-only text may contain any Unicode: it will never be backspaced.
        if self.baseline.text.len() + clean.encode_utf16().count() > 40_192
            || clean.encode_utf16().count() > 32_000
        {
            return Err("Длинный итог сохранён для ручной вставки");
        }
        Ok(Some(Change {
            backspaces: old - same,
            append: clean
                .chars()
                .skip(same)
                .collect::<String>()
                .encode_utf16()
                .collect(),
            next: self.with_rendered(&clean),
            rendered: clean,
        }))
    }
    pub fn confirm(&mut self, change: Change, actual: &Snapshot) -> Result<(), &'static str> {
        self.touched = true;
        if *actual != change.next {
            self.uncertain = true;
            return Err("Приложение не подтвердило промежуточный текст");
        }
        self.rendered = change.rendered;
        Ok(())
    }

    pub fn fail(&mut self) {
        self.touched = true;
        self.uncertain = true;
    }
    pub fn draft_units(&self) -> usize {
        self.rendered.encode_utf16().count()
    }
    pub fn touched(&self) -> bool {
        self.touched
    }
    pub fn uncertain(&self) -> bool {
        self.uncertain
    }
    pub fn has_preview(&self) -> bool {
        !self.rendered.is_empty() || self.uncertain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(t: &str, c: usize) -> Snapshot {
        Snapshot {
            text: t.encode_utf16().collect(),
            caret: c,
        }
    }
    #[test]
    fn common_prefix_and_clear_middle_of_text() {
        let base = s("А Б", 2);
        let mut l = LiveState::new(base.clone()).unwrap();
        let a = l.plan(&base, "привет мир").unwrap().unwrap();
        assert_eq!(a.backspaces, 0);
        let x = a.next.clone();
        l.confirm(a, &x).unwrap();
        let b = l.plan(&x, "привет всем").unwrap().unwrap();
        assert_eq!(b.backspaces, 3);
        assert_eq!(String::from_utf16(&b.append).unwrap(), "всем");
        let x = b.next.clone();
        l.confirm(b, &x).unwrap();
        let clear = l.plan(&x, "").unwrap().unwrap();
        assert_eq!(clear.next, base);
        let x = clear.next.clone();
        l.confirm(clear, &x).unwrap();
        assert!(l.touched() && !l.has_preview());
    }
    #[test]
    fn changed_caret_and_user_edits_are_not_deleted() {
        let base = s("текст", 5);
        let mut l = LiveState::new(base.clone()).unwrap();
        let a = l.plan(&base, "привет").unwrap().unwrap();
        let x = a.next.clone();
        l.confirm(a, &x).unwrap();
        assert!(l.plan(&s("текстпривет", 4), "новый").is_err());
        assert!(l.plan(&s("текстпривет!", 12), "").is_err());
    }
    #[test]
    fn partial_send_is_never_retried() {
        let base = s("", 0);
        let mut l = LiveState::new(base.clone()).unwrap();
        let a = l.plan(&base, "привет").unwrap().unwrap();
        assert!(l.confirm(a, &s("при", 3)).is_err());
        assert!(l.uncertain());
        assert!(l.plan(&base, "").is_err());
    }
    #[test]
    fn composed_and_surrogate_preview_is_refused_before_injection() {
        for t in ["e\u{301}", "😀", "🇷🇺", "👩‍💻"] {
            assert!(safe_preview(t).is_none());
        }
        assert!(safe_preview("Ёжик — 10 ₽").is_some());
        assert!(LiveState::new(s("😀", 1)).is_none());
    }
}

#[cfg(test)]
mod final_tests {
    use super::*;
    fn draft(text: &str) -> LiveState {
        let b = Snapshot {
            text: vec![],
            caret: 0,
        };
        let mut s = LiveState::new(b.clone()).unwrap();
        let p = s.plan(&b, text).unwrap().unwrap();
        let n = p.next.clone();
        s.confirm(p, &n).unwrap();
        s
    }
    #[test]
    fn final_keeps_divergent_draft() {
        let s = draft("abcdefghij");
        assert!(s.final_plan(&s.expected(), "abcdXYZ").is_err());
        assert_eq!(s.expected().caret, 10);
        let p = s.final_plan(&s.expected(), "abcdeXYZ").unwrap().unwrap();
        assert_eq!(p.backspaces, 5);
    }
    #[test]
    fn final_confirms_same_and_preserves_unicode_suffix() {
        let s = draft("тест");
        assert!(s.final_plan(&s.expected(), "тест").unwrap().is_none());
        let p = s.final_plan(&s.expected(), "тест 👍").unwrap().unwrap();
        assert_eq!(p.backspaces, 0);
        assert_eq!(String::from_utf16(&p.append).unwrap(), " 👍");
    }
    #[test]
    fn partial_or_moved_caret_refuses_even_unchanged_final() {
        let mut s = draft("привет");
        let mut x = s.expected();
        x.caret -= 1;
        assert!(s.final_plan(&x, "привет").is_err());
        s.fail();
        assert!(s.final_plan(&s.expected(), "привет").is_err());
    }
}

#[cfg(test)]
mod suffix_tests {
    use super::*;
    #[test]
    fn suffix_cannot_consume_preexisting_prefix() {
        let s = Snapshot {
            text: "доЧернПосле".encode_utf16().collect(),
            caret: 6,
        };
        assert!(owns_suffix(&s, 4, 4));
        assert!(!owns_suffix(&s, 4, 5));
        assert!(!owns_suffix(&s, 4, 0));
        assert!(!owns_suffix(&s, 7, 5));
    }
}
