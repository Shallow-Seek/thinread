# Writing an Ask AI script

Thinread has no chat window and talks to no AI service itself. **Ask AI…**
(`ask_ai`, `ask_ai_new`, `ai_chats`) gathers what you are reading and hands it
to a script, `ask-ai` in Thinread's configuration folder:

| System | Script |
| --- | --- |
| Linux | `~/.config/thinread/ask-ai` |
| macOS | `~/Library/Application Support/thinread/ask-ai` |

The script decides where the question goes, and the conversation continues
there. It can be any program in any language: Thinread runs the file
directly, so it must be executable, and a script needs a `#!` line.

Thinread does not install a script, and never changes the one you put there.
Without one, Ask AI only says that it is missing.

[`examples/ask-ai`](../examples/ask-ai) is a template to start from
([how to download it](guide.md#ask-ai-about-what-you-read)). It sends the
question to a chat of a running DeepSeek Harness (`dsh web` with
`dsh-acp-server`), and the answer shows in its browser tab. It needs Node.js
22.7 or newer.

It does not speak standard ACP: it uses DeepSeek Harness's HTTP transport and
its own methods to queue a question in a chat that lives on in the browser.
ACP agents such as Claude Code, Gemini CLI or Codex have no window of their
own (the program that starts them shows the conversation), so pointing it at
them does not work; they need a script of their own that also gives the
answer somewhere to appear.

## The protocol

Thinread calls the script in three ways. Each call has no stdin. It is judged
by its exit status: on success Thinread shows the last non-empty line of
stdout in its status bar; on failure (non-zero exit) it shows the last line
of stderr, and for `send` keeps the typed question for the next prompt.

```text
ask-ai send REQUEST.json     ask a question
ask-ai list BOOK             the chats Choose AI chat… offers
ask-ai pin BOOK CHAT_ID      make CHAT_ID the book's chat
```

`BOOK` is the absolute path of the open document. Only `send` is required; a
script that has no chats prints `[]` for `list` and fails `pin` with a
message.

### send

`REQUEST.json` is a file in `~/.cache/thinread/ask/`. Thinread waits for
`send` to exit (in the background; the reader stays usable) and then deletes
it and its image, so a script that hands the work to another process must
copy what it needs first. Fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | `1`. A change that breaks scripts will raise it. |
| `file` | string | Absolute path of the document. |
| `page` | number | First page the question is about, counted from 1. |
| `last_page` | number or null | Last page, when the subject spans pages. |
| `words` | string or null | Which words of the pages are selected, such as `120-240`: `thinread --page PAGE --words WORDS FILE` shows them again, selected. Null when no text is selected. |
| `question` | string | What the user typed; `Explain this.` (or `Explain this page.`) when they typed nothing. Empty with `ask_ai_question_box 0` (see below). |
| `new_chat` | bool | True for `ask_ai_new`: start a new chat, which becomes the book's chat. |
| `selection` | string or null | The selected text, or the text layer inside a selected area. |
| `context` | string or null | The text layer of the first page, for context. |
| `context_lines` | string or null | The same text line by line, each line after its number, as in `7: some text`. An assistant can name the lines: `thinread --page PAGE --words L7-12 FILE` shows lines 7 to 12, selected. |
| `image` | string or null | Path of a PNG: the selected area, or a page that has no text layer. |
| `instructions` | string or null | Text of `ai_instructions.md` (Settings → AI instructions), if not blank. |
| `source_file` | string or null | Path of the PDF's LaTeX source: the `.tex` file with the same name in the same folder. `text_file` is then null. |
| `text_file` | string or null | Path of the whole book's text layer, for the assistant to search (see below). |
| `sections` | array | The sections the subject is in, the chapter first, each `{"title", "page", "last_page"}` with pages counted from 1. Empty without a table of contents, or before its first heading. |
| `notes_file` | string or null | Path of a Markdown file with the table of contents and the user's highlights, for the assistant to read (see below). Null when the book has neither. |
| `no_text_layer` | bool | True when the book has no text layer (fewer than one page in 20 has text): it cannot be searched as text. Always false with a `source_file`: Thinread does not check. |

The subject is the selected area if there is one (`image`, with any text in
`selection`), else the selected text (`selection`), else the page (`context`
only, or `image` for a scanned page).

For `paper.pdf`, `source_file` is `paper.tex` beside it, if there is one.
Thinread looks for no other name and does not compare the two, so the source
may be newer than the PDF, and it may `\input` other files. It has no page
numbers; `context` still carries the text of the page asked about. Thinread
then skips the whole book's text, so a script that ignores `source_file` gives
the assistant only the page.

`text_file` is `~/.cache/thinread/ask/book-<content hash>.v3.txt`. Thinread
writes it the first time a question is asked about a document, never while
it is only read, and keeps it until the document's content changes (a new
hash, a new file). A file not used for a week is removed. A
`=== page N ===` line starts each page, N counted from 1 like `page`, and each
line starts with its number on the page, as in `context_lines`; a page
with no text layer is marked `(no text layer)`, so an assistant should not
take "not found" as "not in the book". It is null for a book with no text
layer (then `no_text_layer` is true), for a PDF with a `source_file`, and when the text could not be read in
time. A book counts as having none when fewer than one page in 20 has text,
so a scan with a stray text page, such as a sheet of file details, gets no
file. Unlike the request, the file is not deleted after `send`.

`notes_file` is `~/.cache/thinread/ask/book-<content hash>.notes.md`, written
anew with every question because highlights change, and also kept for a week.
It exists for scanned books and PDFs with a `source_file` too. Each section
has its pages, and its length when the whole text is known, so an assistant can
tell whether to read it or to search in it. Each highlight has its place as
lines of `text_file`, its type and its note:

```markdown
## Contents

- Transcendental Aesthetic (pp. 63–91, about 45,000 characters)
  - On Space (pp. 67–74, about 12,000 characters)

## The reader's highlights and notes

- [p. 68, lines 4–6] (type a) “Space is not an empirical concept”
  Note: compare with Leibniz
```

A section ends where the next one of its level begins, so two may share a page.

Thinread sends `instructions` with every request. It is up to the script to
pass them on: once at the start of each chat, and again when they change, is
what the template does. A script that cannot tell chats apart should
send them every time.

Print one line, such as `Sent: continue in the browser`. Keep it short: it is
a status bar.

With `ask_ai_question_box 0` in `prefs_user.config` (Settings → Navigation →
Ask AI question box), Thinread shows no prompt and runs `send` at once with an
empty `question`. Use it for a script that opens a program where you type the
question yourself; the template does not, and refuses an empty question. Such a
script must start the program on its own (detached, with its output closed), so
that `send` can exit, and copy or pass on the image first.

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
confirmation line. Keeping that book → chat map is the script's job;
the template keeps it in `~/.local/share/thinread/dsh-chats.json`.

## A minimal script

This one copies the question and the passage to the clipboard on Wayland and
ignores the rest:

```sh
#!/bin/sh
# ask-copy: a minimal Ask AI script (needs jq and wl-clipboard).
case "$1" in
send)
    jq -r '"\(.question)\n\nFrom \(.file), page \(.page):\n\n\(.selection // .context // "")"' "$2" |
        wl-copy || exit 1
    echo "Copied: paste it in your assistant" ;;
list) echo '[]' ;;
*) echo "ask-copy keeps no chats" >&2; exit 1 ;;
esac
```

Save it as `~/.config/thinread/ask-ai` and make it executable
(`chmod +x`).

For a complete script, see the template, `examples/ask-ai` (Node:
images, instructions, chats per book, `list` and `pin`). Test a script without Thinread by writing a request by hand:

```sh
printf '%s' '{"version":1,"file":"/tmp/a.pdf","page":1,"last_page":null,
  "question":"Explain this.","new_chat":false,"selection":"Some text",
  "context":null,"image":null,"instructions":null,"source_file":null,
  "text_file":null,"sections":[],"notes_file":null,"no_text_layer":false}' > /tmp/request.json
~/.config/thinread/ask-ai send /tmp/request.json; echo "exit $?"
```
