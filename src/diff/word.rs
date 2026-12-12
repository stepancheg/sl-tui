use std::collections::HashMap;

/// Skip word diff when a single contiguous change block is too large to
/// be useful or cheap to diff at token granularity.
const MAX_BLOCK_BYTES: usize = 256 * 1024;
const MAX_BLOCK_TOKENS: usize = 40_000;

/// Contiguous slice of a single diff line marked as changed or unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WordSegment<'a> {
    pub(crate) text: &'a str,
    pub(crate) changed: bool,
}

/// Word-level change segments for paired deleted and inserted lines in a
/// contiguous change block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WordDiff<'a> {
    /// One segment list per deleted line, in input order.
    pub(crate) deleted: Vec<Vec<WordSegment<'a>>>,
    /// One segment list per inserted line, in input order.
    pub(crate) inserted: Vec<Vec<WordSegment<'a>>>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Token<'a> {
    Text(&'a str),
    Newline,
}

#[derive(Clone, Copy)]
struct MatchBlock {
    a1: usize,
    a2: usize,
    b1: usize,
    b2: usize,
}

#[derive(Clone, Copy)]
struct PosEntry {
    epoch: u32,
    pos_i: usize,
    len: usize,
}

struct BdiffState {
    a_class: Vec<usize>,
    a_head: Vec<Option<usize>>,
    b_class: Vec<usize>,
    b_next: Vec<Option<usize>>,
    pos: Vec<PosEntry>,
    epoch: u32,
}

/// Compute word-level diff segments for a contiguous delete/insert block,
/// matching Sapling's `experimental.worddiff` algorithm (`wordsplitter` +
/// `bdiff`).
///
/// Returns `None` when either side is empty or the block exceeds the size
/// budget, signaling the caller to style whole lines instead.
pub(crate) fn word_diff<'a>(deleted: &[&'a str], inserted: &[&'a str]) -> Option<WordDiff<'a>> {
    if deleted.is_empty() || inserted.is_empty() {
        return None;
    }
    let total_bytes: usize = deleted
        .iter()
        .chain(inserted.iter())
        .map(|s| s.len().saturating_add(1))
        .sum();
    if total_bytes > MAX_BLOCK_BYTES {
        return None;
    }

    let al = tokenize_lines(deleted);
    let bl = tokenize_lines(inserted);
    if al.len().saturating_add(bl.len()) > MAX_BLOCK_TOKENS {
        return None;
    }

    let mut matches = bdiff_matches(&al, &bl);
    shift_change_sliders(&al, &bl, &mut matches);
    let mut del_flags = vec![true; al.len()];
    let mut ins_flags = vec![true; bl.len()];
    for m in matches {
        for flag in &mut del_flags[m.a1..m.a2] {
            *flag = false;
        }
        for flag in &mut ins_flags[m.b1..m.b2] {
            *flag = false;
        }
    }

    Some(WordDiff {
        deleted: build_line_segments(deleted, &al, &del_flags),
        inserted: build_line_segments(inserted, &bl, &ins_flags),
    })
}

fn tokenize_lines<'a>(lines: &[&'a str]) -> Vec<Token<'a>> {
    let mut tokens = Vec::new();
    for line in lines {
        tokenize_line(line, &mut tokens);
        tokens.push(Token::Newline);
    }
    tokens
}

