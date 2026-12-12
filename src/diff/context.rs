use crate::diff::model::Hunk;
use crate::diff::model::HunkLine;
use crate::diff::model::HunkLineKind;

/// One sub-hunk sliced from a [`Hunk`] for a requested context size.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct SubHunk<'a> {
    pub(crate) old_start: u32,
    pub(crate) old_len: u32,
    pub(crate) new_start: u32,
    pub(crate) new_len: u32,
    pub(crate) section: &'a str,
    pub(crate) lines: &'a [HunkLine],
}

/// Slice a hunk into one or more sub-hunks with at most `context` context
/// lines around each change block, merging touching or overlapping windows.
///
/// Hunks without any `Delete` or `Insert` lines (note-only or context-only)
/// are returned unchanged.
pub(crate) fn slice_hunk<'a>(hunk: &'a Hunk, context: u32) -> Vec<SubHunk<'a>> {
    let ranges = merged_context_ranges(&hunk.lines, context as usize);
    if ranges.is_empty() || (ranges.len() == 1 && ranges[0] == (0, hunk.lines.len())) {
        return vec![whole_hunk(hunk)];
    }

    // Unified diff reports a zero-length side as the line *before* the
    // insertion/deletion point, so the next actual line is `start + 1`.
    let mut next_old = if hunk.old_len == 0 {
        hunk.old_start.saturating_add(1)
    } else {
        hunk.old_start
    };
    let mut next_new = if hunk.new_len == 0 {
        hunk.new_start.saturating_add(1)
    } else {
        hunk.new_start
    };
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(ranges.len());

    for (start, end) in ranges {
        while cursor < start {
            advance_line_numbers(&hunk.lines[cursor], &mut next_old, &mut next_new);
            cursor += 1;
        }
        let sub_next_old = next_old;
        let sub_next_new = next_new;
        let mut old_len = 0u32;
        let mut new_len = 0u32;
        while cursor < end {
            match hunk.lines[cursor].kind {
                HunkLineKind::Context => {
                    old_len = old_len.saturating_add(1);
                    new_len = new_len.saturating_add(1);
                }
                HunkLineKind::Delete => {
                    old_len = old_len.saturating_add(1);
                }
                HunkLineKind::Insert => {
                    new_len = new_len.saturating_add(1);
                }
                HunkLineKind::Note => {}
            }
            advance_line_numbers(&hunk.lines[cursor], &mut next_old, &mut next_new);
            cursor += 1;
        }
        let old_start = if old_len == 0 {
            sub_next_old.saturating_sub(1)
        } else {
            sub_next_old
        };
        let new_start = if new_len == 0 {
            sub_next_new.saturating_sub(1)
        } else {
            sub_next_new
        };
        let section = find_section(hunk, start);
        out.push(SubHunk {
            old_start,
            old_len,
            new_start,
            new_len,
            section,
            lines: &hunk.lines[start..end],
        });
    }
    out
}

/// Wrap an entire `Hunk` without modifying its bounds or section header.
fn whole_hunk(hunk: &Hunk) -> SubHunk<'_> {
    SubHunk {
        old_start: hunk.old_start,
        old_len: hunk.old_len,
        new_start: hunk.new_start,
        new_len: hunk.new_len,
        section: hunk.section.as_str(),
        lines: &hunk.lines,
    }
}

/// Advance running 1-based old/new line counters past one hunk line.
fn advance_line_numbers(line: &HunkLine, next_old: &mut u32, next_new: &mut u32) {
    match line.kind {
        HunkLineKind::Context => {
            *next_old = next_old.saturating_add(1);
            *next_new = next_new.saturating_add(1);
        }
        HunkLineKind::Delete => {
            *next_old = next_old.saturating_add(1);
        }
        HunkLineKind::Insert => {
            *next_new = next_new.saturating_add(1);
        }
        HunkLineKind::Note => {}
    }
}

