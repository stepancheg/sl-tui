use std::collections::HashMap;

use unicode_width::UnicodeWidthStr;

use crate::repo::digest::CommitDigest;
use crate::repo::pr_status::status::PrCheck;
use crate::repo::pr_status::status::PrReview;
use crate::repo::pr_status::status::PrStatus;
use crate::repo::sl::smartlog::SmartlogCommit;
use crate::repo::sl::smartlog::SmartlogRow;
use crate::repo::sl::smartlog::SmartlogRowKind;
use crate::repo::sl::smartlog::SmartlogView;
use crate::term::bg::TerminalBg;
use crate::term::color::TerminalColor;
use crate::term::line::Line;
use crate::term::style::Style;
use crate::term::width::Width;
use crate::theme::SSL_ACCEPTED_STYLE;
use crate::theme::SSL_COMMITTED_STYLE;
use crate::theme::SSL_LAND_ENQUEUED_STYLE;
use crate::theme::SSL_LAND_FAILED_STYLE;
use crate::theme::SSL_LANDING_STYLE;
use crate::theme::SSL_REVIEW_STYLE;
use crate::theme::SSL_REVISION_STYLE;
use crate::theme::SSL_SIGNAL_FAILED_STYLE;
use crate::theme::SSL_SIGNAL_IN_PROGRESS_STYLE;
use crate::theme::SSL_SIGNAL_OKAY_STYLE;
use crate::theme::SSL_UNPUBLISHED_STYLE;
use crate::theme::row_highlight;
use crate::util::time::ts_secs::TimestampsSecs;

/// Selected smartlog commit: full node digest and its index in the
/// view that selection was made against. [`SmartlogSelection::resolve`]
/// matches the digest first so a new commit on top does not move the
/// highlight; if that commit is gone, the index is used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SmartlogSelection {
    pub(crate) digest: CommitDigest,
    pub(crate) index: usize,
}

impl SmartlogSelection {
    pub(crate) fn at(view: &SmartlogView, index: usize) -> Option<SmartlogSelection> {
        let commit = view.commits.get(index)?;
        Some(SmartlogSelection {
            digest: commit.node.clone(),
            index,
        })
    }

    /// Index in `view` of this selection. Digest wins; otherwise the
    /// stored index if it is still in range.
    pub(crate) fn resolve(&self, view: &SmartlogView) -> Option<usize> {
        for (i, commit) in view.commits.iter().enumerate() {
            if commit.node == self.digest {
                return Some(i);
            }
        }
        if self.index < view.commits.len() {
            return Some(self.index);
        }
        None
    }
}