/// Match Sapling's `patch.wordsplitter`:
/// `(\t+| +|[a-zA-Z0-9_\x80-\xff]+|[^ \ta-zA-Z0-9_\x80-\xff])`.
fn tokenize_line<'a>(line: &'a str, out: &mut Vec<Token<'a>>) {
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let end = if c == '\t' {
            rest.find(|ch| ch != '\t').unwrap_or(rest.len())
        } else if c == ' ' {
            rest.find(|ch| ch != ' ').unwrap_or(rest.len())
        } else if is_word_char(c) {
            rest.find(|ch| !is_word_char(ch)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (tok, tail) = rest.split_at(end);
        out.push(Token::Text(tok));
        rest = tail;
    }
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TokenKind {
    Newline,
    Space,
    Word,
    Punct,
}

fn token_kind(token: Token<'_>) -> TokenKind {
    match token {
        Token::Newline => TokenKind::Newline,
        Token::Text(s) => match s.chars().next() {
            Some(' ' | '\t') => TokenKind::Space,
            Some(c) if is_word_char(c) => TokenKind::Word,
            _ => TokenKind::Punct,
        },
    }
}

/// Shift pure-insertion and pure-deletion sliders to cleaner token
/// boundaries (newlines, then whitespace, then delimiters) without
/// changing the number of matched tokens.
///
/// For example, inserting `./prod/hades/lib/jwk/Cargo.toml` before
/// `./prod/hades/lib/linux/Cargo.toml` shares the `./prod/hades/lib/`
/// prefix, so `bdiff` can place the diff inside the path
/// (`jwk/Cargo.toml ./prod/hades/lib/`). Sliding shifts it to
/// `./prod/hades/lib/jwk/Cargo.toml `.
fn shift_change_sliders<'a>(a: &[Token<'a>], b: &[Token<'a>], matches: &mut Vec<MatchBlock>) {
    if matches.is_empty() {
        return;
    }

    // Empty sentinels at both ends let start/end gaps slide uniformly
    // into adjacent matches without special-casing boundary indices.
    let mut blocks = Vec::with_capacity(matches.len() + 2);
    blocks.push(MatchBlock {
        a1: 0,
        a2: 0,
        b1: 0,
        b2: 0,
    });
    blocks.extend(matches.iter().copied());
    blocks.push(MatchBlock {
        a1: a.len(),
        a2: a.len(),
        b1: b.len(),
        b2: b.len(),
    });

    for g in 1..blocks.len() {
        let prev = blocks[g - 1];
        let next = blocks[g];
        let a1 = prev.a2;
        let a2 = next.a1;
        let b1 = prev.b2;
        let b2 = next.b1;

        if a1 == a2 && b1 < b2 {
            // Pure insertion of `b[b1..b2]`.
            let prev_len = prev.b2 - prev.b1;
            let next_len = next.b2 - next.b1;
            let best_start = best_slider_start(b, b1, b2, prev_len, next_len);
            let (left, right) = blocks.split_at_mut(g);
            apply_slider_shift(&mut left[g - 1], &mut right[0], b1, best_start);
        } else if b1 == b2 && a1 < a2 {
            // Pure deletion of `a[a1..a2]`.
            let prev_len = prev.a2 - prev.a1;
            let next_len = next.a2 - next.a1;
            let best_start = best_slider_start(a, a1, a2, prev_len, next_len);
            let (left, right) = blocks.split_at_mut(g);
            apply_slider_shift(&mut left[g - 1], &mut right[0], a1, best_start);
        }
    }

    matches.clear();
    for block in blocks {
        if block.a1 < block.a2 {
            matches.push(block);
        }
    }
}

fn best_slider_start<'a>(
    tokens: &[Token<'a>],
    start: usize,
    end: usize,
    prev_len: usize,
    next_len: usize,
) -> usize {
    let mut max_left = 0usize;
    while max_left < prev_len && tokens[start - 1 - max_left] == tokens[end - 1 - max_left] {
        max_left += 1;
    }
    let mut max_right = 0usize;
    while max_right < next_len && tokens[start + max_right] == tokens[end + max_right] {
        max_right += 1;
    }
    if max_left == 0 && max_right == 0 {
        return start;
    }

    let len = end - start;
    let first = start - max_left;
    let last = start + max_right;
    let mut best_start = start;
    let mut best_score = slider_score(tokens, start, end);
    for cand_start in first..=last {
        let score = slider_score(tokens, cand_start, cand_start + len);
        if score > best_score || (score == best_score && cand_start > best_start) {
            best_score = score;
            best_start = cand_start;
        }
    }
    best_start
}

