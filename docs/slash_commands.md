# Slash commands

For an overview of Codex CLI slash commands, see [this documentation](https://developers.openai.com/codex/cli/slash-commands).

## Find a previous conversation

Use `/find` to search saved messages and Codex replies, or start with a phrase such as `/find refresh token`. Search runs locally, without a model call. It starts with active chats across all directories visible to the current account.

Each result shows the matching excerpt above the chat title. On wide terminals, a preview next to the results follows your selection. If the match is older than the recent messages, the preview shows it separately under **Matched text**.

- Type or paste to refine the search. Use ↑ and ↓ to select a chat.
- Press Tab to open a full-width preview or switch back to the list.
- Press Ctrl+T to find the same phrase in the transcript. Press Ctrl+P for an older match or Ctrl+N for a newer one. Press Esc to leave search, then q to return to the results.
- Press Shift+Tab to move between the directory, status, and sort controls. Change the focused option with ← or →.
- Press Enter to resume a chat. In the archived view, Enter restores the chat and resumes it.
- Press Esc in the results list to return to the current conversation.