/// Paint smartlog rows in the `sl sl` layout: graph, then hash, age,
/// author, bookmarks, and `#N`, with the description on the next row.
pub(crate) fn render_lines(
    view: &SmartlogView,
    selected: Option<&SmartlogSelection>,
    statuses: &HashMap<u64, PrStatus>,
    now_unix: TimestampsSecs,
    terminal_bg: TerminalBg,
    width: Width,
) -> Vec<Line> {
    let selected_index = match selected {
        Some(sel) => sel.resolve(view),
        None => None,
    };
    let mut lines = Vec::new();
    for row in &view.rows {
        let commit = match row.commit {
            Some(index) => view.commits.get(index),
            None => None,
        };
        let selected_row = match (selected_index, row.commit) {
            (Some(sel), Some(index)) => sel == index,
            _ => false,
        };
        let phase_style = match commit {
            Some(c) => phase_style(c, selected_row, terminal_bg),
            None => plain_row_style(selected_row, terminal_bg),
        };
        let mut line = Line::new();
        match row.kind {
            SmartlogRowKind::Header => {
                let Some(c) = commit else {
                    continue;
                };
                line.push_styled(&row.graph, phase_style);
                line.push_styled(&short_node(&c.node.0), phase_style);
                let age = format_age(c.date_unix, now_unix);
                let mut meta = Style::default();
                meta.dim = true;
                apply_row_bg(&mut meta, selected_row, terminal_bg);
                if !age.is_empty() {
                    line.push_styled("  ", meta);
                    line.push_styled(&age, meta);
                }
                if !c.author.is_empty() {
                    line.push_styled("  ", meta);
                    line.push_styled(&c.author, meta);
                }
                let mut book = Style::fg(TerminalColor::Cyan);
                apply_row_bg(&mut book, selected_row, terminal_bg);
                for name in &c.bookmarks {
                    line.push_styled("  ", book);
                    line.push_styled(name, book);
                }
                if let Some(pr) = c.github_pr {
                    // Spaces stay unlinked and not underlined; only `#N` is.
                    // With a fetched status this matches `sl ssl`: `#N`,
                    // the review word, and the CI glyph.
                    let plain = plain_row_style(selected_row, terminal_bg);
                    line.push_styled("  ", plain);
                    match statuses.get(&pr) {
                        Some(status) => {
                            push_pr_status(&mut line, pr, status, view, selected_row, terminal_bg);
                        }
                        None => {
                            let mut pr_style = plain;
                            pr_style.underline = true;
                            let label = format!("#{pr}");
                            match &view.forge {
                                Some(forge) => {
                                    line.push_linked(&label, pr_style, &forge.pull_url(pr));
                                }
                                None => {
                                    line.push_styled(&label, pr_style);
                                }
                            }
                        }
                    }
                }
            }
            SmartlogRowKind::Desc => {
                let Some(c) = commit else {
                    continue;
                };
                let text_col = UnicodeWidthStr::width(row_header_graph(view, c, row).as_str());
                let padded = pad_graph(&row.graph, text_col);
                let mut graph_style = Style::default();
                apply_row_bg(&mut graph_style, selected_row, terminal_bg);
                line.push_styled(&padded, graph_style);
                let mut desc_style = Style::default();
                if c.current {
                    desc_style.bold = true;
                }
                apply_row_bg(&mut desc_style, selected_row, terminal_bg);
                line.push_styled(&c.desc, desc_style);
            }
            SmartlogRowKind::Edge => {
                let mut graph_style = Style::default();
                apply_row_bg(&mut graph_style, selected_row, terminal_bg);
                line.push_styled(&row.graph, graph_style);
            }
        }
        // Selected rows fill to the right edge, same as the diffstat.
        if selected_row {
            let cols = usize::try_from(width.0).unwrap_or(0);
            let used = usize::try_from(line.width().0).unwrap_or(0);
            if used < cols {
                let mut pad_style = Style::default();
                apply_row_bg(&mut pad_style, true, terminal_bg);
                line.push_styled(&" ".repeat(cols - used), pad_style);
            }
        }
        lines.push(line);
    }
    lines
}

/// `#N <status> <glyph>` in the ssl colors. `#N` keeps the PR link.
fn push_pr_status(
    line: &mut Line,
    pr: u64,
    status: &PrStatus,
    view: &SmartlogView,
    selected_row: bool,
    terminal_bg: TerminalBg,
) {
    let mut review_style = review_style(status.review);
    apply_row_bg(&mut review_style, selected_row, terminal_bg);
    let mut link_style = review_style;
    link_style.underline = true;
    let label = format!("#{pr}");
    match &view.forge {
        Some(forge) => {
            line.push_linked(&label, link_style, &forge.pull_url(pr));
        }
        None => {
            line.push_styled(&label, link_style);
        }
    }
    line.push_styled(" ", review_style);
    line.push_styled(status.review_text(), review_style);
    if let (Some(check), Some(glyph)) = (status.check, status.check_glyph()) {
        let mut signal = check_style(check);
        apply_row_bg(&mut signal, selected_row, terminal_bg);
        line.push_styled(" ", signal);
        line.push_styled(glyph, signal);
    }
}