/// Compute merged `[start, end)` index windows covering every change block
/// plus up to `context` surrounding context lines.
fn merged_context_ranges(lines: &[HunkLine], context: usize) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        if !matches!(lines[i].kind, HunkLineKind::Delete | HunkLineKind::Insert) {
            i += 1;
            continue;
        }
        let change_start = i;
        while i < lines.len()
            && matches!(
                lines[i].kind,
                HunkLineKind::Delete | HunkLineKind::Insert | HunkLineKind::Note
            )
        {
            i += 1;
        }
        let change_end = i;
        let start = expand_left(lines, change_start, context);
        let end = expand_right(lines, change_end, context);
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 {
                if end > last.1 {
                    last.1 = end;
                }
                continue;
            }
        }
        ranges.push((start, end));
    }
    ranges
}

/// Walk backward from `change_start` across up to `context` context lines.
fn expand_left(lines: &[HunkLine], change_start: usize, context: usize) -> usize {
    let mut idx = change_start;
    let mut remaining = context;
    while idx > 0 && remaining > 0 {
        match lines[idx - 1].kind {
            HunkLineKind::Context => {
                idx -= 1;
                remaining -= 1;
            }
            // A trailing `\ No newline` note belongs to the context line before it.
            HunkLineKind::Note if idx >= 2 && lines[idx - 2].kind == HunkLineKind::Context => {
                idx -= 2;
                remaining -= 1;
            }
            _ => break,
        }
    }
    idx
}

/// Walk forward from `change_end` across up to `context` context lines,
/// keeping any `\ No newline` note attached to an included context line.
fn expand_right(lines: &[HunkLine], change_end: usize, context: usize) -> usize {
    let mut idx = change_end;
    let mut remaining = context;
    while idx < lines.len() && remaining > 0 {
        if lines[idx].kind == HunkLineKind::Context {
            idx += 1;
            remaining -= 1;
            while idx < lines.len() && lines[idx].kind == HunkLineKind::Note {
                idx += 1;
            }
        } else {
            break;
        }
    }
    idx
}

/// Find the enclosing function or section header above `start` in `hunk.lines`,
/// falling back to `hunk.section` when none is found before the hunk start.
fn find_section<'a>(hunk: &'a Hunk, start: usize) -> &'a str {
    if start == 0 {
        return hunk.section.as_str();
    }
    for line in hunk.lines[..start].iter().rev() {
        if !matches!(line.kind, HunkLineKind::Context | HunkLineKind::Delete) {
            continue;
        }
        if is_section_header(&line.text) {
            return line.text.trim();
        }
    }
    hunk.section.as_str()
}

/// Heuristic check for a function, type, or section header line (`showfunc`).
fn is_section_header(line: &str) -> bool {
    let trimmed_end = line.trim_end();
    if trimmed_end.is_empty() {
        return false;
    }
    let trimmed = trimmed_end.trim_start();
    if trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with("--")
        || trimmed.starts_with("#[")
        || trimmed.starts_with("#!")
        || trimmed.starts_with('@')
    {
        return false;
    }
    if trimmed.ends_with(';') || trimmed.ends_with(',') {
        return false;
    }
    if is_declaration_line(trimmed) {
        return true;
    }
    // Column-0 fallback (like git/sl default showfunc) for C/shell/TOML/etc.
    if line.starts_with([' ', '\t']) {
        return false;
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2 {
        return true;
    }
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return false;
    }
    const EXCLUDED_PREFIXES: &[&str] = &[
        "use ",
        "import ",
        "from ",
        "package ",
        "extern crate ",
        "return ",
        "if ",
        "for ",
        "while ",
        "switch ",
        "elif ",
        "else",
        "except",
        "finally",
        "try",
        "catch",
    ];
    for prefix in EXCLUDED_PREFIXES {
        if trimmed.starts_with(prefix) {
            return false;
        }
    }
    true
}