fn apply_slider_shift(
    prev: &mut MatchBlock,
    next: &mut MatchBlock,
    orig_start: usize,
    best_start: usize,
) {
    if best_start < orig_start {
        let shift = orig_start - best_start;
        prev.a2 -= shift;
        prev.b2 -= shift;
        next.a1 -= shift;
        next.b1 -= shift;
    } else if best_start > orig_start {
        let shift = best_start - orig_start;
        prev.a2 += shift;
        prev.b2 += shift;
        next.a1 += shift;
        next.b1 += shift;
    }
}

fn slider_score(tokens: &[Token<'_>], start: usize, end: usize) -> u32 {
    let before = if start > 0 {
        Some(token_kind(tokens[start - 1]))
    } else {
        None
    };
    let left_in = token_kind(tokens[start]);
    let right_in = token_kind(tokens[end - 1]);
    let after = tokens.get(end).map(|&tok| token_kind(tok));

    let left_score = match (before, left_in) {
        (None | Some(TokenKind::Newline), _) => 40,
        (Some(TokenKind::Space), k) if k != TokenKind::Space => 30,
        (Some(k), TokenKind::Space) if k != TokenKind::Space => 25,
        (_, TokenKind::Newline) => 20,
        (Some(TokenKind::Punct), TokenKind::Word) => 10,
        (Some(TokenKind::Word), TokenKind::Punct) => 5,
        _ => 0,
    };
    let right_score = match (right_in, after) {
        (TokenKind::Newline, _) => 40,
        (_, None | Some(TokenKind::Newline)) => 35,
        (TokenKind::Space, Some(k)) if k != TokenKind::Space => 30,
        (k, Some(TokenKind::Space)) if k != TokenKind::Space => 25,
        (TokenKind::Punct, Some(TokenKind::Word)) => 10,
        (TokenKind::Word, Some(TokenKind::Punct)) => 5,
        _ => 0,
    };
    left_score + right_score
}

fn build_line_segments<'a>(
    lines: &[&'a str],
    tokens: &[Token<'a>],
    changed_flags: &[bool],
) -> Vec<Vec<WordSegment<'a>>> {
    let mut result = Vec::with_capacity(lines.len());
    let mut line_idx = 0usize;
    let mut byte_pos = 0usize;
    let mut current: Vec<(usize, usize, bool)> = Vec::new();

    for (&token, &changed) in tokens.iter().zip(changed_flags.iter()) {
        match token {
            Token::Newline => {
                let line = lines[line_idx];
                let segments = current
                    .iter()
                    .map(|&(start, end, is_changed)| WordSegment {
                        text: &line[start..end],
                        changed: is_changed,
                    })
                    .collect();
                result.push(segments);
                current.clear();
                line_idx += 1;
                byte_pos = 0;
            }
            Token::Text(text) => {
                let len = text.len();
                let end = byte_pos + len;
                if let Some(last) = current.last_mut()
                    && last.2 == changed
                {
                    last.1 = end;
                } else {
                    current.push((byte_pos, end, changed));
                }
                byte_pos = end;
            }
        }
    }

    result
}

/// Port of Sapling/Mercurial's `bdiff.c` matching-block finder.
fn bdiff_matches<'a>(a: &[Token<'a>], b: &[Token<'a>]) -> Vec<MatchBlock> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }

    let bn = b.len();
    let mut classes: HashMap<Token<'a>, (usize, Option<usize>, usize)> = HashMap::new();
    let mut b_class = Vec::with_capacity(bn);
    let mut b_next = Vec::with_capacity(bn);

    for (i, &tok) in b.iter().enumerate() {
        let next_id = classes.len();
        let entry = classes.entry(tok).or_insert((next_id, None, 0));
        b_class.push(entry.0);
        b_next.push(entry.1);
        entry.1 = Some(i);
        entry.2 += 1;
    }

    // Popularity threshold from bdiff.c: skip indexing very frequent tokens
    // so common delimiters do not cause quadratic blowup.
    let threshold = if bn >= 31_000 {
        bn / 1000
    } else {
        1_000_000 / (bn + 1)
    };

    let mut a_class = Vec::with_capacity(a.len());
    let mut a_head = Vec::with_capacity(a.len());
    for &tok in a {
        match classes.get(&tok) {
            Some(&(id, head, count)) => {
                a_class.push(id);
                a_head.push(if count <= threshold { head } else { None });
            }
            None => {
                a_class.push(usize::MAX);
                a_head.push(None);
            }
        }
    }

    let mut state = BdiffState {
        a_class,
        a_head,
        b_class,
        b_next,
        pos: vec![
            PosEntry {
                epoch: 0,
                pos_i: 0,
                len: 0,
            };
            bn
        ],
        epoch: 0,
    };

    let mut matches = Vec::new();
    let mut stack = Vec::new();
    stack.push((0usize, a.len(), 0usize, bn));

    while let Some((mut a1, a2, mut b1, b2)) = stack.pop() {
        while a1 < a2 && b1 < b2 {
            let Some((mi, mj, mk)) = state.longest_match(a1, a2, b1, b2) else {
                break;
            };
            if a1 < mi && b1 < mj {
                stack.push((a1, mi, b1, mj));
            }
            matches.push(MatchBlock {
                a1: mi,
                a2: mi + mk,
                b1: mj,
                b2: mj + mk,
            });
            a1 = mi + mk;
            b1 = mj + mk;
        }
    }

    matches.sort_unstable_by_key(|m| m.a1);
    matches
}

