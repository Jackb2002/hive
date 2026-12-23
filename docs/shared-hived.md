# Shared hived: one board for several machines and accounts

[← plan](../PLAN.md) · [hived](components/hived.md) · [architecture](architecture.md)

**Status: a design, written 2026-12-23 (T46). Nothing here is built.** Names, routes and commands are proposals. `hive.example`, `192.0.2.10` and the project `kiln` stand for yours.

## Summary
Host one hived on a machine of your own, with one database. Every other machine keeps running its own local hived, which passes a shared project's work on to the hosted one.

| Question | Recommendation |
|---|---|
| Who opens the database? | Only the hosted hived. Never a session, never over the network |
| What do sessions talk to? | The local `hived --mcp`, as today. For a shared project it relays over HTTPS |
| What do hooks and the panel talk to? | The local hived on `127.0.0.1`, as today |
| Who may do what? | A **machine key** can do what sessions do. Only a **person signed in to the dashboard** can do what is yours to do |
| Where do test slots live? | On each machine. The hosted hived never runs checks |
| Who merges? | One organiser per project, on one machine at a time. Branches reach it through the git remote |
| Is it on the internet? | No. It listens on a private network. Cloud sessions would need an exception you make yourself |
| What if I don't want any of this? | Nothing changes. A project is local until you share it |

