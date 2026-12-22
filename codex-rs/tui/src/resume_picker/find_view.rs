//! Search field, message excerpts and a responsive preview for /find.
//! Keep the geometry shared with selection and paging, including on resize.

use super::*;
use crate::style::accent_style;
use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::widgets::Block;
use ratatui::widgets::BorderType;

const SPLIT_WIDTH: u16 = 92;

pub(super) struct Areas {
    input: Rect,
    filters: Rect,
    body: Rect,
    pub(super) results: Rect,
    pub(super) preview: Rect,
    footer: Rect,
}

impl Areas {
    pub(super) fn new(area: Rect, expanded: bool) -> Self {
        let inset = u16::from(area.width >= 30);
        let area = Rect::new(
            area.x + inset,
            area.y,
            area.width.saturating_sub(2 * inset),
            area.height,
        );
        let field_height = if area.height >= 9 {
            3
        } else {
            area.height.min(1)
        };
        let footer_height = u16::from(area.height >= 4);
        let filter_height = u16::from(area.height >= 6);
        let gap = u16::from(area.height >= 13);
        let input = Rect::new(area.x, area.y, area.width, field_height);
        let filters = Rect::new(area.x, input.bottom(), area.width, filter_height);
        let footer = Rect::new(
            area.x,
            area.bottom() - footer_height,
            area.width,
            footer_height,
        );
        let body = Rect::new(
            area.x,
            filters.bottom() + gap,
            area.width,
            footer.y.saturating_sub(filters.bottom() + gap),
        );
        let mut results = body;
        let mut preview = Rect::default();
        if expanded {
            preview = body;
        } else if area.width >= SPLIT_WIDTH && body.height >= 7 {
            results.width = (area.width.saturating_mul(2) / 5).clamp(38, 65);
            preview = Rect::new(
                results.right() + 4,
                body.y,
                body.width - results.width - 4,
                body.height,
            );
        }
        Self {
            input,
            filters,
            body,
            results,
            preview,
            footer,
        }
    }

    fn stride(&self) -> u16 {
        match self.results.height {
            0 | 1 => 1,
            2..=7 => 2,
            _ => 3,
        }
    }

    pub(super) fn capacity(&self) -> usize {
        // The last result doesn't need a trailing blank line.
        usize::from(
            self.results
                .height
                .saturating_add(u16::from(self.stride() == 3))
                / self.stride(),
        )
        .max(1)
    }
}

pub(super) fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &PickerState,
    expanded: bool,
) -> Option<Position> {
    if area.is_empty() {
        return None;
    }
    Clear.render(area, buf);
    let layout = Areas::new(area, expanded);
    let cursor = render_input(buf, layout.input, state);
    render_filters(buf, layout.filters, state);
    render_footer(buf, layout.footer, state, expanded);
    if let Some(row) = state.filtered_rows.get(state.selected) {
        if !expanded {
            render_results(buf, &layout, state);
            if !layout.preview.is_empty() {
                for y in layout.body.y..layout.body.bottom() {
                    buf.set_string(layout.results.right() + 1, y, "│", secondary_text_style());
                }
            }
        }
        if !layout.preview.is_empty() {
            render_preview(buf, layout.preview, row, state);
        }
    } else {
        render_empty(buf, layout.body, state);
    }
    cursor
}

fn render_input(buf: &mut Buffer, area: Rect, state: &PickerState) -> Option<Position> {
    let mut field = area;
    if area.height == 3 && area.width >= 10 {
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(accent_style())
            .title(" Find in local chats ".bold());
        if !state.filtered_rows.is_empty() {
            let more = if state.pagination.next_cursor.is_some() || state.pagination.is_loading() {
                "+"
            } else {
                ""
            };
            let label = format!(
                " {} / {}{more} ",
                state.selected + 1,
                state.filtered_rows.len()
            );
            if area.width as usize >= 27 + label.width() {
                block = block.title(Line::from(label).right_aligned());
            }
        }
        field = block.inner(area);
        block.render(area, buf);
    }
    if field.is_empty() {
        return None;
    }
    let prompt = if field.width >= 8 { " › " } else { "" };
    let x = field.x + prompt.width() as u16;
    buf.set_string(field.x, field.y, prompt, accent_style());
    // Keep the user's insertion point in view on long queries, even across wide glyphs.
    let budget = usize::from(field.right().saturating_sub(x.saturating_add(1)));
    let query = &state.query;
    let visible = if query.width() > budget {
        let mut room = budget.saturating_sub(1);
        let mut start = query.len();
        for (i, g) in query.grapheme_indices(true).rev() {
            let Some(left) = room.checked_sub(g.width()) else {
                break;
            };
            room = left;
            start = i;
        }
        format!("…{}", &query[start..])
    } else {
        query.clone()
    };
    if query.is_empty() {
        buf.set_stringn(
            x,
            field.y,
            "Search messages and replies…",
            budget,
            secondary_text_style(),
        );
    } else {
        buf.set_stringn(x, field.y, &visible, budget, Style::default().bold());
    }
    Some(Position::new(
        x + visible.width().min(budget) as u16,
        field.y,
    ))
}