fn review_style(review: PrReview) -> Style {
    match review {
        PrReview::Closed | PrReview::Merged => SSL_COMMITTED_STYLE,
        PrReview::LandQueued => SSL_LAND_ENQUEUED_STYLE,
        PrReview::Landing => SSL_LANDING_STYLE,
        PrReview::LandFailed => SSL_LAND_FAILED_STYLE,
        PrReview::Approved => SSL_ACCEPTED_STYLE,
        PrReview::ChangesRequested => SSL_REVISION_STYLE,
        PrReview::ReviewRequired => SSL_REVIEW_STYLE,
        PrReview::Unreviewed => SSL_UNPUBLISHED_STYLE,
    }
}

fn check_style(check: PrCheck) -> Style {
    match check {
        PrCheck::Ok => SSL_SIGNAL_OKAY_STYLE,
        PrCheck::Pending => SSL_SIGNAL_IN_PROGRESS_STYLE,
        PrCheck::Failed => SSL_SIGNAL_FAILED_STYLE,
    }
}

fn row_header_graph(view: &SmartlogView, commit: &SmartlogCommit, _row: &SmartlogRow) -> String {
    // The header row for this commit holds the graph width that text
    // is aligned to.
    for row in &view.rows {
        if row.kind != SmartlogRowKind::Header {
            continue;
        }
        if let Some(index) = row.commit {
            if let Some(c) = view.commits.get(index) {
                if c.node == commit.node {
                    return row.graph.clone();
                }
            }
        }
    }
    String::new()
}

fn pad_graph(graph: &str, text_col: usize) -> String {
    let width = UnicodeWidthStr::width(graph);
    if width >= text_col {
        return graph.to_owned();
    }
    let mut s = String::from(graph);
    let pad = text_col.saturating_sub(width);
    for _ in 0..pad {
        s.push(' ');
    }
    s
}

fn short_node(node: &str) -> String {
    // `sl sl` uses shortest(node, 10). Ten hex digits is that minimum
    // and is unique in any small fixture; live repos may need more, but
    // ten matches the usual smartlog hash.
    let mut s = String::new();
    for (i, ch) in node.chars().enumerate() {
        if i >= 10 {
            break;
        }
        s.push(ch);
    }
    s
}

fn format_age(ts: TimestampsSecs, now: TimestampsSecs) -> String {
    if ts.0 <= 0 {
        return String::new();
    }
    let age = now.saturating_sub(ts);
    if age.is_negative() {
        return String::from("in the future");
    }
    if age < jiff::SignedDuration::from_mins(1) {
        return plural(age.as_secs(), "second");
    }
    if age < jiff::SignedDuration::from_hours(1) {
        return plural(age.as_mins(), "minute");
    }
    if age < jiff::SignedDuration::from_hours(48) {
        return plural(age.as_hours(), "hour");
    }
    // 14 days of 24 hours. SignedDuration has no day unit.
    if age < jiff::SignedDuration::from_hours(14 * 24) {
        return plural(age.as_hours() / 24, "day");
    }
    // Fallback calendar date in UTC, YYYY-MM-DD.
    format_utc_date(ts.0)
}

fn plural(n: i64, unit: &str) -> String {
    if n == 1 {
        return format!("1 {unit} ago");
    }
    format!("{n} {unit}s ago")
}