The first version worth using is small: one person, two machines, one new project, a shared board. The [tasks](#proposed-tasks) go from there, and the [decisions](#decisions-for-you) are yours.

**Words used here.** The *shared hived* is the hosted one. The *local hived* is what runs on each machine today. A *machine* is one user account on one computer, or one cloud environment. A *person* is someone hive knows by name. hive doesn't know about Claude accounts: two accounts under one user account on one PC already share a board, and two accounts on two PCs are two machines.

## What is true today

| Part | Today | Where |
|---|---|---|
| Database | Every session's `hived --mcp` opens the SQLite file `~/.hive/hive.db` itself. So does the hived that serves the web page. Nothing goes through one server process | `serve_mcp`, `web_while_free` in `hived/src/main.rs`; `hived/src/db.rs` |
| Claims are safe because | All those processes lock the same file (`BEGIN IMMEDIATE`), and an index allows one open claim per task | `hived/src/store/mod.rs`; `migrations/0001_init.sql` |
| Web server | Listens on `127.0.0.1` only, and refuses any other `Host` | `bind`, `check_host` in `hived/src/http.rs` |
| Sign-in | One token in `~/.hive/token`. Write routes need it. Reads, `POST /events` and `POST /gate` need nothing. `GET /` puts the token in the page | `Authorized`, `dashboard` in `hived/src/http.rs` |
| Who did it | An event has `agent`, `session` and `branch`, but no person or machine. Dashboard actions are all `agent: you` | `hived/src/event.rs`; `acting_for` in `store/actions.rs` |
| Hooks | Post to `127.0.0.1:$HIVE_PORT` with a 1 s limit. If that fails, the event goes to `.hive/events.jsonl` and is imported when a session next starts | `hive_post`, `hive_event` in `scripts/events.sh`; `register` in `main.rs` |
| Test slots | One queue in the memory of the serving hived, for the whole machine | `hived/src/gate_queue.rs`; `hive_slot_take` in `scripts/lib.sh` |
| Settings | Rules such as `overlap`, `serial_files`, `conveyor` and `autonomy` are read from `hive.toml` in the main checkout, on disk, at each call | `Policy::at` in `store/mod.rs` |
| Pause | A file in the project's `.git` folder | `hived/src/pause.rs` |
| Panel | Reads `127.0.0.1`, finds its project by folder path, and reads the token file for actions | `mod/hive-panel/hooks/api.ts`, `project.ts` |

Three of these matter most:

- **The token doesn't tell you from your sessions.** Anything running as you on the PC can read the token file and act as `you`. That is acceptable on one PC. It isn't once other people's machines join in.
- **hived takes a session's word for a lot.** `move_task` doesn't check that the caller holds the claim. Whether a session is a child is worked out by its own `hived --mcp`, from its folder.
- **hived expects the project's files next to it.** A hosted one has no checkout. `Policy::at` would find no `hive.toml` and silently use the defaults, with **no serial files at all**.

## The shape

```
 machine A                                          machine B
 ┌───────────────────────────────┐                 ┌──────────────────────┐
 │ session ─MCP─► hived --mcp ───┼──┐           ┌──┼── hived --mcp ◄─ ... │
 │ hooks ───┐                    │  │  HTTPS    │  │                      │
 │ panel ───┴─► local hived ─────┼──┤ + machine ├──┼── local hived        │
 │   127.0.0.1  test slots,      │  │   key     │  │   its own test slots │
 │              outbox           │  ▼           ▼  └──────────────────────┘
 └───────────────────────────────┘ ┌──────────────┐
                                   │ HTTPS proxy  │ private network only
 your browser ─HTTPS + sign-in───► │ shared hived │──► one SQLite file
                                   └──────────────┘
 every machine ── git push / fetch ──► the project's git remote
```

Which projects are shared is written per machine in `~/.hive/remotes.toml` (project, address, key file), by `hived join`. It never goes in `hive.toml`: that file is committed, and the repo may be public.

### Database and connection

| | A. Sessions reach one hosted hived | B. A hosted database behind local hiveds |
|---|---|---|
| Database | SQLite, as now | A database server such as Postgres. A SQLite file on a network share is out: WAL mode, which hived uses, doesn't work over one |
| Changes | A relay in hived, sign-in, a hosted mode | Every query, transaction and migration rewritten and tested on a second database, or kept on two |
| Claims | One process decides | Decided in the database, by any machine's hived |
| Person-only actions | The server can refuse | Can't be held: every machine has the database password, so any session could write a merge approval |
| Different hived versions | Only the server's version touches the schema | The first machine to update migrates everybody, and the rest must update at once |
| Server unreachable | The local hived can keep things and send them later | The same work is needed |

**Recommendation: A.** It keeps the rules in one place that can say no, keeps SQLite and its tests, and lets machines update when they like. One hived on SQLite is plenty for a handful of machines.

Also considered: pointing Claude Code straight at a hosted MCP address. It leaves hived nowhere to learn the session's folder and branch, nothing to hold events while the server is away, and puts the key in Claude's own settings. The local relay avoids all three.

### What changes for each part

**MCP server.** The plugin still starts `hived --mcp` in the session's folder. It finds the project's name in `hive.toml` as now, then looks in `remotes.toml`. Not there: everything is as today. There: it opens no board. Each tool call becomes one HTTPS request with the machine key, the session, the branch, whether the folder is a linked worktree, and a **request key** (a random id made once per call, so a retry can't count twice). Tool names, inputs and answers don't change.

**Hooks.** The event scripts don't change. They post to the local hived, which stores the event in an *outbox* in its own database, answers, and forwards it. The 1 s limit then never depends on the network. Test slots stay local. The pause check gains one more file to look for ([below](#pause-and-settings)).

**Panel.** It keeps talking to `127.0.0.1`. The local hived answers for shared projects by passing reads and the live stream through, and replaces `root` with this machine's own folder, which is how the panel finds its project. Taking an action meant for its session still works. Buttons that act as you don't: they open the shared dashboard ([why](#sign-in-and-safety)).

**Dashboard.** The shared hived serves it at its own address, after sign-in, with a machine shown on each claim. The local dashboard lists a shared project as a link there.

## Sign-in and safety

### Two kinds of access

| | Machine key | Person sign-in |
|---|---|---|
| Used by | The local hived, for sessions, hooks and panel reads | Your browser |
| Made by | `hived join https://hive.example`, which asks for a code you create on the Access page: one use, 10 minutes | A one-time code from the Access page, or for the first person from a command on the server |
| Belongs to | One person, one machine, and the projects you tick | One person |
| Kept in | A file only that user can read. The server keeps a hash | A cookie scripts can't read, sent only over HTTPS and only to that site. Ends after 30 days |
| Withdrawn | On the Access page: refused from the next request, open streams closed within seconds | The same, per sign-in or for the whole person |

There are no passwords to leak or reuse. A person is an **owner** (access, settings, moving projects) or a **member** (acts on the projects they are given). Withdrawing a machine doesn't drop its claims: they stay visible until the organiser or a person releases them. It also doesn't take back its clone of the code: remove its access to the git remote too.

### What stays yours
The server refuses these with a machine key, whatever the session says:

- approving a merge, sending a decision or a task back, releasing another session's claim
- lowering, clearing or lifting a risk level that hive may not change
- turning conveyor on, changing `autonomy`, `needs_you` or `approve_plans`
- pausing or resuming the whole project
- giving, changing or withdrawing access; moving a project

Sessions may still answer a question or tick a manual item after you tell them in chat, as today, and it is recorded as the session's doing, never as yours.

The server also starts checking what hived takes on trust today:

| Call with a machine key | Allowed when |
|---|---|
| `move_task`, `tick`, `release_task` | This machine and session hold the claim, or it is the project's [organiser](#who-is-the-organiser) |
| `move_task` to `done` | It is the organiser, and the task has your approval if the project asks for one |
| `decide` | It is the organiser, conveyor is on, and today's rules allow it |
| Taking an action | The action is for a session of that machine, or for the organiser and it is that |

An event posted with a machine key can still never speak for a person: today's `unverified` rule (`store/deliveries.rs`) stays.

**What this doesn't stop.**
- A session that can drive the browser you are signed in to can press your buttons. Signing in on a device that runs no sessions avoids it. Asking for a passkey on the few biggest actions could come later.
- Two sessions on one machine share its key, so one could pose as the other.
- **Anyone you give access can steer your sessions.** Task text, answers and rules reach sessions as things to act on, on your machine. The same goes for whoever controls the server. Give access only to people you would let push to the repo.

### On the wire
- hived itself still listens on `127.0.0.1` unless `HIVE_LISTEN` says otherwise. It then refuses to start without `HIVE_PUBLIC_URL` (the only `Host` it accepts), which must be `https://`.
- A small proxy in front holds the certificate and passes requests to hived over a network only the two share.
- The local hived refuses an address that isn't `https://`, and a certificate it can't check. There is no "ignore" switch. A private certificate authority is given once, as a file, to `hived join`.
- On the shared hived **every** route needs a key or a sign-in, reads and the stream included. The only exceptions are the sign-in page and `join`, both limited to a few tries a minute. The page carries no token; browser writes also need a per-sign-in code and the right `Origin`.
- `/gate` and `/api/handover` are not served there.

### Who and which machine
Each stored event gains `person`, `machine` and `received` (the server's clock; `ts` stays the sender's). The server fills them in from the key or the sign-in and ignores any that are sent. They are stored as names, so they survive a move or a withdrawn machine. Claims gain `machine` too. A task's timeline then reads "claimed by Sam on `laptop`", "merge approved by Alex".

### Nothing on the internet by default
The proxy listens on one private address, never on all of them. To reach it away from home, use a private network (WireGuard, or a service built on it), not a port opened on the router. `hived join` warns when the address it is given is a public one. It can't tell what your router forwards, so the install guide says how to check from outside.

## Two machines, one project
Alex's desktop (A) runs the organiser. Sam's laptop (B) builds too.

### A task, start to finish

| Step | Where | What happens |
|---|---|---|
| 1. Start | Dashboard | Alex drops T7 on Building, and picks a machine or leaves "any". The server records the request |
| 2. Reserve | B | B's starter session takes it. The server **reserves** T7 for B for 15 minutes, in one step, so A can't start it as well |
| 3. Child | B | It fetches, makes a worktree from `origin/main`, writes the brief there and starts the child |
| 4. Claim | B | `claim_task`. The server checks dependencies, files and serial files against **every** machine's work, and turns the reservation into a claim |
| 5. Build | B | Edits, commits and the stop gate run on B, in B's own test slots |
| 6. Hand in | B | The child pushes its branch, then moves T7 on with the commit's id |
| 7. Approve | Dashboard | Alex approves. The action goes to the organiser on A |
| 8. Merge | A | Fetches the branch, checks it is the commit handed in, rebases a copy, merges, runs the checks on `main`, pushes `main` |
| 9. Done | A | Moves T7 to `done`, only after the push. Tasks that depend on it are now ready on both machines, and both can fetch it |

### Who starts a task
A session can only be started on its own machine, so the organiser on A can't start one on B. Each machine that should build has one **starter**: `/hive:organise` in that machine's main checkout, which starts children there and nothing else. On the organiser's machine the organiser is the starter. A person can also just open a session on B and run `/hive:build T7`.

Slots for children are per machine: at most `max_children` from `hive.toml`, or a lower number set for that machine. Today a child counts from when its brief file exists, which only its own machine can see. The server's reservation replaces that for shared projects.

### Who is the organiser
Exactly one session per project holds the organiser role, given by the server:

- Only a machine you allow may hold it. The first allowed session to run `/hive:organise` gets it. Others become starters.
- It is renewed while that session's machine is in touch. After 15 minutes of silence another allowed machine may ask for it, and a person can move it at any time.
- Each time it changes hands it gets a higher number, and the organiser's calls carry it. An old organiser that wakes up is refused.
- A second organiser that merges anyway is stopped again by git: its push of `main` is rejected because `main` has moved.

The panel must stop guessing the organiser from the folder (`isOrganiser` in `live.ts`), since every machine has a main checkout.

### Branches
They travel through the git remote, which every machine already has.

- **Task branches are pushed.** That changes a rule: `/hive:build` never pushes today, and pushing anything but the default branch always asks you. A shared project needs your yes to it once, for its own task branches only. **On a public repo, unfinished work becomes public.**
- Branch names must be unique across machines. The server refuses a claim on a branch another open claim uses.
- The organiser never rewrites a child's branch on the remote. It rebases a local copy.
- A conflict or failing checks send the task back to `building`. The child gets that as an action, rebases on `origin/main` and pushes again.
- **`main` must be pushed after each merge**, or the other machine builds on old code. So a shared project needs `push_after_merge = "yes"`, or you push before a task counts as `done`.
- With T51 (testing finished tasks together), the organiser stacks several fetched branches before running the checks. Nothing here changes for it: it needs branches on the remote and known commits, and has both.

### File overlaps
The rules stay the same and now cover every machine, because there is one board. One trap: hived ignores case in file names only when it is itself built for Windows or macOS (`IGNORES_CASE` in `store/overlap.rs`). On a Linux server `Cargo.lock` and `cargo.lock` would count as two files. A shared project always ignores case.

### Test slots
Slots protect one computer from running too much at once, so each machine keeps its own queue, exactly as today. `max_parallel` means "on this machine". Two machines may test at the same moment, and should. Later, each local hived can report its queue so the dashboard shows "testing on `laptop`".

### Pause and settings
- **Pause.** A person pauses the whole project on the dashboard. Each local hived writes that to a second marker file beside today's, so the gate still reads it without a network. `/hive:pause` pauses only its own machine, and `/hive:resume` there can't lift a project-wide pause. While a machine is cut off, it keeps the last state it knew.
- **Settings.** `hive.toml` stays in the repo, since the hooks read it. The server keeps its own copy in the `config` column that `projects` already has, and uses it in place of the disk. The organiser's machine sends a new copy when `main` changes it. The keys that decide what runs without you (`conveyor`, `autonomy`, `needs_you`, `approve_plans`) and `serial_files` only take effect once a person accepts them on the dashboard. Otherwise a commit could give hive more freedom.

## When the server can't be reached

| | Without the server |
|---|---|
| **Carries on** | Reading and editing code, committing, the stop gate and its slots, a build already claimed. The last known board can be read, marked with its age |
| **Waits, then sends itself** | Events from hooks. Ticks, questions and moves on a task the session holds (from [S5](#proposed-tasks); before that they are refused and the session tries again) |
| **Refused at once, with a clear message** | Claiming, starting, merging, `decide`, answers, changing tasks or rules, approvals |

Refusing is on purpose: each of those needs to know what the other machines are doing. No machine ever falls back to a local board, because two boards would then have to be joined by hand.

**Catching up**
- **Nothing is lost.** An event is in the outbox, on disk, before the hook gets its answer, and stays until the server confirms it. With no local hived either, it goes to `.hive/events.jsonl` as today and is moved to the outbox later. Each machine's outbox is sent in order, so a session's end can't arrive before its start.
- **Nothing is doubled.** Each item has its request key. The server stores the key in the same transaction as the change, and answers a repeat with the first answer. This covers the worst case: the change was made but the reply was lost. Keys of events are kept for good, those of board changes for 90 days.
- **Nothing stale is forced through.** A waiting board change names the claim and the stage it expects. If the task was released or moved meanwhile, the server refuses it, the session is told, and it shows on the dashboard. One that has waited over 7 days isn't sent; it is shown for a person to decide.
- **Claims don't run out.** A quiet laptop may just be shut. The dashboard shows "not heard from since 14:05" and the organiser or a person decides. If the claim is released, the old session learns it on its next call. Its commits are safe on its machine.
- **A merge cut off half way.** If `main` was pushed but `done` wasn't recorded, `/hive:merge` first looks whether the handed-in work is already in `origin/main`, and then only records it. If `main` wasn't pushed, the task isn't done.

## Local by default, there and back
With no `remotes.toml`, hived makes no outside connection, asks for no sign-in and behaves as it does now. The existing tests must pass unchanged. A machine can have shared and local projects side by side.

### Sharing a project
`hived share kiln --to https://hive.example`, run by an owner on the machine that has it:

1. **Checks first.** The project has no open claims and isn't already on the server under that name. If it has claims, it lists them and stops: finish or release those tasks.
2. **Freezes the local copy.** Every write to it is refused from here on. This is done by triggers in the database, so a session still running an older hived is refused too.
3. **Sends everything:** the project, tasks, claims past and present, agents, questions, rules, the highest task number, and every event.
4. **The server adds it in one transaction**, or not at all. Task and question ids stay the same. Event ids are shared by all projects in a database, so events get new ones in the same order, and everything that points at an event id is rewritten: the `event` in `action.delivered` and `decision.returned`, and the `delivery_floor` marks, which become per project. Otherwise old approvals could be delivered a second time.
5. **Compares.** Both sides make a fingerprint of the whole project, ignoring event ids, and count the rows. Only if they match does the local copy become "moved to hive.example" and `remotes.toml` get its line. If not, the server's copy is dropped and the local one unfrozen.

The frozen copy is never deleted by itself. Keys and sign-ins are never part of a move.

### Moving it back
`hived unshare kiln` does the same in the other direction, to the machine you run it on. The server's copy is frozen first. It lists machines that still have something waiting or haven't been heard from, and asks before going on: whatever arrives later is refused and kept on that machine, not dropped. The others are told the project has moved. Attribution comes back too, so the history still says who did what.

If the server is gone for good, `hived unshare --from-backup <file>` takes the project out of a backup.

**An older hived must not start an empty second board.** One that doesn't know `remotes.toml` would register the project locally and carry on. So `join` also puts a frozen "moved" row for the project in the local database, and the triggers refuse it.

## Hosting on a small home server

### Install
Two containers with Docker Compose: hived, and a proxy that holds the certificate. In outline:

```yaml
services:
  hived:
    build: { context: ./hive, dockerfile: hived/Dockerfile }  # no "ports:": only the proxy reaches it
    environment:
      HIVE_LISTEN: 0.0.0.0:7473      # inside the containers' own network
      HIVE_PUBLIC_URL: https://hive.example
      HIVE_DB: /data/hive.db
    volumes: [ "./data:/data", "./backups:/backups" ]
    user: "1000:1000"
    restart: unless-stopped
  proxy:
    image: caddy:2
    ports: [ "192.0.2.10:443:443" ]  # one private address, not every one
    volumes: [ "./Caddyfile:/etc/caddy/Caddyfile:ro", "./caddy:/data" ]
    restart: unless-stopped
```

- **Give the address.** A bare `443:443` listens everywhere, and Docker's own firewall rules can let it past the host's firewall.
- **The certificate** can come from your private network's service, from a public authority using a DNS check (nothing has to be reachable from outside), or from the proxy's own authority, whose root file you give to `join`.
- **`data` must be on a local disk**, not a network share.
- hived needs a hosted mode for this: plain `hived` with `HIVE_LISTEN` set. It skips everything that expects project folders on disk.
- Then: make the first owner with a command in the container, sign in, make a code, and run `hived join` on each machine.

### Backup
`hived backup /backups/hive-<date>.db`, nightly, using SQLite's `VACUUM INTO`, as `hived upgrade` already does. Copying the live file by hand can miss what is still in its `-wal` file. Keep some on another machine, and encrypted: they hold all the board's text, though only hashes of keys.

`hived restore <file>` checks the file, moves the current database aside and puts the backup in place. What happened since the backup needs care:
- Event numbering jumps well ahead, so a stream that had already seen higher numbers doesn't miss new events.
- The server gets a new *generation* id. When a local hived sees it change, it sends its last 7 days of events again. Their keys stop doubles.
- Board changes since the backup are gone. The next call on a claim the server doesn't know is refused, and says so. `git log` shows what was merged.
- Access withdrawn since the backup would work again, so restoring withdraws every key and sign-in made or changed after it, and lists the rest to check.

### Upgrade
1. Build the new image.
2. `hived backup`.
3. `hived upgrade --check`: runs the new migrations on a copy and stops there. This is today's `check_migrations_on_copy`, without taking the port.
4. Start the new container. It migrates and serves. Machines are cut off for a few seconds, which their outbox covers.
5. To go back after a migration, restore the backup with the old image. An older hived must refuse a newer database. Today only `hived upgrade` does.

The shared hived never hands its port to another build. "The newest build takes over" stays a rule within one machine.

### Different versions
The machines never open the shared database, so its schema isn't their concern. What must match is the **relay version**, a number that goes up only when the requests change:

| Machine | What happens |
|---|---|
| Same version | Works |
| One behind | Works: the server supports the current version and the one before |
| Further behind | Refused, with `this machine's hived is too old for hive.example: update it (docs/install.md)`. Its outbox is kept |
| Ahead of the server | It uses the server's version if it still can, else it says to update the server |

Update the server first, then the machines, at leisure. A new kind of event reaching an older machine is skipped, as today. The dashboard's Access page shows each machine's build.

## Cloud sessions
Claude Code can run sessions on Anthropic's machines. To hive, one is another machine. From the docs on 2026-12-23 ([on the web](https://code.claude.com/docs/en/claude-code-on-the-web.md), [environments](https://code.claude.com/docs/en/cloud-environments.md)); nothing was tried:

| Needs | What the docs say | So |
|---|---|---|
| A way to the shared hived | Outbound traffic goes through Anthropic's HTTP/HTTPS proxy, to hosts the environment allows. Neither page describes a way into a private network, and secrets work only for services that accept connections from the internet | It can't reach a hived on a home network |
| The hive plugin | Plugins from your computer aren't available, nor are marketplaces a repo declares. One added [to your claude.ai account](https://code.claude.com/docs/en/plugins/install.md) is | Add hive there. Whether all its hooks run needs a try |
| `hived` for Linux | Ubuntu 24.04 on x86_64, with Rust. A setup script's result is kept if it takes under about five minutes | Build it in the setup script, or offer a ready-made one |
| A key | Environment variables can be read by anyone who uses the environment. A *network secret* is added to requests outside the machine, so sessions never see it | Send the key as a `Bearer` header, and let the relay run without one. One key per environment, not per session |
| Git | Pushing branches works. Which branches isn't limited by their proxy, and they point to branch protection for that | Branches travel the same way. Protect `main` on the remote |
| Lasting | A paused machine can be reclaimed, and unpushed commits go with it | Push often, not only at hand-in |
| Test slots | Its own 4 processors and 16 GB | Its own queue, as for any machine |
| Actions for the session | The panel delivers them today, and nothing says desktop mods run there | They wait. A tool to fetch them would be needed |

**Is that compatible with "nothing exposed by default"? Only as an exception you choose.** The ways:
1. **Not now.** Recommended until two machines of your own work well.
2. **A narrow public door.** A second address, off unless you turn it on, reached through an outbound tunnel so no port is opened. It serves only the relay's requests: no dashboard, no sign-in, no way to act as a person. It accepts only keys marked "cloud", each for one project, never the organiser. The risk left: a stolen key, or a bug in that door, reaches one project's board.
3. **Anthropic's [self-hosted environments](https://code.claude.com/docs/en/self-hosted-environments.md)** run cloud sessions on your own machines, inside your network, so nothing is exposed. The docs say public beta, Team and Enterprise plans only.

**Claude Projects (T52).** The same docs say a project's cloud threads don't load a repo's `.mcp.json` or its hooks. This design doesn't settle T52, but leaves it open: the organiser is whoever the server gave the role to, not a folder or a desktop app, and everything it does is a relay request.

## Proposed tasks
In order. Each leaves local use as it is, and hive usable. New crates mean `hived/Cargo.toml` and `Cargo.lock`, which are serial files.

### S1. A shared board for two machines (risk: high, sign-in and network)
The smallest version worth using: one owner, their own machines, **new projects only**. You start sessions and merge by hand. Conveyor stays off for shared projects.
- **Files:** `hived/Cargo.toml`, `hived/Cargo.lock` (an HTTPS client, a hash), `hived/src/main.rs`, `hived/src/remote/**` (new: relay, join), `hived/src/access.rs` (new), `hived/src/http.rs`, `hived/src/event.rs`, `hived/src/db.rs`, `hived/src/store/**`, a migration, `hived/assets/**`, `hived/Dockerfile`, `docs/hosting.md` (new), `docs/hived-contract.md`, tests
- **Done when:**
  - Two machines on one shared project see each other's changes. Of two claims at once, exactly one wins
  - Every route on the shared hived refuses a missing, wrong or withdrawn key. A test walks the full list of routes
  - A machine key is refused every action under [What stays yours](#what-stays-yours), and `move_task` on another session's claim
  - Events carry the server's `person` and `machine`, whatever was sent
  - hived won't listen beyond `127.0.0.1` without a public `https://` address, and `join` won't use plain HTTP
  - The same request sent twice changes the board once
  - `serial_files` and `overlap` come from the stored settings, ignoring case
  - A machine with the wrong relay version gets the message above
  - With no `remotes.toml`, all existing tests pass unchanged and no outside connection is made
  - Manual check: follow `docs/hosting.md` on a spare machine and claim a task from a second one

### S2. Backups, and moving a project there and back (risk: high, data loss)
Needed before a board you care about goes on it.
- **Files:** `hived/src/main.rs`, `hived/src/transfer.rs` (new), `hived/src/upgrade.rs`, `hived/src/db.rs`, `hived/src/store/**`, a migration (frozen projects, floors per project), `docs/hosting.md`, tests
- **Done when:**
  - A project with every kind of row goes there and back with the same fingerprint, and no old action is delivered again
  - A move cut off at any step leaves exactly one copy that can be written to
  - An older hived already running can't write to a frozen project
  - Backup, restore and `upgrade --check` work while sessions are using the server
  - After a restore, streams go on, events are sent again without doubles, and later-withdrawn keys stay withdrawn

### S3. Events and the panel (risk: medium)
- **Files:** `hived/src/remote/**`, `hived/src/http.rs`, `hived/src/store/**`, a migration (outbox), `mod/hive-panel/**`, `docs/events.md`, `docs/components/panel-mod.md`, tests
- **Done when:**
  - Hook events from both machines are on the shared timeline, with their machine
  - Events made while the server is down arrive once each, in order, also after the local hived restarts
  - The panel shows a shared project live, takes actions for its own session, and opens the dashboard for the rest
  - The hooks take no longer than today when the server is slow

### S4. Two machines building (risk: high, changes who merges and what is pushed)
- **Files:** `hived/src/store/**`, `hived/src/http.rs`, `hived/src/tools.rs`, `hived/src/mcp/**`, a migration (reservations, organiser role, handed-in commit), `skills/organise/**`, `skills/build/**`, `skills/merge/**`, `skills/handover/**`, `mod/hive-panel/**`, `scripts/lib.sh`, `scripts/pause.sh`, `docs/components/organiser.md`, `docs/config.md`, tests
- **Done when:**
  - A start request goes to one machine only, and neither machine passes its own limit
  - A branch built on one machine is merged on the other at the commit handed in; a changed branch is refused
  - A task is `done` only once `main` is pushed
  - Only one organiser at a time: an old one is refused after the role moved
  - A project-wide pause reaches the gates of both machines, and `/hive:resume` on one doesn't lift it
  - Local projects still never push task branches

### S5. Working through an outage (risk: medium)
- **Files:** `hived/src/remote/**`, `hived/src/mcp/**`, `hived/src/store/**`, `hived/assets/**`, `skills/build/**`, `docs/components/skills.md`, tests
- **Done when:**
  - A session that holds a claim can tick, ask and move its task while the server is away, and it arrives once
  - A change the board has moved past is refused, and seen by the session and on the dashboard
  - Claims, starts and merges are refused at once with a plain message
  - A test cuts the connection before, during and after the server's commit

### S6. More people, and conveyor on a shared project (risk: high, permissions)
- **Files:** `hived/src/access.rs`, `hived/src/http.rs`, `hived/src/store/**`, `hived/assets/**`, a migration, `skills/organise/**`, `docs/components/organiser.md`, `docs/settings.md`, `docs/hosting.md`, tests
- **Done when:**
  - An owner invites a member to chosen projects. The member can't see the others or manage access
  - "You" on the dashboard, in actions and in the log names the person
  - A pushed `hive.toml` that gives hive more freedom has no effect until a person accepts it
  - `decide` works for the organiser only

### S7. Cloud sessions (risk: high, reachable from the internet)
Only with a yes to question 6. Starts with a trial that needs no server: do the plugin, its hooks and the `hived` build work in a cloud session?
- **Files:** `hived/src/access.rs`, `hived/src/http.rs`, `hived/src/remote/**`, `hived/src/tools.rs`, `hived/src/mcp/**`, `docs/hosting.md`, `docs/cloud-sessions.md` (new), tests
- **Done when:**
  - The trial's results are written down
  - The public door serves only relay requests, to cloud keys, for their one project. A test walks every route
  - It is off unless turned on, and the dashboard shows when it is on
  - A cloud session claims, builds, pushes and hands in a task, and can fetch actions meant for it

## Decisions for you
Each stands on its own. The first option is the one recommended.

1. **Should hive be built this way, with one hosted hived that the local ones pass work to?** Yes: S1 goes on the board. No: say what to change; nothing is built.
2. **Where will the shared hived run?** Needed before trying S1.
   - A small server at home that is always on: works while your PC is off.
   - Your main PC: nothing new to run, but the board is away whenever the PC is.
3. **How will machines outside the house reach it?** Needed before S1.
   - Through a private network such as WireGuard: nothing is exposed.
   - Not at all, home network only: simplest, no use when travelling.
4. **May shared projects push their unfinished task branches to the project's git remote?** Needed before S4.
   - Yes: another machine can merge them. On a public repo, anyone can read them.
   - Yes, but only for private repos: a public project can share its board, and each branch has to be merged on the machine that built it.
   - No: the same limit for every project.
5. **May hive push `main` after each merge on a shared project?** Needed before S4. Yes: other machines get the work at once. No: a merged task isn't `done` until you push it.
6. **Should Anthropic's cloud sessions be able to work on shared projects?** Needed before S7.
   - Not now: nothing is reachable from the internet, and S7 stays off the board.
   - Yes, through the narrow public door: one address on the internet that can only reach one project's board.
7. **May the panel's buttons act as you on a shared project?** Needed before S3.
   - No: they open the dashboard. Sessions on your PC can't approve their own merges.
   - Yes: handier, but any session on that PC could then act as you.
8. **Will anyone but you use it?** Yes: S6 is built as described. No: S6 shrinks to conveyor on shared projects.

## Left out on purpose
- **A second server, or automatic failover.** Restoring a backup is enough at this size.
- **Working on two boards and merging them.** One board, or wait.
- **Passwords, sign-in with other services, passkeys.** One-time codes do for a few people.
- **A hosted service run by hive**, with many unrelated users on one server.
- **Running checks on the server.** It has no code and no git access, and so nothing to steal there but the board.
- **Starting a session on another machine from afar.** Its own starter does it.
- **Fine-grained permissions** beyond owner, member and a machine's projects.
- **A hived image on a public registry.** Build it from the repo until there is a reason.