impl BdiffState {
    fn next_epoch(&mut self) -> u32 {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            for entry in &mut self.pos {
                entry.epoch = 0;
            }
            self.epoch = 1;
        }
        self.epoch
    }

    fn longest_match(
        &mut self,
        a1: usize,
        a2: usize,
        b1: usize,
        b2: usize,
    ) -> Option<(usize, usize, usize)> {
        let a_start = if a2 - a1 > 30_000 { a2 - 30_000 } else { a1 };
        let half = (a_start + a2 - 1) / 2;
        let bhalf = (b1 + b2 - 1) / 2;
        let epoch = self.next_epoch();

        let mut mi = a_start;
        let mut mj = b1;
        let mut mk = 0usize;

        for i in a_start..a2 {
            let mut cur = self.a_head[i];
            while let Some(j) = cur {
                if j < b2 {
                    break;
                }
                cur = self.b_next[j];
            }
            while let Some(j) = cur {
                if j < b1 {
                    break;
                }
                let mut k = 1usize;
                while j >= b1 + k && i >= a_start + k {
                    let prev = self.pos[j - k];
                    if prev.epoch == epoch && prev.pos_i == i - k {
                        k += prev.len;
                        break;
                    }
                    if self.a_class[i - k] != self.b_class[j - k] {
                        break;
                    }
                    k += 1;
                }
                self.pos[j] = PosEntry {
                    epoch,
                    pos_i: i,
                    len: k,
                };

                if k > mk {
                    mi = i;
                    mj = j;
                    mk = k;
                } else if k == mk {
                    if i > mi && i <= half && j > b1 {
                        mi = i;
                        mj = j;
                    } else if i == mi && (mj > bhalf || i == a_start) {
                        mj = j;
                    }
                }
                cur = self.b_next[j];
            }
        }

        if mk == 0 {
            return None;
        }
        mi = mi + 1 - mk;
        mj = mj + 1 - mk;

        // Extend forward across any trailing popular tokens that were skipped
        // during chain lookup.
        while mi + mk < a2 && mj + mk < b2 && self.a_class[mi + mk] == self.b_class[mj + mk] {
            mk += 1;
        }

        Some((mi, mj, mk))
    }
}

#[cfg(test)]
mod tests {
    use crate::diff::word::WordSegment;
    use crate::diff::word::word_diff;