fn render_filters(buf: &mut Buffer, area: Rect, state: &PickerState) {
    if area.is_empty() {
        return;
    }
    let controls = [
        (
            ToolbarControl::Filter,
            match state.filter_mode {
                SessionFilterMode::All => "All folders",
                SessionFilterMode::Repo => "Repository",
                SessionFilterMode::Cwd => "This folder",
            },
        ),
        (
            ToolbarControl::Status,
            if state.status == SessionStatus::Active {
                "Active"
            } else {
                "Archived"
            },
        ),
        (
            ToolbarControl::Sort,
            if state.sort_key == ThreadSortKey::CreatedAt {
                "Created"
            } else {
                "Updated"
            },
        ),
    ];
    let mut line = Line::default();
    for (control, label) in controls {
        if control == state.toolbar_focus {
            line.push_span(format!(" ‹ {label} › ").set_style(accent_style()));
        } else if area.width >= 40 {
            line.push_span(format!("  {label}  ").set_style(secondary_text_style()));
        }
    }
    let help = "shift+tab focus   ←/→ change ";
    if line.width() + 2 + help.width() <= area.width as usize {
        Line::from(help.set_style(secondary_text_style()))
            .right_aligned()
            .render(area, buf);
    }
    line.render(area, buf);
}

fn render_footer(buf: &mut Buffer, area: Rect, state: &PickerState, expanded: bool) {
    if area.is_empty() {
        return;
    }
    if let Some(error) = &state.inline_error {
        Line::from(error.as_str().red()).render(area, buf);
        return;
    }
    let mut hints = Vec::new();
    let mut add = |key: String, label: &str, priority: u8| {
        hints.push(PickerFooterHint {
            key,
            wide_label: label.into(),
            compact_label: label.into(),
            priority,
        });
    };
    let keys = |action| {
        state
            .keymap
            .list
            .primary_hint(action)
            .map(|hint| hint.display_label())
    };
    if !state.filtered_rows.is_empty() {
        if let (Some(up), Some(down)) = (keys(ListAction::MoveUp), keys(ListAction::MoveDown)) {
            add(format!("{up}/{down}"), "select", 4);
        }
        add(
            "tab".into(),
            if expanded { "results" } else { "preview" },
            1,
        );
        add(
            crate::key_hint::ctrl(KeyCode::Char('t')).display_label(),
            "find in chat",
            2,
        );
        if let Some(accept) = keys(ListAction::Accept) {
            add(
                accept,
                if state.status == SessionStatus::Archived {
                    "restore"
                } else {
                    "resume"
                },
                0,
            );
        }
        if state.archive_shortcut_available() {
            add(
                crate::key_hint::ctrl(KeyCode::Char('a')).display_label(),
                "archive",
                6,
            );
        }
    }
    if area.width < 70 {
        add("shift+tab".into(), "filters", 5);
    }
    if let Some(cancel) = keys(ListAction::Cancel) {
        add(cancel, "back", 3);
    }
    hint_line_for_row(&hints, area.width).render(area, buf);
}

fn render_empty(buf: &mut Buffer, area: Rect, state: &PickerState) {
    if area.is_empty() {
        return;
    }
    let y = area.y + area.height.saturating_sub(2) / 3;
    let first = Rect::new(area.x, y, area.width, 1);
    let (message, tip) = if state.inline_error.is_some() {
        ("Search unavailable", "")
    } else if state.query.trim().is_empty() {
        (
            "Search your local chats",
            "Try a phrase from a message or a Codex reply.",
        )
    } else if state.pagination.is_loading() || state.search_state.is_active() {
        ("Searching…", "")
    } else {
        (
            "No results for your search",
            "Try fewer words or change the filters.",
        )
    };
    Line::from(message.bold()).centered().render(first, buf);
    if y + 1 < area.bottom() {
        Line::from(tip.set_style(secondary_text_style()))
            .centered()
            .render(Rect::new(area.x, y + 1, area.width, 1), buf);
    }
}

