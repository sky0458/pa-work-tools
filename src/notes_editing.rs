//! Short, explicit Markdown typing actions over the canonical source. Context
//! comes from the same CommonMark parser used to paint the note, not a second editor.
use std::ops::Range;
use super::document::{Document, Parsed};

const MAX_ORDINAL: u64 = 999_999_999; // CommonMark: one to nine digits

fn horizontal(b: &u8) -> bool { matches!(*b, b' ' | b'\t') }
pub fn spaces(s: &str) -> usize { s.as_bytes().iter().take_while(|b| horizontal(b)).count() }

#[derive(Clone, Copy)]
pub enum Marker { Bullet(char), Ordered(char) }

/// Marker bytes, without the separating whitespace.
pub fn marker(s: &str) -> Option<(Marker, usize)> {
    let b = s.as_bytes();
    let (kind, len) = match b.first()? {
        first @ (b'-' | b'*' | b'+') => (Marker::Bullet(char::from(*first)), 1),
        b'0'..=b'9' => {
            let count = b.iter().take_while(|ch| ch.is_ascii_digit()).count();
            if count > 9 { return None; }
            let sep = *b.get(count)?;
            if !matches!(sep, b'.' | b')') { return None; }
            (Marker::Ordered(char::from(sep)), count + 1)
        }
        _ => return None,
    };
    if b.get(len).is_some_and(|c| !horizontal(c) && !matches!(*c, b'\n' | b'\r')) { return None; }
    Some((kind, len))
}

struct Leader {
    marker_at: usize,
    // Outer prefixes stay intact when exiting one empty quote or list level.
    quote: Option<(usize, usize)>,
}
fn leader(line: &str) -> Leader {
    let mut cursor = 0;
    let mut quote = None;
    loop {
        let start = cursor + spaces(&line[cursor..]);
        if line.as_bytes().get(start) != Some(&b'>') {
            return Leader { marker_at: start, quote };
        }
        cursor = start + 1;
        if line.as_bytes().get(cursor).is_some_and(horizontal) { cursor += 1; }
        quote = Some((start, cursor));
    }
}

fn line_at(source: &str, caret: usize) -> Option<(usize, &str)> {
    let before = source.get(..caret)?;
    let start = before.rfind('\n').map_or(0, |p| p + 1);
    let end = source.get(caret..)?.find('\n').map_or(source.len(), |n| caret + n);
    Some((start, source.get(start..end)?.trim_end_matches('\r')))
}

fn with_syntax<T>(source: &str, cached: Option<&Parsed>, query: impl FnOnce(&Parsed) -> T) -> T {
    // Only a matching prefix reaches this path. Normal typing and normal
    // Enter never reparse; a stale large-document parse must not guess context.
    if let Some(cached) = cached { query(cached) } else { query(&Parsed::parse(source)) }
}

fn numbered_task(source: &str, caret: usize, cached: Option<&Parsed>) -> Option<(Range<usize>, String)> {
    let (start, line) = line_at(source, caret)?;
    let lead = leader(line);
    if caret != start + line.len() { return None; }
    let tail = &line[lead.marker_at..];
    // Both the original [] 1. shorthand and the common 1. [] form.
    // The explicit triggering space is part of the canonical replacement.
    let digits=if let Some(digits)=tail.strip_prefix("[] ").or_else(||tail.strip_prefix("[ ] ")){
        let (Marker::Ordered(_),len)=marker(digits)?else{return None;};
        if len!=digits.len(){return None;}digits
    }else{
        let (Marker::Ordered(_),len)=marker(tail)?else{return None;};
        let rest=&tail[len..];
        if spaces(rest)==0||!matches!(rest.trim_start_matches([' ','\t']),"[]"|"[ ]"){return None;}
        &tail[..len]
    };
    let at = start + lead.marker_at;
    if with_syntax(source, cached, |tree| tree.protected_at(at)) { return None; }
    Some((at..caret, format!("{digits} [ ] ")))
}