/// True when `trimmed` starts with a function, method, or type declaration
/// (allowing leading visibility/qualifier keywords such as `pub(crate)` or `async`).
fn is_declaration_line(trimmed: &str) -> bool {
    let mut rest = trimmed;
    loop {
        if let Some(after) = strip_pub_modifier(rest) {
            rest = after;
            continue;
        }
        let mut stripped = false;
        for kw in [
            "default ",
            "const ",
            "async ",
            "unsafe ",
            "export ",
            "public ",
            "private ",
            "protected ",
            "static ",
            "abstract ",
            "override ",
            "virtual ",
            "inline ",
            "final ",
        ] {
            if let Some(after) = rest.strip_prefix(kw) {
                rest = after.trim_start();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    const DECL_PREFIXES: &[&str] = &[
        "fn ",
        "fn<",
        "struct ",
        "enum ",
        "trait ",
        "impl ",
        "impl<",
        "mod ",
        "macro_rules! ",
        "def ",
        "class ",
        "func ",
        "function ",
        "interface ",
        "namespace ",
    ];
    DECL_PREFIXES.iter().any(|prefix| rest.starts_with(prefix))
}

/// Strip leading Rust `pub` or `pub(...)` visibility prefix if present.
fn strip_pub_modifier(s: &str) -> Option<&str> {
    if let Some(after) = s.strip_prefix("pub ") {
        return Some(after.trim_start());
    }
    let after_open = s.strip_prefix("pub(")?;
    let close = after_open.find(')')?;
    let after_close = &after_open[close + 1..];
    if after_close.starts_with(' ') {
        Some(after_close.trim_start())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::diff::context::SubHunk;
    use crate::diff::context::slice_hunk;
    use crate::diff::model::HunkLine;
    use crate::diff::model::HunkLineKind;
    use crate::diff::parse::parse_diff;

    fn ctx(text: &str) -> HunkLine {
        HunkLine {
            kind: HunkLineKind::Context,
            text: text.to_owned(),
        }
    }

    fn del(text: &str) -> HunkLine {
        HunkLine {
            kind: HunkLineKind::Delete,
            text: text.to_owned(),
        }
    }

    fn ins(text: &str) -> HunkLine {
        HunkLine {
            kind: HunkLineKind::Insert,
            text: text.to_owned(),
        }
    }

    fn note(text: &str) -> HunkLine {
        HunkLine {
            kind: HunkLineKind::Note,
            text: text.to_owned(),
        }
    }

    #[test]
    fn test_slice_splits_wide_hunk_and_recomputes_ranges() {
        let input = b"\
diff --git a/foo.rs b/foo.rs
--- a/foo.rs
+++ b/foo.rs
@@ -1,14 +1,14 @@
 fn first() {
     let a = 1;
-    let b = 2;
+    let b = 20;
     let c = 3;
 }
 
 fn second() {
     let x = 1;
     let y = 2;
     let z = 3;
-    let w = 4;
+    let w = 40;
     let v = 5;
 }
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];

        // Context 1 splits into two sub-hunks with reconstructed showfunc headers.
        let subs = slice_hunk(hunk, 1);
        assert_eq!(2, subs.len());
        assert_eq!(
            SubHunk {
                old_start: 2,
                old_len: 3,
                new_start: 2,
                new_len: 3,
                section: "fn first() {",
                lines: &[
                    ctx("    let a = 1;"),
                    del("    let b = 2;"),
                    ins("    let b = 20;"),
                    ctx("    let c = 3;"),
                ],
            },
            subs[0]
        );
        assert_eq!(
            SubHunk {
                old_start: 10,
                old_len: 3,
                new_start: 10,
                new_len: 3,
                section: "fn second() {",
                lines: &[
                    ctx("    let z = 3;"),
                    del("    let w = 4;"),
                    ins("    let w = 40;"),
                    ctx("    let v = 5;"),
                ],
            },
            subs[1]
        );

        // Context 4 touches across the 7 context lines between changes (4+4 >= 7) and merges.
        let merged = slice_hunk(hunk, 4);
        assert_eq!(1, merged.len());
        assert_eq!(1, merged[0].old_start);
        assert_eq!(14, merged[0].old_len);
    }

    #[test]
    fn test_slice_zero_context_pure_insertion_and_deletion() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,6 +1,6 @@
 l1
+inserted
 l2
 l3
-deleted
 l4
 l5
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        let subs = slice_hunk(hunk, 0);
        assert_eq!(2, subs.len());

        // Pure insertion after old line 1 -> @@ -1,0 +2 @@
        assert_eq!(1, subs[0].old_start);
        assert_eq!(0, subs[0].old_len);
        assert_eq!(2, subs[0].new_start);
        assert_eq!(1, subs[0].new_len);
        assert_eq!(&[ins("inserted")], subs[0].lines);

        // Pure deletion of old line 4 after new line 4 -> @@ -4 +4,0 @@
        assert_eq!(4, subs[1].old_start);
        assert_eq!(1, subs[1].old_len);
        assert_eq!(4, subs[1].new_start);
        assert_eq!(0, subs[1].new_len);
        assert_eq!(&[del("deleted")], subs[1].lines);
    }

    #[test]
    fn test_slice_finds_indented_method_and_falls_back_to_outer_section() {
        let input = b"\
diff --git a/lib.rs b/lib.rs
--- a/lib.rs
+++ b/lib.rs
@@ -10,10 +10,10 @@ impl Outer {
     // leading comment
     let x = 1;
-    let y = 2;
+    let y = 3;
     let z = 4;
 
     pub(crate) fn inner(&mut self) {
         let a = 1;
         let b = 2;
-        let c = 3;
+        let c = 4;
     }
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        let subs = slice_hunk(hunk, 1);
        assert_eq!(2, subs.len());
        // First sub-hunk has no header above it inside the hunk -> falls back to outer section.
        assert_eq!("impl Outer {", subs[0].section);
        // Second sub-hunk finds the indented `pub(crate) fn inner`.
        assert_eq!("pub(crate) fn inner(&mut self) {", subs[1].section);
    }

    #[test]
    fn test_slice_preserves_no_newline_notes() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,4 +1,4 @@
-a
+b
 c
 d
 e
\\ No newline at end of file
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];

        // Context 1 drops `e` and its attached `\ No newline` note.
        let narrow = slice_hunk(hunk, 1);
        assert_eq!(1, narrow.len());
        assert_eq!(&[del("a"), ins("b"), ctx("c")], narrow[0].lines);

        // Context 3 keeps `e` and therefore keeps the `\ No newline` note.
        let wide = slice_hunk(hunk, 3);
        assert_eq!(1, wide.len());
        assert_eq!(
            &[
                del("a"),
                ins("b"),
                ctx("c"),
                ctx("d"),
                ctx("e"),
                note("\\ No newline at end of file"),
            ],
            wide[0].lines
        );
    }

    #[test]
    fn test_slice_preserves_context_only_hunk() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@
 l1
 l2
 l3
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        let subs = slice_hunk(hunk, 0);
        assert_eq!(1, subs.len());
        assert_eq!(3, subs[0].lines.len());
    }

    #[test]
    fn test_slice_zero_context_insertion_at_top_of_file() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,4 @@
+top
 l1
 l2
 l3
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        let subs = slice_hunk(hunk, 0);
        assert_eq!(1, subs.len());
        assert_eq!(0, subs[0].old_start);
        assert_eq!(0, subs[0].old_len);
        assert_eq!(1, subs[0].new_start);
        assert_eq!(1, subs[0].new_len);
        assert_eq!(&[ins("top")], subs[0].lines);
    }

    #[test]
    fn test_slice_keeps_no_newline_note_inside_change_block() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,4 +1,4 @@
 l1
 l2
 l3
-old
\\ No newline at end of file
+new
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        let subs = slice_hunk(hunk, 1);
        assert_eq!(1, subs.len());
        assert_eq!(3, subs[0].old_start);
        assert_eq!(2, subs[0].old_len);
        assert_eq!(3, subs[0].new_start);
        assert_eq!(2, subs[0].new_len);
        assert_eq!(
            &[
                ctx("l3"),
                del("old"),
                note("\\ No newline at end of file"),
                ins("new"),
            ],
            subs[0].lines
        );
    }

    #[test]
    fn test_slice_merge_boundary_at_twice_context() {
        let input = b"\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,7 +1,7 @@
-a
+A
 c1
 c2
 c3
 c4
 c5
-b
+B
";
        let output = parse_diff(input);
        let hunk = &output.files()[0].hunks[0];
        // 5 context lines between changes: context=2 leaves c3 uncovered -> 2 sub-hunks.
        assert_eq!(2, slice_hunk(hunk, 2).len());
        // context=3 covers 3+3 >= 5 -> merges into 1 sub-hunk.
        assert_eq!(1, slice_hunk(hunk, 3).len());
    }
}
