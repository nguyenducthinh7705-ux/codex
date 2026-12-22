//! Local full-text search for /find. Search has its own layout and uses the
//! session picker's bounded transcript reader and session selection logic.

use super::*;
use crate::line_truncation::truncate_line_with_ellipsis_if_overflow;
use codex_app_server_protocol::ThreadSearchCancelParams;
use codex_app_server_protocol::ThreadSearchParams;
use codex_app_server_protocol::ThreadSearchResponse;
use codex_app_server_protocol::ThreadSearchSortKey;
use std::time::Duration;
use tokio::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

const DEBOUNCE: Duration = Duration::from_millis(250);
const PREVIEW_DELAY: Duration = Duration::from_millis(120);

#[path = "find_view.rs"]
mod view;

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;

pub(super) struct ContentSearch {
    handle: AppServerRequestHandle,
    output: mpsc::UnboundedSender<BackgroundEvent>,
    // Dropping the sender cancels the debounce or the running server search.
    pending: Option<oneshot::Sender<()>>,
    expanded: bool,
    preview_due: Option<(ThreadId, Instant)>,
}

impl ContentSearch {
    pub(super) fn new(
        handle: AppServerRequestHandle,
        output: mpsc::UnboundedSender<BackgroundEvent>,
    ) -> Self {
        Self {
            handle,
            output,
            pending: None,
            expanded: false,
            preview_due: None,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }

    pub(super) fn reset_preview(&mut self) {
        self.expanded = false;
        self.preview_due = None;
    }

    pub(super) fn render(&self, frame: &mut crate::custom_terminal::Frame, state: &PickerState) {
        let area = frame.area();
        let cursor = view::render(frame.buffer_mut(), area, state, self.expanded);
        if state.is_transcript_loading() {
            render_transcript_loading_overlay(frame, area);
        } else if let Some(cursor) = cursor {
            frame.set_cursor_position(cursor);
        }
    }

    pub(super) fn load(&mut self, request: PageLoadRequest, query: &str) {
        let cursor = match request.cursor {
            Some(PageCursor::AppServer(cursor)) => Some(cursor),
            None => None,
            _ => unreachable!("content search only uses thread/search cursors"),
        };
        let params = ThreadSearchParams {
            search_term: query.to_owned(),
            current_account_only: true,
            include_attached_threads: false,
            source_kinds: Some(crate::resume_source_kinds(
                /*include_non_interactive*/ true,
            )),
            archived: Some(request.status == SessionStatus::Archived),
            cursor,
            limit: Some(PAGE_SIZE as u32),
            sort_key: Some(match request.sort_key {
                ThreadSortKey::CreatedAt => ThreadSearchSortKey::CreatedAt,
                _ => ThreadSearchSortKey::UpdatedAt,
            }),
            sort_direction: None,
        };
        let (cancel, mut cancelled) = oneshot::channel();
        self.pending = Some(cancel);
        let handle = self.handle.clone();
        let output = self.output.clone();
        tokio::spawn(async move {
            if params.cursor.is_none() {
                tokio::select! {
                    biased;
                    _ = &mut cancelled => return,
                    _ = tokio::time::sleep(DEBOUNCE) => {}
                }
            }
            let request_id = RequestId::String(format!("find-{}", Uuid::new_v4()));
            let search =
                handle.request_typed::<ThreadSearchResponse>(ClientRequest::ThreadSearch {
                    request_id: request_id.clone(),
                    params,
                });
            let result = tokio::select! {
                result = search => result,
                _ = cancelled => {
                    // Cancellation is scoped to this connection and request, even
                    // when a newer search is already running in the same picker.
                    let _ = handle.request(ClientRequest::ThreadSearchCancel {
                        request_id: RequestId::String(format!("cancel-{}", Uuid::new_v4())),
                        params: ThreadSearchCancelParams { request_id },
                    }).await;
                    return;
                }
            };
            let _ = output.send(BackgroundEvent::Page {
                request_token: request.request_token,
                search_token: request.search_token,
                mode: PageLoadMode::StoreDefault,
                page: result.map(search_page).map_err(std::io::Error::other),
            });
        });
    }
}

impl PickerState {
    pub(super) fn toggle_find_preview(&mut self) {
        if let Some(search) = &mut self.find
            && !self.filtered_rows.is_empty()
        {
            search.expanded = !search.expanded;
            self.request_frame();
        }
    }