    fn seg(text: &str, changed: bool) -> WordSegment<'_> {
        WordSegment { text, changed }
    }

    #[test]
    fn test_word_diff_empty_side_returns_none() {
        assert_eq!(None, word_diff(&["a"], &[]));
        assert_eq!(None, word_diff(&[], &["a"]));
        assert_eq!(None, word_diff(&[], &[]));
    }

    #[test]
    fn test_word_diff_single_line_word_replacement() {
        let wd = word_diff(
            &["this is the first line"],
            &["that is the first paragraph"],
        )
        .unwrap();
        assert_eq!(
            vec![vec![
                seg("this", true),
                seg(" is the first ", false),
                seg("line", true),
            ]],
            wd.deleted
        );
        assert_eq!(
            vec![vec![
                seg("that", true),
                seg(" is the first ", false),
                seg("paragraph", true),
            ]],
            wd.inserted
        );
    }

    /// Mirrors Sapling's `test-diff-color.t` multi-line worddiff cases.
    #[test]
    fn test_word_diff_multiline_matches_sapling() {
        let deleted = [
            "this is the first line",
            "this is the second line",
            "    third line starts with space",
            "+ starts with a plus sign",
        ];
        let inserted = [
            "that is the first paragraph",
            "    this is the second line",
            "third line starts with space",
            "- starts with a minus sign",
        ];
        let wd = word_diff(&deleted, &inserted).unwrap();
        assert_eq!(
            vec![
                vec![
                    seg("this", true),
                    seg(" is the first ", false),
                    seg("line", true),
                ],
                vec![seg("this is the second line", false)],
                vec![
                    seg("    ", true),
                    seg("third line starts with space", false)
                ],
                vec![
                    seg("+", true),
                    seg(" starts with a ", false),
                    seg("plus", true),
                    seg(" sign", false),
                ],
            ],
            wd.deleted
        );
        assert_eq!(
            vec![
                vec![
                    seg("that", true),
                    seg(" is the first ", false),
                    seg("paragraph", true),
                ],
                vec![seg("    ", true), seg("this is the second line", false)],
                vec![seg("third line starts with space", false)],
                vec![
                    seg("-", true),
                    seg(" starts with a ", false),
                    seg("minus", true),
                    seg(" sign", false),
                ],
            ],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_unequal_line_counts() {
        let wd = word_diff(
            &["be changed into three!"],
            &[
                "(entirely magically,",
                " assuming this works)",
                "be changed into four!",
            ],
        )
        .unwrap();
        assert_eq!(
            vec![vec![
                seg("be changed into ", false),
                seg("three", true),
                seg("!", false),
            ]],
            wd.deleted
        );
        assert_eq!(
            vec![
                vec![seg("(entirely magically,", true)],
                vec![seg(" assuming this works)", true)],
                vec![
                    seg("be changed into ", false),
                    seg("four", true),
                    seg("!", false),
                ],
            ],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_collapse_lines() {
        let wd = word_diff(
            &[
                "three of those lines will",
                "collapse onto one",
                "(to see if it works)",
            ],
            &["three of those lines have", "collapsed onto one"],
        )
        .unwrap();
        assert_eq!(
            vec![
                vec![seg("three of those lines ", false), seg("will", true)],
                vec![seg("collapse", true), seg(" onto one", false)],
                vec![seg("(to see if it works)", true)],
            ],
            wd.deleted
        );
        assert_eq!(
            vec![
                vec![seg("three of those lines ", false), seg("have", true)],
                vec![seg("collapsed", true), seg(" onto one", false)],
            ],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_multibyte_utf8_not_split() {
        let wd = word_diff(&["blah \u{30a2} blah"], &["blah \u{30a4} blah"]).unwrap();
        assert_eq!(
            vec![vec![
                seg("blah ", false),
                seg("\u{30a2}", true),
                seg(" blah", false),
            ]],
            wd.deleted
        );
        assert_eq!(
            vec![vec![
                seg("blah ", false),
                seg("\u{30a4}", true),
                seg(" blah", false),
            ]],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_preserves_empty_lines() {
        let wd = word_diff(&["", "keep", ""], &["added", "keep"]).unwrap();
        assert_eq!(
            vec![Vec::new(), vec![seg("keep", false)], Vec::new()],
            wd.deleted
        );
        assert_eq!(
            vec![vec![seg("added", true)], vec![seg("keep", false)]],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_reconstructs_exact_input_lines() {
        let deleted = [
            "fn foo(a: usize, b: &str) -> bool {",
            "\tlet x = a + 1;",
            "    x > 0",
            "}",
        ];
        let inserted = [
            "fn bar(a: u64, b: &str) -> bool {",
            "\tlet x = a + 2;",
            "    x >= 0",
            "}",
        ];
        let wd = word_diff(&deleted, &inserted).unwrap();
        assert_eq!(deleted.len(), wd.deleted.len());
        assert_eq!(inserted.len(), wd.inserted.len());
        for (orig, segs) in deleted.iter().zip(wd.deleted.iter()) {
            let joined: String = segs.iter().map(|s| s.text).collect();
            assert_eq!(*orig, joined);
        }
        for (orig, segs) in inserted.iter().zip(wd.inserted.iter()) {
            let joined: String = segs.iter().map(|s| s.text).collect();
            assert_eq!(*orig, joined);
        }
    }

    #[test]
    fn test_word_diff_skips_oversized_block() {
        let big = "a".repeat(300 * 1024);
        assert_eq!(None, word_diff(&[&big], &["b"]));
    }

    #[test]
    fn test_word_diff_slides_insertion_to_whitespace_boundary() {
        let old = "./prod/hades/server/identity/Cargo.toml ./prod/hades/lib/linux/Cargo.toml";
        let new = "./prod/hades/server/identity/Cargo.toml ./prod/hades/lib/jwk/Cargo.toml ./prod/hades/lib/linux/Cargo.toml";
        let wd = word_diff(&[old], &[new]).unwrap();
        assert_eq!(vec![vec![seg(old, false)]], wd.deleted);
        assert_eq!(
            vec![vec![
                seg("./prod/hades/server/identity/Cargo.toml ", false),
                seg("./prod/hades/lib/jwk/Cargo.toml ", true),
                seg("./prod/hades/lib/linux/Cargo.toml", false),
            ]],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_slides_deletion_to_whitespace_boundary() {
        let old = "./prod/hades/server/identity/Cargo.toml ./prod/hades/lib/jwk/Cargo.toml ./prod/hades/lib/linux/Cargo.toml";
        let new = "./prod/hades/server/identity/Cargo.toml ./prod/hades/lib/linux/Cargo.toml";
        let wd = word_diff(&[old], &[new]).unwrap();
        assert_eq!(
            vec![vec![
                seg("./prod/hades/server/identity/Cargo.toml ", false),
                seg("./prod/hades/lib/jwk/Cargo.toml ", true),
                seg("./prod/hades/lib/linux/Cargo.toml", false),
            ]],
            wd.deleted
        );
        assert_eq!(vec![vec![seg(new, false)]], wd.inserted);
    }

    #[test]
    fn test_word_diff_slides_start_and_end_of_line_insertions() {
        let old_start = "./prod/hades/lib/linux/Cargo.toml";
        let new_start = "./prod/hades/lib/jwk/Cargo.toml ./prod/hades/lib/linux/Cargo.toml";
        let wd = word_diff(&[old_start], &[new_start]).unwrap();
        assert_eq!(
            vec![vec![
                seg("./prod/hades/lib/jwk/Cargo.toml ", true),
                seg("./prod/hades/lib/linux/Cargo.toml", false),
            ]],
            wd.inserted
        );

        let old_end = "./prod/hades/lib/hex/Cargo.toml";
        let new_end = "./prod/hades/lib/hex/Cargo.toml ./prod/hades/lib/jwk/Cargo.toml";
        let wd = word_diff(&[old_end], &[new_end]).unwrap();
        assert_eq!(
            vec![vec![
                seg("./prod/hades/lib/hex/Cargo.toml", false),
                seg(" ./prod/hades/lib/jwk/Cargo.toml", true),
            ]],
            wd.inserted
        );
    }

    #[test]
    fn test_word_diff_slides_comma_separated_argument() {
        let wd = word_diff(&["foo(a, c)"], &["foo(a, b, c)"]).unwrap();
        assert_eq!(
            vec![vec![
                seg("foo(a, ", false),
                seg("b, ", true),
                seg("c)", false),
            ]],
            wd.inserted
        );
    }
}
