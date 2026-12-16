# Writing an Ask AI helper

Thinread has no chat window and talks to no AI service itself. **Ask AI…**
(`ask_ai`, `ask_ai_new`, `ai_chats`) gathers what you are reading and hands it
to a helper program, the `ai_command` preference. The helper decides where the
question goes, and the conversation continues there. Any program in any
language can be a helper.

Two helpers come with Thinread:

| Helper | Sends the question to | Needs |
| --- | --- | --- |
| `thinread-dsh-ask` (the default) | a chat of a running DeepSeek Harness (`dsh web` with `dsh-acp-server`); the answer shows in its browser tab | Node.js, DeepSeek Harness |
| `thinread-ask-clipboard` | the clipboard, optionally opening a chat page; you paste it into any web chat or terminal assistant | Python 3, wl-clipboard (or xclip) |

`thinread-dsh-ask` does not speak standard ACP: it uses DeepSeek Harness's
HTTP transport and its own methods to queue a question in a chat that lives on
in the browser. Agents such as Claude Code, Gemini CLI or Codex keep their
conversation inside whatever program started them, so they need a helper of
their own, for example one that types into the terminal running the agent.

## Choosing a helper

Set `ai_command` in `prefs_user.config` (Settings → Configuration):

```text
ai_command thinread-ask-clipboard --open https://chat.example.com/
```

The value is split into words like a shell would (quotes work), but no shell
runs it: there are no pipes, `~` or `$VARIABLES`. Thinread appends the
command's own arguments after these words, so options for the helper go in
`ai_command` itself. Unset, it is `thinread-dsh-ask`.

## The protocol

Thinread calls the helper in three ways. Each call has no stdin. It is judged
by its exit status: on success Thinread shows the last non-empty line of
stdout in its status bar; on failure (non-zero exit) it shows the last line
of stderr, and for `send` keeps the typed question for the next prompt.

```text
<ai_command> send REQUEST.json     ask a question
<ai_command> list BOOK             the chats Choose AI chat… offers
<ai_command> pin BOOK CHAT_ID      make CHAT_ID the book's chat
```

`BOOK` is the absolute path of the open document. Only `send` is required; a
helper that has no chats prints `[]` for `list` and fails `pin` with a
message.

### send

`REQUEST.json` is a file in `~/.cache/thinread/ask/`. Thinread waits for
`send` to exit (in the background; the reader stays usable) and then deletes
it and its image, so a helper that hands the work to another process must
copy what it needs first. Fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | `1`. A change that breaks helpers will raise it. |
| `file` | string | Absolute path of the document. |
| `page` | number | First page the question is about, counted from 1. |
| `last_page` | number or null | Last page, when the subject spans pages. |
| `question` | string | What the user typed; `Explain this.` (or `Explain this page.`) when they typed nothing. |
| `new_chat` | bool | True for `ask_ai_new`: start a new chat, which becomes the book's chat. |
| `selection` | string or null | The selected text, or the text layer inside a selected area. |
| `context` | string or null | The text layer of the first page, for context. |
| `image` | string or null | Path of a PNG: the selected area, or a page that has no text layer. |
| `instructions` | string or null | Text of `ai_instructions.md` (Settings → AI instructions), if not blank. |

The subject is the selected area if there is one (`image`, with any text in
`selection`), else the selected text (`selection`), else the page (`context`
only, or `image` for a scanned page).

Thinread sends `instructions` with every request. It is up to the helper to
pass them on: once at the start of each chat, and again when they change, is
what `thinread-dsh-ask` does. A helper that cannot tell chats apart should
send them every time.

Print one line, such as `Sent: continue in the browser`. Keep it short: it is
a status bar.

### list

Print a JSON array as the last line of stdout that starts with `[`, the
book's current chat first. Each chat:

```json
{"id": "abc123", "title": "Lemma 2 and compactness", "ago": "3h ago", "current": true, "book": true}
```

`id` and `title` are required. `ago` is shown after the title, `current` marks
the chat this book asks in now, and `book` marks chats that have had
questions about this book. Thinread shows the list; the chosen `id` comes back
through `pin`.

### pin

Remember `CHAT_ID` as the chat `BOOK`'s next questions go to, and print a
confirmation line. Keeping that book → chat map is the helper's job;
`thinread-dsh-ask` keeps it in `~/.local/share/thinread/dsh-chats.json`.

## A minimal helper

This one copies the question and the passage to the clipboard on Wayland and
ignores the rest:

```sh
#!/bin/sh
# ask-copy: a minimal ai_command (needs jq and wl-clipboard).
case "$1" in
send)
    jq -r '"\(.question)\n\nFrom \(.file), page \(.page):\n\n\(.selection // .context // "")"' "$2" |
        wl-copy || exit 1
    echo "Copied: paste it in your assistant" ;;
list) echo '[]' ;;
*) echo "ask-copy keeps no chats" >&2; exit 1 ;;
esac
```

Save it as `~/.local/bin/ask-copy`, make it executable, and set
`ai_command ask-copy` (or its full path if `~/.local/bin` is not on the
`PATH` Thinread starts with).

For a complete helper, see `tools/ask-clipboard/thinread-ask-clipboard`
(Python: image handling, instructions, clipboard choice) and
`tools/dsh-ask/thinread-dsh-ask.mjs` (Node: chats per book, `list` and
`pin`). Test a helper without Thinread by writing a request by hand:

```sh
printf '%s' '{"version":1,"file":"/tmp/a.pdf","page":1,"last_page":null,
  "question":"Explain this.","new_chat":false,"selection":"Some text",
  "context":null,"image":null,"instructions":null}' > /tmp/request.json
ask-copy send /tmp/request.json; echo "exit $?"
```