fn format_utc_date(ts: i64) -> String {
    // Civil date from unix days, no chrono dependency.
    let days = ts.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant civil_from_days.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn phase_style(commit: &SmartlogCommit, selected: bool, terminal_bg: TerminalBg) -> Style {
    let mut style = Style::fg(match commit.phase.as_str() {
        "public" => TerminalColor::Green,
        "secret" => TerminalColor::Magenta,
        _ => TerminalColor::Yellow,
    });
    if commit.current {
        style.bold = true;
    }
    apply_row_bg(&mut style, selected, terminal_bg);
    style
}

fn plain_row_style(selected: bool, terminal_bg: TerminalBg) -> Style {
    let mut style = Style::default();
    apply_row_bg(&mut style, selected, terminal_bg);
    style
}

fn apply_row_bg(style: &mut Style, selected: bool, terminal_bg: TerminalBg) {
    if selected {
        style.bg = Some(row_highlight(terminal_bg));
    }
}

/// Row index of the header line for `commit`.
pub(crate) fn commit_header_row(view: &SmartlogView, commit: usize) -> usize {
    for (i, row) in view.rows.iter().enumerate() {
        if row.kind != SmartlogRowKind::Header {
            continue;
        }
        if row.commit == Some(commit) {
            return i;
        }
    }
    0
}

/// Inclusive row range belonging to `commit` (header plus description).
/// The first commit extends to row `0` and the last commit extends to the
/// end of `view.rows` so reaching either end scrolls all the way to
/// `Top` / `Bot`.
pub(crate) fn commit_row_range(view: &SmartlogView, commit: usize) -> (usize, usize) {
    let header = commit_header_row(view, commit);
    let first = if commit == 0 { 0 } else { header };
    let mut last = header;
    for (i, row) in view.rows.iter().enumerate() {
        if row.commit == Some(commit) {
            last = i;
        }
    }
    if commit + 1 >= view.commits.len() {
        if let Some(end) = view.rows.len().checked_sub(1) {
            last = end;
        }
    }
    (first, last)
}

/// Inclusive row range belonging solely to `commit` (its header and
/// description rows, without the top/bottom buffer padding used by
/// [`commit_row_range`]).
fn commit_own_row_range(view: &SmartlogView, commit: usize) -> Option<(usize, usize)> {
    let mut first = None;
    let mut last = 0;
    for (i, row) in view.rows.iter().enumerate() {
        if row.commit == Some(commit) {
            if first.is_none() {
                first = Some(i);
            }
            last = i;
        }
    }
    first.map(|f| (f, last))
}

/// Topmost commit to select on `H` for the visible line range
/// `top_line..=bottom_line`.
///
/// Prefers the first commit whose own rows fit completely in the viewport,
/// falling back to the first commit overlapping the viewport and then nearest.
pub(crate) fn page_top_commit(
    view: &SmartlogView,
    top_line: usize,
    bottom_line: usize,
) -> Option<usize> {
    if view.commits.is_empty() {
        return None;
    }
    let mut first_overlap = None;
    let mut first_after = None;
    for i in 0..view.commits.len() {
        let Some((first, last)) = commit_own_row_range(view, i) else {
            continue;
        };
        if first >= top_line && last <= bottom_line {
            return Some(i);
        }
        if first_overlap.is_none() && last >= top_line && first <= bottom_line {
            first_overlap = Some(i);
        }
        if first_after.is_none() && first >= top_line {
            first_after = Some(i);
        }
    }
    first_overlap
        .or(first_after)
        .or(Some(view.commits.len() - 1))
}

/// Bottommost commit to select on `L` for the visible line range
/// `top_line..=bottom_line`.
///
/// Prefers the last commit whose own rows fit completely in the viewport,
/// falling back to the last commit overlapping the viewport and then nearest.
pub(crate) fn page_bottom_commit(
    view: &SmartlogView,
    top_line: usize,
    bottom_line: usize,
) -> Option<usize> {
    if view.commits.is_empty() {
        return None;
    }
    let mut last_overlap = None;
    let mut last_before = None;
    for i in (0..view.commits.len()).rev() {
        let Some((first, last)) = commit_own_row_range(view, i) else {
            continue;
        };
        if first >= top_line && last <= bottom_line {
            return Some(i);
        }
        if last_overlap.is_none() && last >= top_line && first <= bottom_line {
            last_overlap = Some(i);
        }
        if last_before.is_none() && last <= bottom_line {
            last_before = Some(i);
        }
    }
    last_overlap.or(last_before).or(Some(0))
}

/// Middle commit to select on `M` for the visible line range
/// `top_line..=bottom_line`.
pub(crate) fn page_middle_commit(
    view: &SmartlogView,
    top_line: usize,
    bottom_line: usize,
) -> Option<usize> {
    let top = page_top_commit(view, top_line, bottom_line)?;
    let bottom = page_bottom_commit(view, top_line, bottom_line)?;
    if top <= bottom {
        Some(top + (bottom - top) / 2)
    } else {
        Some(bottom)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::repo::digest::CommitDigest;
    use crate::repo::forge::Forge;
    use crate::repo::pr_status::status::PrCheck;
    use crate::repo::pr_status::status::PrReview;
    use crate::repo::pr_status::status::PrStatus;
    use crate::repo::sl::smartlog::SmartlogCommit;
    use crate::repo::sl::smartlog::SmartlogRow;
    use crate::repo::sl::smartlog::SmartlogRowKind;
    use crate::repo::sl::smartlog::SmartlogView;
    use crate::smartlog::SmartlogSelection;
    use crate::smartlog::commit_row_range;
    use crate::smartlog::format_age;
    use crate::smartlog::render_lines;
    use crate::term::bg::TerminalBg;
    use crate::term::width::Width;
    use crate::theme::row_highlight;
    use crate::util::time::ts_secs::TimestampsSecs;

    #[test]
    fn test_smartlog_pr_label_is_linked_hash_number() {
        let view = SmartlogView {
            commits: vec![SmartlogCommit {
                node: CommitDigest(String::from("abc")),
                parents: Vec::new(),
                phase: String::from("draft"),
                bookmarks: Vec::new(),
                desc: String::from("d"),
                github_pr: Some(2032111),
                author: String::from("t"),
                date_unix: TimestampsSecs(0),
                current: false,
            }],
            rows: vec![SmartlogRow {
                commit: Some(0),
                graph: String::from("o  "),
                kind: SmartlogRowKind::Header,
            }],
            forge: Some(Forge::Origin {
                org: String::from("spacexsi"),
                name: String::from("xai"),
            }),
        };
        let lines = render_lines(
            &view,
            None,
            &HashMap::new(),
            TimestampsSecs(0),
            TerminalBg::Dark,
            Width(80),
        );
        let text = lines[0].plain_text();
        assert_eq!(true, text.contains("#2032111"));
        assert_eq!(false, text.contains("gh#"));
        let linked = lines[0]
            .spans
            .iter()
            .find(|s| s.link.is_some())
            .expect("pr span is a link");
        assert_eq!(
            Some(String::from(
                "https://cursor.com/codebase/spacexsi/xai/pull/2032111"
            )),
            linked.link.clone()
        );
        assert_eq!("#2032111", linked.content.as_ref().as_str());
        assert_eq!(None, linked.style.fg);
        assert_eq!(true, linked.style.underline);
    }

    #[test]
    fn test_smartlog_pr_status_matches_ssl_wording() {
        let view = SmartlogView {
            commits: vec![SmartlogCommit {
                node: CommitDigest(String::from("abc")),
                parents: Vec::new(),
                phase: String::from("draft"),
                bookmarks: Vec::new(),
                desc: String::from("d"),
                github_pr: Some(12),
                author: String::from("t"),
                date_unix: TimestampsSecs(0),
                current: false,
            }],
            rows: vec![SmartlogRow {
                commit: Some(0),
                graph: String::from("o  "),
                kind: SmartlogRowKind::Header,
            }],
            forge: Some(Forge::GitHub {
                owner: String::from("o"),
                repo: String::from("r"),
            }),
        };
        let mut statuses = HashMap::new();
        statuses.insert(
            12,
            PrStatus {
                review: PrReview::Approved,
                check: Some(PrCheck::Ok),
            },
        );
        let lines = render_lines(
            &view,
            None,
            &statuses,
            TimestampsSecs(0),
            TerminalBg::Dark,
            Width(80),
        );
        let text = lines[0].plain_text();
        assert_eq!(true, text.contains("#12 Approved \u{2713}"));

        statuses.insert(
            12,
            PrStatus {
                review: PrReview::Landing,
                check: Some(PrCheck::Ok),
            },
        );
        let landing_lines = render_lines(
            &view,
            None,
            &statuses,
            TimestampsSecs(0),
            TerminalBg::Dark,
            Width(80),
        );
        assert_eq!(
            true,
            landing_lines[0]
                .plain_text()
                .contains("#12 Landing \u{2713}")
        );
    }

    #[test]
    fn test_smartlog_selected_rows_fill_width() {
        let view = SmartlogView {
            commits: vec![SmartlogCommit {
                node: CommitDigest(String::from("abc")),
                parents: Vec::new(),
                phase: String::from("draft"),
                bookmarks: Vec::new(),
                desc: String::from("d"),
                github_pr: None,
                author: String::from("t"),
                date_unix: TimestampsSecs(0),
                current: true,
            }],
            rows: vec![
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("@  "),
                    kind: SmartlogRowKind::Header,
                },
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("│  "),
                    kind: SmartlogRowKind::Desc,
                },
            ],
            forge: None,
        };
        let width = Width(40);
        let sel = SmartlogSelection {
            digest: CommitDigest(String::from("abc")),
            index: 0,
        };
        let lines = render_lines(
            &view,
            Some(&sel),
            &HashMap::new(),
            TimestampsSecs(0),
            TerminalBg::Dark,
            width,
        );
        assert_eq!(2, lines.len());
        assert_eq!(width, lines[0].width());
        assert_eq!(width, lines[1].width());
        assert!(
            lines[0]
                .spans
                .iter()
                .all(|s| s.style.bg == Some(row_highlight(TerminalBg::Dark)))
        );
        assert!(
            lines[1]
                .spans
                .iter()
                .all(|s| s.style.bg == Some(row_highlight(TerminalBg::Dark)))
        );
        let unselected = render_lines(
            &view,
            None,
            &HashMap::new(),
            TimestampsSecs(0),
            TerminalBg::Dark,
            width,
        );
        assert_eq!(true, unselected[0].width().0 < width.0);
        assert_eq!(true, unselected[1].width().0 < width.0);
        assert!(unselected[0].spans.iter().all(|s| s.style.bg.is_none()));
        assert!(unselected[1].spans.iter().all(|s| s.style.bg.is_none()));
    }

    #[test]
    fn test_format_age_uses_signed_duration_units() {
        assert_eq!(
            "in the future",
            format_age(TimestampsSecs(100), TimestampsSecs(50))
        );
        assert_eq!(
            "5 seconds ago",
            format_age(TimestampsSecs(100), TimestampsSecs(105))
        );
        assert_eq!(
            "2 minutes ago",
            format_age(TimestampsSecs(100), TimestampsSecs(100 + 120))
        );
        assert_eq!(
            "3 hours ago",
            format_age(TimestampsSecs(100), TimestampsSecs(100 + 3 * 3600))
        );
        assert_eq!(
            "2 days ago",
            format_age(TimestampsSecs(100), TimestampsSecs(100 + 2 * 86400))
        );
        assert_eq!("", format_age(TimestampsSecs(0), TimestampsSecs(100)));
    }

    #[test]
    fn test_smartlog_selection_matches_digest_then_index() {
        let mut view = SmartlogView {
            commits: vec![
                SmartlogCommit {
                    node: CommitDigest(String::from("new")),
                    parents: Vec::new(),
                    phase: String::from("draft"),
                    bookmarks: Vec::new(),
                    desc: String::from("n"),
                    github_pr: None,
                    author: String::from("t"),
                    date_unix: TimestampsSecs(0),
                    current: true,
                },
                SmartlogCommit {
                    node: CommitDigest(String::from("old")),
                    parents: Vec::new(),
                    phase: String::from("draft"),
                    bookmarks: Vec::new(),
                    desc: String::from("o"),
                    github_pr: None,
                    author: String::from("t"),
                    date_unix: TimestampsSecs(0),
                    current: false,
                },
            ],
            rows: Vec::new(),
            forge: None,
        };
        // Selected "old" at index 0 before "new" landed on top.
        let sel = SmartlogSelection {
            digest: CommitDigest(String::from("old")),
            index: 0,
        };
        assert_eq!(Some(1), sel.resolve(&view));
        // Digest gone: fall back to the stored index.
        let gone = SmartlogSelection {
            digest: CommitDigest(String::from("missing")),
            index: 1,
        };
        assert_eq!(Some(1), gone.resolve(&view));
        view.commits.clear();
        assert_eq!(None, gone.resolve(&view));
    }

    #[test]
    fn test_commit_row_range_includes_desc_and_trailing_edges() {
        let make_commit = |node: &str| SmartlogCommit {
            node: CommitDigest(String::from(node)),
            parents: Vec::new(),
            phase: String::from("draft"),
            bookmarks: Vec::new(),
            desc: String::from("d"),
            github_pr: None,
            author: String::from("t"),
            date_unix: TimestampsSecs(0),
            current: false,
        };
        let view = SmartlogView {
            commits: vec![make_commit("a"), make_commit("b"), make_commit("c")],
            rows: vec![
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("o  "),
                    kind: SmartlogRowKind::Header,
                },
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("|  "),
                    kind: SmartlogRowKind::Desc,
                },
                SmartlogRow {
                    commit: None,
                    graph: String::from("|"),
                    kind: SmartlogRowKind::Edge,
                },
                SmartlogRow {
                    commit: Some(1),
                    graph: String::from("o  "),
                    kind: SmartlogRowKind::Header,
                },
                SmartlogRow {
                    commit: Some(1),
                    graph: String::from("|  "),
                    kind: SmartlogRowKind::Desc,
                },
                SmartlogRow {
                    commit: Some(2),
                    graph: String::from("o  "),
                    kind: SmartlogRowKind::Header,
                },
                SmartlogRow {
                    commit: Some(2),
                    graph: String::from("~  "),
                    kind: SmartlogRowKind::Desc,
                },
                SmartlogRow {
                    commit: None,
                    graph: String::from("~"),
                    kind: SmartlogRowKind::Edge,
                },
            ],
            forge: None,
        };
        assert_eq!((0, 1), commit_row_range(&view, 0));
        assert_eq!((3, 4), commit_row_range(&view, 1));
        assert_eq!((5, 7), commit_row_range(&view, 2));

        // Full viewport (0..=7): H selects 0, M selects 1, L selects 2.
        assert_eq!(Some(0), super::page_top_commit(&view, 0, 7));
        assert_eq!(Some(1), super::page_middle_commit(&view, 0, 7));
        assert_eq!(Some(2), super::page_bottom_commit(&view, 0, 7));

        // Top clipped through commit 0's desc (1..=7): H skips clipped commit 0 to 1.
        assert_eq!(Some(1), super::page_top_commit(&view, 1, 7));
        assert_eq!(Some(1), super::page_middle_commit(&view, 1, 7));
        assert_eq!(Some(2), super::page_bottom_commit(&view, 1, 7));

        // Bottom clipped at commit 2's header (0..=5): L skips clipped commit 2 to 1.
        assert_eq!(Some(0), super::page_top_commit(&view, 0, 5));
        assert_eq!(Some(0), super::page_middle_commit(&view, 0, 5));
        assert_eq!(Some(1), super::page_bottom_commit(&view, 0, 5));

        // Tiny 1-row viewport on commit 0's desc (1..=1): falls back to overlapping commit 0.
        assert_eq!(Some(0), super::page_top_commit(&view, 1, 1));
        assert_eq!(Some(0), super::page_middle_commit(&view, 1, 1));
        assert_eq!(Some(0), super::page_bottom_commit(&view, 1, 1));

        // Tiny 1-row viewport on edge row (2..=2): falls back to nearest commit.
        assert_eq!(Some(1), super::page_top_commit(&view, 2, 2));
        assert_eq!(Some(0), super::page_middle_commit(&view, 2, 2));
        assert_eq!(Some(0), super::page_bottom_commit(&view, 2, 2));
    }
}
