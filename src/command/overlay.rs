use std::cmp;

use crate::command::spec::CommandSpec;
use crate::command::spec::FlagHelp;
use crate::render::frame::FrameRow;
use crate::terminal::bg::TerminalBg;
use crate::terminal::span::Span;
use crate::terminal::style::Style;
use crate::terminal::terminal_str::str::TerminalStr;
use crate::terminal::terminal_str::string::TerminalString;
use crate::terminal::width::Width;
use crate::theme::diff_file_header_style;
use crate::theme::diff_note_style;
use crate::theme::row_highlight;

pub(crate) fn completion_list_rows(
    matches: &[CommandSpec],
    selected: Option<usize>,
    terminal_bg: TerminalBg,
    width: Width,
    max_rows: usize,
) -> Vec<FrameRow> {
    let show_separator = max_rows > 1;
    let item_budget = if show_separator {
        max_rows - 1
    } else {
        max_rows
    };
    let (start, end) = window_around_selection(matches.len(), selected, item_budget);
    let visible = &matches[start..end];
    let max_name = visible
        .iter()
        .map(|spec| Width::of_str(spec.name).0)
        .max()
        .unwrap_or(0);

    let mut rows = Vec::new();
    if show_separator {
        rows.push(separator_row(width));
    }
    for (offset, spec) in visible.iter().enumerate() {
        let is_selected = selected == Some(start + offset);
        rows.push(completion_item_row(
            *spec,
            max_name,
            is_selected,
            terminal_bg,
            width,
        ));
    }
    rows
}

pub(crate) fn command_help_rows(
    spec: CommandSpec,
    terminal_bg: TerminalBg,
    width: Width,
    max_rows: usize,
) -> Vec<FrameRow> {
    let show_separator = max_rows > 1;
    let item_budget = if show_separator {
        max_rows - 1
    } else {
        max_rows
    };
    let max_flag = spec
        .flags
        .iter()
        .map(|f| Width::of_str(f.flag).0)
        .max()
        .unwrap_or(0);

    let mut rows = Vec::new();
    if show_separator {
        rows.push(separator_row(width));
    }
    if item_budget == 0 {
        return rows;
    }
    rows.push(completion_item_row(
        spec,
        Width::of_str(spec.name).0,
        false,
        terminal_bg,
        width,
    ));
    for flag in spec.flags.iter().take(item_budget - 1) {
        rows.push(flag_help_row(*flag, max_flag, width));
    }
    rows
}

fn window_around_selection(total: usize, selected: Option<usize>, budget: usize) -> (usize, usize) {
    if total <= budget {
        return (0, total);
    }
    let Some(sel) = selected else {
        return (0, budget);
    };
    let start = if sel < budget {
        0
    } else {
        cmp::min(sel + 1 - budget, total - budget)
    };
    (start, start + budget)
}

fn separator_row(width: Width) -> FrameRow {
    let cols = usize::try_from(width.0).unwrap_or(0);
    let mut spans = Vec::new();
    spans.push(Span {
        style: diff_note_style(),
        content: TerminalString::from_str_and_width(&"-".repeat(cols), width),
        link: None,
    });
    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: false,
    }
}

fn completion_item_row(
    spec: CommandSpec,
    max_name: u32,
    selected: bool,
    terminal_bg: TerminalBg,
    width: Width,
) -> FrameRow {
    let mut prefix_style = Style::default();
    let mut name_style = diff_file_header_style();
    let mut desc_style = diff_note_style();
    if selected {
        let bg = Some(row_highlight(terminal_bg));
        prefix_style.bg = bg;
        name_style.bg = bg;
        desc_style.bg = bg;
    }

    let mut spans = Vec::new();
    let mut used = Width(0);
    push_clipped(
        &mut spans,
        &mut used,
        width,
        if selected { "> " } else { "  " },
        prefix_style,
    );
    push_clipped(&mut spans, &mut used, width, spec.name, name_style);
    let name_pad = max_name.saturating_sub(Width::of_str(spec.name).0);
    if name_pad > 0 {
        let spaces = " ".repeat(usize::try_from(name_pad).unwrap_or(0));
        push_clipped(&mut spans, &mut used, width, &spaces, prefix_style);
    }
    push_clipped(&mut spans, &mut used, width, "  ", prefix_style);
    push_clipped(&mut spans, &mut used, width, spec.description, desc_style);

    if selected && used.0 < width.0 {
        let pad = usize::try_from(width.0 - used.0).unwrap_or(0);
        push_clipped(&mut spans, &mut used, width, &" ".repeat(pad), prefix_style);
    }

    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: selected,
    }
}

fn flag_help_row(flag: FlagHelp, max_flag: u32, width: Width) -> FrameRow {
    let prefix_style = Style::default();
    let flag_style = diff_file_header_style();
    let desc_style = diff_note_style();

    let mut spans = Vec::new();
    let mut used = Width(0);
    push_clipped(&mut spans, &mut used, width, "    ", prefix_style);
    push_clipped(&mut spans, &mut used, width, flag.flag, flag_style);
    let pad = max_flag.saturating_sub(Width::of_str(flag.flag).0);
    if pad > 0 {
        let spaces = " ".repeat(usize::try_from(pad).unwrap_or(0));
        push_clipped(&mut spans, &mut used, width, &spaces, prefix_style);
    }
    push_clipped(&mut spans, &mut used, width, "  ", prefix_style);
    push_clipped(&mut spans, &mut used, width, flag.description, desc_style);

    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: false,
    }
}

fn push_clipped(spans: &mut Vec<Span>, used: &mut Width, limit: Width, text: &str, style: Style) {
    if used.0 >= limit.0 || text.is_empty() {
        return;
    }
    let remain = limit.0 - used.0;
    let mut out = String::new();
    let mut taken = 0u32;
    for c in text.chars() {
        let w = Width::of_char(c).0;
        if taken + w > remain {
            break;
        }
        out.push(c);
        taken += w;
    }
    if out.is_empty() {
        return;
    }
    let out_width = Width(taken);
    *used += out_width;
    match spans.last_mut() {
        Some(last) if last.style == style && last.link.is_none() => {
            last.content
                .push_str(TerminalStr::unchecked_new(&out, out_width));
        }
        _ => {
            spans.push(Span {
                style,
                content: TerminalString::from_str_and_width(&out, out_width),
                link: None,
            });
        }
    }
}