    /// Wait for keyboard navigation to settle before loading a local preview.
    /// The result's matched excerpt is available immediately, even on older chats.
    pub(super) fn prepare_find_viewport(&mut self, area: Rect) -> (usize, u16) {
        let search = self.find.as_mut().expect("content search");
        let layout = view::Areas::new(area, search.expanded);
        let size = (layout.capacity(), layout.results.width);
        let Some(row) = self.filtered_rows.get(self.selected) else {
            search.reset_preview();
            return size;
        };
        let Some(thread_id) = row.thread_id else {
            return size;
        };
        let backend_id = row.backend_id.unwrap_or(self.backend_id);
        if layout.preview.is_empty()
            || self
                .transcript_previews
                .contains_key(&(backend_id, thread_id))
        {
            search.preview_due = None;
            return size;
        }
        let now = Instant::now();
        if !search.expanded {
            let deadline = match search.preview_due {
                Some((id, deadline)) if id == thread_id => deadline,
                _ => now + PREVIEW_DELAY,
            };
            if deadline > now {
                search.preview_due = Some((thread_id, deadline));
                self.requester.schedule_frame_in(deadline - now);
                return size;
            }
        }
        search.preview_due = None;
        // A long scroll through large replies should not retain every preview.
        self.transcript_previews.clear();
        self.load_preview(backend_id, thread_id);
        size
    }
}

fn search_page(response: ThreadSearchResponse) -> PickerPage {
    let num_scanned_files = response.data.len();
    let mut history_modes = HashMap::new();
    let rows = response
        .data
        .into_iter()
        .filter_map(|result| {
            let mode = result.thread.history_mode;
            let mut row = row_from_app_server_thread(result.thread)?;
            history_modes.insert(row.thread_id?, mode);
            // Retain the first message as the fallback title of unnamed chats.
            let title = row.thread_name.unwrap_or(row.preview);
            row.preview = normalize_pasted_search_query(&result.snippet).unwrap_or_default();
            row.preview.retain(|ch| !ch.is_control());
            row.thread_name = Some(title);
            Some(row)
        })
        .collect();
    PickerPage {
        rows,
        read_states: HashMap::new(),
        history_modes,
        next_cursor: response.next_cursor.map(PageCursor::AppServer),
        num_scanned_files,
        reached_scan_cap: false,
    }
}

/// Keep the match visible even when the surrounding excerpt exceeds the terminal width.
pub(super) fn snippet_line(text: &str, query: &str, width: u16) -> Line<'static> {
    let mut spans = vec![Span::raw("  ")];
    if let Some(hit) = crate::bottom_pane::ChatComposer::case_insensitive_match_ranges(
        text,
        query.trim(),
        /*prefix_len*/ 0,
    )
    .into_iter()
    .next()
    {
        let mut before = &text[..hit.start];
        let available = usize::from(width).saturating_sub(3 + text[hit.clone()].width());
        if before.width() > available {
            let mut budget = available / 2;
            before = before
                .grapheme_indices(true)
                .rev()
                .take_while(|(_, g)| {
                    let Some(left) = budget.checked_sub(g.width()) else {
                        return false;
                    };
                    budget = left;
                    true
                })
                .last()
                .map_or("", |(start, _)| &before[start..]);
            spans.push("…".into());
        }
        spans.push(before.to_owned().set_style(secondary_text_style()));
        spans.push(text[hit.clone()].to_owned().bold().underlined());
        spans.push(text[hit.end..].to_owned().set_style(secondary_text_style()));
    } else {
        spans.push(text.to_owned().set_style(secondary_text_style()));
    }
    truncate_line_with_ellipsis_if_overflow(Line::from(spans), width.into())
}