/// 'direct' means ordinary character input, not paste, an explicit TSF
/// replacement, or the commit of an active composition. One undo restores
/// the exact shortcut and caret before the triggering space.
pub fn type_text(doc: &mut Document, range: Range<usize>, text: &str, direct: bool, cached: Option<&Parsed>) -> bool {
    if direct && !doc.composing() && range.is_empty() && range == doc.selection && text == " " {
        if let Some((range, value)) = numbered_task(doc.text(), range.start, cached) {
            return doc.replace(range, &value);
        }
    }
    doc.replace(range, text)
}

fn continuation(source: &str, caret: usize, cached: Option<&Parsed>) -> Option<(Range<usize>, String)> {
    let (start, line) = line_at(source, caret)?;
    let lead = leader(line);
    let rest = line.get(lead.marker_at..)?;
    let found = marker(rest);
    if found.is_none() && lead.quote.is_none() { return None; }
    if caret < start + lead.marker_at || caret > start + line.len() { return None; }
    let nl = if source.as_bytes().get(start+line.len()..start+line.len()+2).is_some_and(|p|p==b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    with_syntax(source, cached, |tree| {
        // A fenced/indented block can look just like a list, even inside a quote.
        if tree.protected_at(start + lead.marker_at) || tree.protected_at(caret) { return None; }
        if let Some((kind, width)) = found {
            let at = start + lead.marker_at;
            let ordinal = tree.ordinal_at(at)?;
            let padding = spaces(&rest[width..]);
            let core = width + padding;
            let remainder = &rest[core..];
            let task = ["[ ]", "[x]", "[X]", "[]"].into_iter().find(|prefix| {
                remainder.strip_prefix(*prefix).is_some_and(|after| after.is_empty() || spaces(after) > 0)
            });
            let marker_len=task.map_or(0,str::len);
            let tail=&remainder[marker_len..];
            let content = core + marker_len + spaces(tail);
            // Do not generate syntax while splitting the marker itself.
            if caret < at + content { return None; }
            if tail.trim_matches([' ', '\t']).is_empty() {
                let keep = lead.quote.map_or(0, |(_, end)| end);
                return Some((start + keep..start + line.len(), String::new()));
            }
            let following = match kind {
                Marker::Bullet(ch) => ch.to_string(),
                Marker::Ordered(sep) => {
                    let next = ordinal?.checked_add(1)?;
                    if next > MAX_ORDINAL { return None; }
                    format!("{next}{sep}")
                }
            };
            let task = if task.is_some() { "[ ] " } else { "" };
            return Some((caret..caret, format!("{nl}{}{following} {task}", &line[..lead.marker_at])));
        }

        let (at, end) = lead.quote?;
        if !tree.quoted_at(start + at) { return None; }
        if rest.trim_matches([' ', '\t']).is_empty() && caret >= start + end {
            return Some((start + at..start + line.len(), String::new()));
        }
        Some((caret..caret, format!("{nl}{} ", line[..end].trim_end_matches([' ', '\t']))))
    })
}

pub fn enter(doc: &mut Document, literal: bool, cached: Option<&Parsed>) -> bool {
    if doc.composing() { return false; }
    if !literal && doc.selection.is_empty() {
        if let Some((range, value)) = continuation(doc.text(), doc.cursor(), cached) {
            return doc.replace(range, &value);
        }
    }
    doc.replace(doc.selection.clone(), "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end(source: &str) -> Document {
        let mut doc = Document::new(source.to_owned());
        doc.move_to(source.len(), false);
        doc
    }

    #[test]
    fn numbered_postfix_shortcut_and_legacy_continuation_keep_exact_trailing_space(){
        let mut doc=Document::new("1. []".into());
        doc.move_to(doc.text().len(),false);
        assert!(type_text(&mut doc,5..5," ",true,None));
        assert_eq!(doc.text(),"1. [ ] ");
        assert!(doc.undo(false));assert_eq!(doc.text(),"1. []");
        let mut legacy=Document::new("4. [] item".into());
        legacy.move_to(legacy.text().len(),false);
        assert!(enter(&mut legacy,false,None));
        assert_eq!(legacy.text(),"4. [] item\n5. [ ] ");
        let mut fence=Document::new("~~~\n1. []".into());
        let at=fence.text().len();fence.move_to(at,false);
        assert!(type_text(&mut fence,at..at," ",true,None));
        assert_eq!(fence.text(),"~~~\n1. [] ");
    }

    #[test]
    fn numbered_shortcut_is_canonical_single_undo_and_compose_is_literal() {
        let mut doc = at_end("[] 1.");
        assert!(type_text(&mut doc, 5..5, " ", true, None));
        assert_eq!(doc.text(), "1. [ ] ");
        assert_eq!(doc.selection, 7..7);
        assert!(doc.undo(false));
        assert_eq!(doc.text(), "[] 1.");
        assert_eq!(doc.selection, 5..5);
        assert!(doc.undo(true));
        assert_eq!(doc.text(), "1. [ ] ");

        let mut ime = at_end("[] 1.");
        ime.mark(5..5, "日", None);
        assert!(type_text(&mut ime, 5..8, " ", false, None));
        assert_eq!(ime.text(), "[] 1. ");
        assert!(ime.undo(false));
        assert_eq!(ime.text(), "[] 1.");
    }

    #[test]
    fn ordered_bullet_task_quote_and_empty_items() {
        for (before, after) in [
            ("1. 甲", "1. 甲\n2. "),
            ("1. 甲\n1. 乙", "1. 甲\n1. 乙\n3. "),
            ("1. 甲\n2. 乙\n\n1. [ ] 丙", "1. 甲\n2. 乙\n\n1. [ ] 丙\n4. [ ] "),
            ("1. 甲\n2. 乙\n\nTasks\n1. [ ] 丙", "1. 甲\n2. 乙\n\nTasks\n1. [ ] 丙\n2. [ ] "),
            ("9) 完成", "9) 完成\n10) "),
            ("1. [x] 完成", "1. [x] 完成\n2. [ ] "),
            ("1. [x] 完成\n2. [ ] ", "1. [x] 完成\n"),
            ("- [x] Done", "- [x] Done\n- [ ] "),
            ("+ bullet", "+ bullet\n+ "),
            ("* ", ""),
            ("> a", "> a\n> "),
            ("> > item", "> > item\n> > "),
            ("> > ", "> "),
            ("> - [ ] ", "> "),
            ("> - task", "> - task\n> - "),
            ("1. parent\n   - inner", "1. parent\n   - inner\n   - "),
        ] {
            let mut doc = at_end(before);
            assert!(enter(&mut doc, false, None), "{before:?}");
            assert_eq!(doc.text(), after, "{before:?}");
            assert!(doc.undo(false));
            assert_eq!(doc.text(), before);
            assert!(doc.undo(true));
            assert_eq!(doc.text(), after);
        }
    }

    #[test]
    fn code_nonprefix_prose_max_ordinal_and_selection_are_not_rewritten() {
        for source in ["a [] 1.", "\\[] 1.", "~~~text\n[] 1.", "    [] 1.", "<pre>\n[] 1."] {
            let mut doc = at_end(source);
            let at = source.len();
            assert!(type_text(&mut doc, at..at, " ", true, None));
            assert_eq!(doc.text(), format!("{source} "));
        }
        for source in ["\u{60}\u{60}\u{60}md\n1. code", "  \u{60}\u{60}\u{60}\n- code", "> ~~~\n> 1. code",
            "    1. indented code", "we wrote 1. inline", "continued prose\n2. not a list", "999999999. cap"] {
            let mut doc = at_end(source);
            assert!(enter(&mut doc, false, None));
            assert_eq!(doc.text(), format!("{source}\n"));
        }
        let mut doc = at_end("1. early 🎵");
        doc.select(3..8, true);
        assert!(enter(&mut doc, false, None));
        assert_eq!(doc.text(), "1. \n 🎵");
        assert!(doc.undo(false));
        assert_eq!(doc.selection, 3..8);
        assert!(doc.reversed());
        doc.move_to(doc.text().len(), false);
        assert!(enter(&mut doc, true, None));
        assert_eq!(doc.text(), "1. early 🎵\n");
    }
}
