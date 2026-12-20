# What a desktop-app mod can do (R0 findings)

[← desktop app research](desktop-app.md)

Checked 2026-12-20 on Claude Code **2.1.353** (desktop app), from the `plugin-authoring` skill's API types (`claude-code.d.ts`, ~32k lines) and a throwaway probe mod ([`probe/register.tsx`](probe/register.tsx)).

**Proven** = ran in the probe, headless (`claude -p --plugin-dir`) and then loaded in this desktop-app session. **Docs** = read in the API types, not run. **Pending** = see [desktop-app.md](desktop-app.md#what-is-not-proven-yet).

## 1. Surfaces
| Surface | How | Shows | Buttons / inputs | Live | Source |
|---|---|---|---|---|---|
| **Pane** beside the chat | `$.ui.open({id,title})` + `ui.render` on `{component:'Pane', requestId}` | Any tree of `Box`, `Text`, `Button`, `Input`, `Select`, `Link`, `Markdown`, `Code`, `Progress`, `Svg`, `Image` (desktop table) | Yes: `Button onPress`, `Input onInput(value, {kind:'change'|'submit'})`, `Select` | Redraws when an atom it read changes (`update($, atom, fn)`) | v0 panel built on it; buttons/inputs docs, pending in-app |
| **Band** above the prompt | `ui.render` on `{component:'AbovePrompt'}`, `next(e)` for none | One row | Yes, same elements | Same as pane | Docs (example `band.tsx`) |
| **Status line** | `$.ui.status(text)` | One line, first 2000 chars | No | Set any time | Proven (v0, and probe) |
| **Toast** | `$.ui.toast(text, {timeoutMs, place:'bar', key, priority})` | Transient line; `bar` keeps a keyed line by the prompt | No | Any time | Docs |
| **OS notification** | `$.ui.notify(text, {title, key, delayMs, untilBack})` | System notification; `untilBack` only fires if you left the session | No | Any time; `cancelNotify(key)` | Docs |
| **Ask dialog** | `$.ui.ask(question, options)` | Modal question, resolves the pick | Options | n/a | Docs |
| **Slash command** | `$.command.register` + `command.run` returning `{text}` | Answered by the mod, no model turn | Arguments as text | n/a | Proven (v0 `/hive-board`) |
| **Tool-call row** | `ui.render` on `{component:'ToolUse'}` | Extra content under a tool's row (e.g. under a `move_task` call) | Yes | Yes | Docs |
| **Right-click menu** | `ui.render` on `{component:'ContextMenu'}` | Rows in the app's context menu | `Button`/`Link` rows | n/a | Docs (example `menu.tsx`) |
| **Hooks on tool calls / prompts** | `tool.call`, `prompt.submit`, `turn.complete`, … | React to, rewrite or block | n/a | n/a | Docs |
| **Client region** | `<Client module="./x.tsx">` | A surface module drawn on the UI thread with local state and keys; still mod elements, **not HTML** (no iframe of the dashboard) | Yes | Own timers | Docs |

`Link href` on a remote surface (the app) draws **only `https:` links** as links; `http://127.0.0.1:7473` is drawn as plain text (docs). Opening the dashboard from the mod therefore means `$.process.run(['open', url])` (the default browser, not the app's browser pane).

## 2. Data
| Question | Answer | Source |
|---|---|---|
| Call hived at `http://127.0.0.1:7473`? | Yes: `$.http.fetch(url, {method, headers, body, timeoutMs})` goes through the host, any method, custom headers (so `X-Hive-Token` works). `GET /api/projects` → 200 | **Proven** |
| Server-sent events? | Yes: `$.http.stream(url)` yields body pieces as they arrive. Against a local SSE test server, 16 events arrived ~500 ms apart, live. Each stream is cut at its `timeoutMs` (30 s default, **10 min max**) and at **4 MiB**, so the mod reconnects in a loop with `?after=<last event id>` | **Proven** |
| hived's own stream | Sent nothing in 10 s on an idle project (no keep-alive comments), also to `curl`. Fine with a reconnect loop | **Proven** |
| Read `~/.hive/token` and other local files? | Yes: `$.fs.read(absPath)` (≤4 MiB per read), `$.fs.list`, `$.fs.stat`; read a 0600 token-like file outside the project and listed `~/.hive` | **Proven** (`~/.hive/token` itself doesn't exist until W1) |
| Run commands? | `$.process.run(argv)` / `spawn` (30 s default, 10 min max, 4 MiB output) | Docs (v0 note says used) |
| Current session | `$.session.id()` (in the app this is the transcript id, without the app's `local_` prefix), `root()` (project root, follows worktree moves), `cwd()`, `repo()`, `surfaces()`, `model()`, `usage()`, `info()` (transcript path, platform, idle/busy) | **Proven** (id, root, cwd, info, version) |
| Session **title** | Not on `$.session`. Via the app's `ccd_session_mgmt` MCP server (`list_sessions`, `get_session {session_id}`), see §3 | **Proven** in app |
| Keep state | `atom`/`$.state` (session, survives reloads, 4 MiB JSON), `$.store` (across sessions) | Docs; v0 uses atoms |
| Timers | `$.clock.every(ms)`: 100 ms ticks fired 19× in 2 s | **Proven** |

## 3. Sessions
| Question | Answer | Source |
|---|---|---|
| Send a prompt into the **current** session | `$.prompt.submit({text, asUser?, wait?})`. Made from a person's `Button` press it counts as the person's turn. Slash commands work (`/hive:merge T4`). `$.prompt.fill` puts a draft in the box instead | Docs |
| Message **another** session | `$.session.send({to:{sessionId}, text})`: the SendMessage tool's own delivery, framed as a peer's message | Docs |
| List / get / name / archive / start sessions | No `$.session` method. But `$.mcp.call(server, tool, args)` calls any MCP server connected to the session, with no permission prompt. In the app, `$.mcp.call("ccd_session_mgmt", "list_sessions", {linked: true})` returned the linked sessions with `sessionId`, `title`, `cwd`, `branch`, `isArchived`, `isRunning`, `state` (`working`, …). `$.tool.list()` shows the app's servers all reachable: `ccd_session_mgmt` (also `get_session`, `set_session_title`, `archive_session`, `send_message`), `ccd_session` (`start_session`), `ccd_window`, `ccd_view`, `ccd_sidebar`, plus every connector. Write calls (start, archive) not tried | **Proven** in app for reads (fails headless: "no session is bound"); writes docs |
| Call hived's MCP tools directly | Same `$.mcp.call` on the hive plugin's `hived` server (`list_tasks`, `roundup`, …) | Docs |
| Subagents in this session | `$.agent.list()`, `$.agent.spawn` | Docs |

## 4. Limits
| Limit | Value |
|---|---|
| Hook budget | **10 s** per dispatch (40 s without JIT); past it the hook is skipped. Never await a stream inside a hook: start it detached (`void loop()`) from `session.start` |
| Timers | `clock.every` down to 1 ms; reloads stop old timers |
| HTTP | 30 s default timeout, 10 min max; 4 MiB per response or stream |
| State | 4 MiB JSON per store; atoms carry a `shape` tag so a new version declines old values |
| Client props / posts | 100 000 chars |
| Sandbox | No DOM, no Node; everything through `$`. Runs as the user: full file, process and network reach. `claude plugin validate` lists every `$` call and host (`Hosts: 127.0.0.1:7473`) |
| Element support | The app draws `Input`/`Select`/`Progress` only if it declared them on attach (docs; mobile wording). Keep to the ten common elements so the same tree also draws in a terminal |
| Across app updates | The API is versioned with the CLI build (`2.1.353` here) and regenerated each build; event and prop names have changed between builds before (deprecated `surface()` → `surfaces()`). Re-run `claude plugin validate` + `claude plugin test` after each app update. A failed reload keeps the previous version loaded |
| Install path | `hive-panel@hive-local` is read from the marketplace folder; `/reload-plugins` picks up edits without reinstalling |
