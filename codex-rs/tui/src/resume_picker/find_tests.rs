use super::*;
use codex_app_server_client::AppServerClient;
use codex_app_server_client::CloudClient;
use codex_app_server_client::CloudCommand;
use codex_app_server_client::CloudOperation;
use pretty_assertions::assert_eq;
use ratatui::buffer::Buffer;
use serde_json::json;

fn screen(state: &PickerState, width: u16, height: u16) -> String {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let cursor = view::render(
        &mut buffer,
        area,
        state,
        state.find.as_ref().unwrap().expanded,
    );
    if let Some(cursor) = cursor {
        assert!(area.contains(cursor));
    }
    buffer
        .content()
        .chunks(usize::from(width).max(1))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn picker() -> (
    PickerState,
    mpsc::Receiver<CloudCommand>,
    mpsc::UnboundedReceiver<BackgroundEvent>,
) {
    // Use an in-memory request channel, with no connection or saved user history.
    let (client, requests, _events) = CloudClient::channel(8);
    let (output, events) = mpsc::unbounded_channel();
    let mut state = PickerState::new(
        BackendId::new(),
        FrameRequester::test_dummy(),
        Arc::new(|request| assert!(matches!(request, PickerLoadRequest::Preview { .. }))),
        ProviderFilter::All,
        /*show_all*/ true,
        /*filter_cwd*/ None,
        SessionPickerAction::Resume,
    );
    state.launch_context = SessionPickerLaunchContext::ExistingSession {
        current_thread_id: None,
    };
    state.find = Some(ContentSearch::new(
        AppServerClient::Cloud(client).request_handle(),
        output,
    ));
    (state, requests, events)
}

async fn next_request(requests: &mut mpsc::Receiver<CloudCommand>) -> CloudCommand {
    tokio::time::timeout(Duration::from_secs(3), requests.recv())
        .await
        .expect("request timed out")
        .expect("request channel closed")
}

async fn receive_page(
    state: &mut PickerState,
    events: &mut mpsc::UnboundedReceiver<BackgroundEvent>,
) {
    let event = tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("page timed out")
        .expect("event channel closed");
    state.handle_background_event(event).await.unwrap();
}

fn response(id: ThreadId) -> serde_json::Value {
    json!({
        "data": [{
            "thread": {
                "id": id.to_string(), "sessionId": id.to_string(),
                "preview": "First message", "name": "Login fixes",
                "ephemeral": false, "modelProvider": "openai",
                "createdAt": 1, "updatedAt": 2,
                "status": {"type": "notLoaded"}, "historyMode": "paginated",
                "cwd": std::env::temp_dir(), "cliVersion": "test", "source": "cli", "turns": []
            },
            "snippet": "Refresh the OAuth token\nfrom a later reply."
        }],
        "nextCursor": "more"
    })
}

#[tokio::test(start_paused = true)]
async fn find_debounces_and_resumes_the_previewed_result() {
    let (mut state, mut requests, mut events) = picker();
    state.start_initial_load();
    state.set_query("   ".into());
    assert!(!state.pagination.is_loading());
    assert!(screen(&state, 80, 24).contains("Search your local chats"));
    state.set_query("o".into());
    state.set_query("oauth".into());
    let command = next_request(&mut requests).await;
    let CloudOperation::Request(request) = command.operation else {
        panic!("expected search")
    };
    let ClientRequest::ThreadSearch { params, .. } = *request else {
        panic!("expected thread/search")
    };
    assert!(params.current_account_only);
    assert!(!params.include_attached_threads);
    assert_eq!(params.search_term, "oauth");
    assert_eq!(params.archived, Some(false));
    assert_eq!(params.cursor, None);
    assert_eq!(params.sort_key, Some(ThreadSearchSortKey::UpdatedAt));
    let id = ThreadId::new();
    command.response.send(Ok(Ok(response(id)))).unwrap();
    receive_page(&mut state, &mut events).await;
    let compact = screen(&state, 72, 20);
    assert!(
        compact.find("OAuth token from a later reply.").unwrap()
            < compact.find("Login fixes").unwrap()
    );
    assert!(!compact.contains("Matched text"));
    assert!(!compact.contains("resume a saved chat"));
    let wide = screen(&state, 120, 20);
    assert!(wide.contains("Matched text"));
    assert!(wide.contains("│  Login fixes"));
    state.handle_key(KeyCode::Tab.into()).await.unwrap();
    let preview = screen(&state, 72, 20);
    assert!(preview.contains("Matched text"));
    assert!(preview.contains("OAuth token from a later reply."));
    assert!(state.expanded_thread_id.is_none());
    let selection = state.handle_key(KeyCode::Enter.into()).await.unwrap();
    let Some(SessionSelection::Resume(target)) = selection else {
        panic!("expected resume")
    };
    assert_eq!(target.thread_id, id);
    assert_eq!(target.backend_id, state.backend_id);
    assert_eq!(target.history_mode, Some(ThreadHistoryMode::Paginated));
    assert!(requests.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn find_cancels_replaced_and_closed_searches() {
    let (mut state, mut requests, _events) = picker();
    state.set_query("old".into());
    for query in ["new", ""] {
        let search = next_request(&mut requests).await;
        let CloudOperation::Request(request) = search.operation else {
            panic!("expected search")
        };
        let ClientRequest::ThreadSearch { request_id, .. } = *request else {
            panic!("expected thread/search")
        };
        if query.is_empty() {
            assert!(matches!(
                state.handle_key(KeyCode::Esc.into()).await.unwrap(),
                Some(SessionSelection::StartFresh)
            ));
            state.find.take();
        } else {
            state.set_query(query.into());
        }
        let cancel = next_request(&mut requests).await;
        let CloudOperation::Request(request) = cancel.operation else {
            panic!("expected cancellation")
        };
        let ClientRequest::ThreadSearchCancel { params, .. } = *request else {
            panic!("expected thread/search/cancel")
        };
        assert_eq!(params.request_id, request_id);
        cancel.response.send(Ok(Ok(json!({})))).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn find_rejects_late_pages_and_recovers_from_errors() {
    let (mut state, mut requests, mut events) = picker();
    state.set_query("old".into());
    let old = next_request(&mut requests).await;
    old.response
        .send(Ok(Ok(response(ThreadId::new()))))
        .unwrap();
    let stale = events.recv().await.unwrap();
    state.set_query("new".into());
    state.handle_background_event(stale).await.unwrap();
    assert!(state.filtered_rows.is_empty());
    assert!(state.pagination.is_loading());
    let failed = next_request(&mut requests).await;
    failed
        .response
        .send(Err(std::io::Error::other("offline")))
        .unwrap();
    receive_page(&mut state, &mut events).await;
    assert!(state.inline_error.is_some());
    assert!(screen(&state, 80, 20).contains("Could not search local chats"));
    assert!(!state.pagination.is_loading());
    state.set_query("none".into());
    let empty = next_request(&mut requests).await;
    empty.response.send(Ok(Ok(json!({"data": []})))).unwrap();
    receive_page(&mut state, &mut events).await;
    assert!(state.inline_error.is_none());
    assert!(screen(&state, 80, 20).contains("No results for your search"));
}

#[tokio::test(start_paused = true)]
async fn find_pages_with_the_same_query_and_resets_on_filter_change() {
    let (mut state, mut requests, mut events) = picker();
    state.set_query("oauth".into());
    let first = next_request(&mut requests).await;
    first
        .response
        .send(Ok(Ok(response(ThreadId::new()))))
        .unwrap();
    receive_page(&mut state, &mut events).await;
    state.maybe_load_more_for_scroll();
    let second = next_request(&mut requests).await;
    let CloudOperation::Request(request) = second.operation else {
        panic!("expected search")
    };
    let ClientRequest::ThreadSearch { params, .. } = *request else {
        panic!("expected thread/search")
    };
    assert_eq!(params.cursor.as_deref(), Some("more"));
    assert_eq!(params.search_term, "oauth");
    second.response.send(Ok(Ok(json!({"data": []})))).unwrap();
    receive_page(&mut state, &mut events).await;
    state.toggle_status();
    assert!(state.filtered_rows.is_empty());
    let archived = next_request(&mut requests).await;
    let CloudOperation::Request(request) = archived.operation else {
        panic!("expected search")
    };
    let ClientRequest::ThreadSearch { params, .. } = *request else {
        panic!("expected thread/search")
    };
    assert_eq!(params.cursor, None);
    assert_eq!(params.archived, Some(true));
}

#[test]
fn find_snippet_keeps_unicode_match_visible_at_narrow_widths() {
    let line = snippet_line(
        "… many words before the Café Menu and other details",
        "café menu",
        20,
    );
    assert!(line.to_string().contains("Café Menu"));
    assert!(line.width() <= 20);
    assert_eq!(snippet_line("🦀", "🦀", 0).width(), 0);
}

fn results(count: usize) -> PickerState {
    let (mut state, _requests, _events) = picker();
    state.query = "oauth".into();
    for index in 0..count {
        let mut chat = response(ThreadId::new());
        chat["data"][0]["thread"]["name"] = json!(format!("Chat {index}"));
        chat["nextCursor"] = json!(null);
        state.ingest_page(search_page(serde_json::from_value(chat).unwrap()));
    }
    state
}

#[tokio::test(start_paused = true)]
async fn find_pages_in_results_and_previews_only_the_settled_selection() {
    let mut state = results(12);
    let size = Size::new(110, 17);
    state.prepare_viewport(size);
    assert_eq!(state.view_rows, Some(4));
    assert!(state.transcript_previews.is_empty());
    state.handle_key(KeyCode::PageDown.into()).await.unwrap();
    state.prepare_viewport(size);
    assert_eq!(state.selected, 4);
    assert_eq!(state.scroll_top, 1);
    assert!(screen(&state, 110, 17).contains("Chat 4"));
    tokio::time::advance(PREVIEW_DELAY).await;
    state.prepare_viewport(size);
    let id = state.filtered_rows[4].thread_id.unwrap();
    assert_eq!(state.transcript_previews.len(), 1);
    assert!(
        state
            .transcript_previews
            .contains_key(&(state.backend_id, id))
    );
    state.handle_key(KeyCode::Down.into()).await.unwrap();
    state.prepare_viewport(Size::new(63, 17));
    tokio::time::advance(PREVIEW_DELAY).await;
    state.prepare_viewport(Size::new(63, 17));
    assert_eq!(state.transcript_previews.len(), 1);
    state.handle_key(KeyCode::Tab.into()).await.unwrap();
    state.prepare_viewport(Size::new(63, 17));
    assert!(screen(&state, 63, 17).contains("Chat 5"));
    state.handle_key(KeyCode::Tab.into()).await.unwrap();
    assert!(!screen(&state, 63, 17).contains("Matched text"));
    assert_eq!(state.selected, 5);
}

#[tokio::test]
async fn find_keeps_the_hit_visible_on_resize_and_with_unrelated_recent_messages() {
    let mut state = results(1);
    let id = state.filtered_rows[0].thread_id.unwrap();
    state.transcript_previews.insert(
        (state.backend_id, id),
        TranscriptPreviewState::Loaded(vec![TranscriptPreviewLine {
            speaker: TranscriptPreviewSpeaker::User,
            text: "New topic".into(),
        }]),
    );
    let wide = screen(&state, 120, 25);
    assert!(wide.contains("Matched text") && wide.contains("Recent messages"));
    assert!(wide.contains("New topic"));
    assert!(wide.contains("OAuth token"));
    state.query = format!("{}🦀end", "xy".repeat(90));
    assert!(screen(&state, 46, 12).contains("end"));
    for width in [0, 1, 2, 6, 20, 47, 93, 94, 120] {
        for height in [0, 1, 2, 4, 7, 9, 16] {
            for expanded in [false, true] {
                state.find.as_mut().unwrap().expanded = expanded;
                screen(&state, width, height);
            }
        }
    }
}

#[tokio::test]
async fn find_opens_transcript_with_the_selected_search_phrase() {
    let mut state = results(1);
    let key = (state.backend_id, state.filtered_rows[0].thread_id.unwrap());
    let cells: TranscriptCells = vec![Arc::new(crate::history_cell::new_user_prompt(
        "Earlier OAuth request".into(),
        vec![],
        vec![],
        vec![],
    ))];
    state.transcript_cells.insert(
        key,
        SessionTranscriptState::Loaded(LoadedTranscript {
            cells,
            unread_revision: None,
        }),
    );
    state
        .handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL))
        .await
        .unwrap();
    assert!(state.note_transcript_loading_frame_drawn());
    state.open_pending_transcript_if_ready();
    let Some(Overlay::Transcript(overlay)) = &mut state.overlay else {
        panic!("expected a transcript")
    };
    assert!(overlay.is_search_editing());
    let area = Rect::new(0, 0, 80, 16);
    let mut buffer = Buffer::empty(area);
    overlay.render(area, &mut buffer);
    let text = buffer
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("oauth"));
}