fn render_results(buf: &mut Buffer, layout: &Areas, state: &PickerState) {
    let area = layout.results;
    if area.is_empty() {
        return;
    }
    let rows = state
        .filtered_rows
        .iter()
        .enumerate()
        .skip(state.scroll_top)
        .take(layout.capacity());
    for (index, row) in rows {
        let selected = index == state.selected;
        let y = area.y + (index - state.scroll_top) as u16 * layout.stride();
        let mut snippet = snippet_line(&row.preview, &state.query, area.width);
        if selected {
            if let Some(prefix) = snippet.spans.first_mut() {
                *prefix = "▌ ".bold();
            }
            snippet = apply_line_background(snippet, selected_session_style(), area.width);
        }
        snippet.render(Rect::new(area.x, y, area.width, 1), buf);
        if y + 1 >= area.bottom() {
            break;
        }
        let time = if state.sort_key == ThreadSortKey::CreatedAt {
            row.created_at
        } else {
            row.updated_at.or(row.created_at)
        };
        let time =
            format_relative_time(state.relative_time_reference.unwrap_or_else(Utc::now), time);
        let mut meta = Line::from(if selected { "▌ " } else { "  " });
        let room = usize::from(area.width).saturating_sub(time.width() + 4);
        meta.spans.extend(
            truncate_line_with_ellipsis_if_overflow(
                Line::from(row.display_preview().to_owned()),
                room,
            )
            .spans,
        );
        meta.push_span(
            " ".repeat(usize::from(area.width).saturating_sub(meta.width() + time.width() + 1)),
        );
        meta.push_span(time);
        let meta = if selected {
            apply_line_background(meta, selected_session_style(), area.width)
        } else {
            meta.set_style(secondary_text_style())
        };
        meta.render(Rect::new(area.x, y + 1, area.width, 1), buf);
    }
}

fn render_preview(buf: &mut Buffer, area: Rect, row: &Row, state: &PickerState) {
    let width = usize::from(area.width);
    let mut lines = Vec::new();
    if area.height >= 4 {
        lines.push(truncate_line_with_ellipsis_if_overflow(
            Line::from(row.display_preview().to_owned().bold()),
            width,
        ));
        if let Some(cwd) = &row.cwd {
            lines.push(Line::from(
                format_directory_display(cwd, Some(width)).set_style(secondary_text_style()),
            ));
        }
        lines.push(Line::default());
    }
    let query = state.query.trim();
    let recent = row.thread_id.and_then(|id| {
        state
            .transcript_previews
            .get(&(row.backend_id.unwrap_or(state.backend_id), id))
    });
    let messages = match recent {
        Some(TranscriptPreviewState::Loaded(messages)) => messages.as_slice(),
        _ => &[],
    };
    // A bounded tail is not necessarily the match. Always keep the actual
    // search hit on screen and label any unrelated tail as recent messages.
    let available = usize::from(area.height).saturating_sub(lines.len());
    let hit = messages
        .iter()
        .rposition(|message| message.text.trim() == row.preview);
    let in_context = hit.filter(|_| available >= 7 && row.preview.width() <= width);
    if in_context.is_none() {
        if available >= 3 {
            lines.push(Line::from("Matched text".set_style(accent_style())));
        }
        let snippet = highlighted(&row.preview, query);
        let wrapped = adaptive_wrap_lines([snippet], RtOptions::new(width));
        let room = usize::from(area.height).saturating_sub(lines.len());
        if wrapped.len() > room {
            lines.push(snippet_line(&row.preview, query, area.width));
        } else {
            lines.extend(wrapped);
        }
        if !messages.is_empty() && hit.is_none() {
            lines.push(Line::default());
            lines.push(Line::from(
                "Recent messages".set_style(secondary_text_style()),
            ));
        }
    }
    if in_context.is_some() || hit.is_none() {
        let room = usize::from(area.height).saturating_sub(lines.len());
        // Each preceding message consumes at most four rows. Reserve room for
        // the matched message even when all of its neighbours wrap.
        let start = in_context
            .unwrap_or(messages.len().saturating_sub(1))
            .saturating_sub(room.saturating_sub(3) / 4);
        for message in &messages[start..] {
            let speaker = match message.speaker {
                TranscriptPreviewSpeaker::User => "You",
                TranscriptPreviewSpeaker::Assistant => "Codex",
            };
            if lines.len() + 1 >= usize::from(area.height) {
                break;
            }
            lines.push(Line::from(speaker.set_style(accent_style())));
            // Keep preview work bounded for very long pasted lines.
            let text = truncate_text(&message.text, width.saturating_mul(2));
            let body = highlighted(&text, query);
            let wrapped = adaptive_wrap_lines([body], RtOptions::new(width));
            lines.extend(wrapped.into_iter().take(2));
            lines.push(Line::default());
        }
    }
    if matches!(recent, Some(TranscriptPreviewState::Failed)) {
        lines.push(Line::from(
            "Recent messages unavailable".set_style(secondary_text_style()),
        ));
    }
    for (offset, line) in lines.into_iter().take(area.height as usize).enumerate() {
        line.render(
            Rect::new(area.x, area.y + offset as u16, area.width, 1),
            buf,
        );
    }
}

fn highlighted(text: &str, query: &str) -> Line<'static> {
    let mut line = Line::default();
    let mut start = 0;
    for range in crate::bottom_pane::ChatComposer::case_insensitive_match_ranges(text, query, 0) {
        if range.start < start {
            continue;
        }
        line.push_span(text[start..range.start].to_owned());
        line.push_span(
            text[range.clone()]
                .to_owned()
                .set_style(accent_style().underlined()),
        );
        start = range.end;
    }
    line.push_span(text[start..].to_owned());
    line
}
