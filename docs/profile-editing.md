# Profile editing and history

A session's agent can save what it learned into the profile (configuration) it was started
with, so later sessions using that profile get it: a new skill, a fix to a skill, a project
rule in the instructions, an MCP server, a fact to remember (memory). Every change of a profile, from an agent or from the
profiles page, is kept as a version the user can go back to.

## Storage (`meninx-core/src/configuration.rs`, `profile_history.rs`)

```text
configurations.json                 the slugs, in order: {"configurations":[{"slug":"default"}]}
configurations/<slug>/              one folder per profile, a git repository of its own
  profile.json                      name, created_at, default_repos, disabled_skills
  instructions.md                   the instructions (text as saved)
  mcp/<name>.json                   one MCP server: {"command": "...", "args": [...], "env": [["K", "v"]]}
  skills/<name>/SKILL.md ...        one skill (`skill.rs`)
  memory/<name>.md                  one memory topic (`memory.rs`, see "Memory")
  hooks/<file...>                   a bot profile's signal hook: what its command runs (`docs/bots.md`, "Hook")
secrets/<slug>.env                  the profile's secrets (`secrets.rs`, see "Secrets"): not in its folder, sealed
secrets/_common.ssh                 SSH passwords of this PC (see "SSH passwords"), sealed
secrets/.key                        the secrets' key where no OS store keeps it (see "Encryption")
configurations/_common/             the common profile (공용, see "Common profile"): not in configurations.json
```

- One file per item, so edits of different items never touch the same file. MCP servers are
  listed by name (their files' order); names must be unique ignoring case (one file each).
- Older `configurations.json` files held the profiles whole: `ConfigurationStore::open` moves
  each into its folder (an entry without a `profile.json` in its folder is read the old way).
  `migrate_profiles` still writes the old shape; it is moved on the next open.
- **History**: every change is one commit in the profile's folder (`git add -A`, author
  `Meninx <meninx@localhost>`, `--no-verify --no-gpg-sign`: an internal store, not the user's
  repository). The summary line is the agent's reason or a fixed English text; trailers keep
  who made it: `Meninx-Source: ui | agent | restore | import`, `Meninx-Session: <id>`,
  `Meninx-Session-Title: <title>`. A folder without `.git` gets `git init` and a first change
  (`import`) on open. Git never runs in a folder without its own `.git` (it would act on an
  enclosing repository). History is best effort: without git, profiles still work (a warning
  is logged).
- Restore (`profile_history::restore`): `git read-tree -u --reset <id>` (the folder becomes that
  version; files added since are removed), committed as a new change (`restore`). The store
  then reads the profile again.
- MCP `env` values are committed with the rest. The repositories are local only (no remote);
  they hold what `configurations.json` held before. Secrets a session needs go in the secret
  store instead (see "Secrets").

## Agent tools (`meninx-server/src/service/profile.rs`)

Both act on the session's own profile (`Session::configuration`).

- `meninx_profile_get {path?}`: without `path` the profile's name, the instructions text and its
  revision, the skills (name, title, description, enabled), the MCP server names, the memory
  topics (`path`, `description`, read from the folder now) and every editable file with its revision (`rev`) and size. With `path` that file's text and `rev`.
  `profile.json` is not offered (name and switches are the user's).
- `meninx_profile_edit {reason, ops: [...]}`: applied at once, no approval. `reason` (one line) is
  shown to the user and kept as the change's summary. Operations (`profile_files.rs`):

  | `op` | fields | applies when |
  |---|---|---|
  | `patch` | `path`, `old`, `new` | `old` occurs exactly once in the file now |
  | `write` | `path`, `content`, `rev?` | no `rev`: the file does not exist (create); `rev`: the file's revision is `rev` |
  | `delete` | `path`, `rev` | the file's revision is `rev`; `skills/<name>` deletes the whole skill (`rev` of its `SKILL.md`) |

  Paths: `instructions.md`, `mcp/<name>.json`, `skills/<name>/<file...>`, `memory/<name>.md`, `hooks/<file...>` (at most four parts; a changed hook does not run until the user allows it again)
  (lowercase skill and memory names, no hidden or `..` parts). One operation per file per call;
  at most 50 operations; files up to 256 KiB. The end state must be valid: an MCP file parses
  and has a command, a skill folder that keeps files has a `SKILL.md`, a memory file has front
  matter with a `description` and is at most 16 KiB, `instructions.md` is never deleted.

### The profile is the only place for an agent's setup

Meninx launches the agent CLI with the profile's MCP servers, skills and instructions; the CLI's
own config (`claude mcp add`, `~/.claude.json`, a project `.mcp.json`, `~/.codex/config.toml`)
is outside Meninx: Meninx neither shows nor manages it, it reaches only that CLI, and it also reaches
the CLI when it runs outside Meninx. So the bridge instructions (`bridge.rs::INSTRUCTIONS`) and
both tool descriptions tell the agent to add, change or remove an MCP server, a skill or a
standing instruction only through `meninx_profile_edit`, never with the CLI's commands or files,
and to say so and ask when the profile cannot hold what is asked. The instructions used to
offer the profile only for "something future sessions should know", and an agent asked to add
an MCP server ran `claude mcp add --scope user` instead (2026-11-25).

A profile's MCP server is a local (stdio) program (`McpServer`: command, args, env). A remote
(HTTP) server is reached through a local proxy, e.g.
`{"command": "npx", "args": ["-y", "mcp-remote", "https://host/mcp/", "--header", "Authorization:${AUTH}"], "env": [["AUTH", "Bearer <token>"]]}`
(the value goes in `env` so no space sits inside an argument). Native remote servers (url +
headers in `mcp/<name>.json`, mapped to each CLI's own format) are a to-do.

### Memory (`meninx-core/src/memory.rs`)

What a session learned that later sessions of the profile need (a server and where its login is
kept, a deploy procedure, a preference) is the profile's memory: `memory/<name>.md`, one topic
per file, front matter `name` and a one-line `description`, then the facts. It is a part of the
profile like the others, changed only through `meninx_profile_edit`, so it gets the same checks,
history and undo, and the copies in session folders never become a second source.

- **No index file.** The index is built from the files' `description` lines when a session
  starts (`ConfigurationStore::refresh` -> `Configuration::memory`), so sessions saving
  different topics never touch the same file; only two edits of one topic can conflict, and the
  checks above handle that.
- **Loading.** `meninx_agents::assemble` puts the index (`memory::index_text`, at most 8 KiB,
  then "... N more") into the instructions after the profile's text and before the bridge's,
  only when the session has the bridge (the agent reads a topic with `meninx_profile_get`).
  It is a snapshot of the start, like the rest of the instructions (and keeps the prompt
  cache): a running agent sees later changes in `meninx_profile_get`, other sessions on their
  next start. Topic bodies are never copied into the session folder.
- **The CLIs' own memories are off** in Meninx sessions (`meninx-agents`): Claude Code
  `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`, Codex `-c features.memories=false`. Claude's auto
  memory is keyed to the project, and a session folder is a new non-git folder each time: an
  agent asked to remember a server's login wrote it there, and no later session saw it
  (2026-11-30). The bridge instructions name the profile's memory as the only one.
- **No secret values.** The files are committed: a secret goes into the secret store and
  memory names its variable (bridge instructions).
- **After a memory-only edit** no session folder is regenerated (nothing there holds memory)
  and the app's notice is quiet (세션이 “…” 프로필 메모리에 기록했어요: in the list, no toast,
  no badge).

Patterns taken from other agents: a small index always loaded and topic files read on demand
(Claude Code's `MEMORY.md`), bounded size that makes the agent condense (Hermes Agent's
`MEMORY.md` / `USER.md` caps), memory curated by the agent through a narrow edit tool
(Hermes's `memory` add / patch / remove) and frozen for the session (Hermes), one home folder per
agent profile (`HERMES_HOME`, `CODEX_HOME`), secrets in a separate `.env` (Hermes, OpenClaw).

### Secrets (`meninx-core/src/secrets.rs`)

Passwords, tokens and keys the profile's sessions need: `<data>/secrets/<slug>.env`
(`NAME=v2:<sealed value>` lines, see "Encryption", written by Meninx only, through a temporary file), outside the profile's
folder, so they are never committed, restored, copied into a session folder or shown by
`meninx_profile_get`. Deleting the profile deletes the file.

- **Into sessions**: `meninx_agents::assemble` sets every secret in the agent's environment,
  for every provider including plain shells (`SessionInput::with_secrets`, read by the server
  at each launch), and only their names go into the instructions ("## Profile secrets": use
  `$NAME`, never print the value or write it anywhere). Meninx's own variables are set later
  and win; names it uses are refused anyway.
- **Names**: an environment variable every shell can use (`[A-Za-z_][A-Za-z0-9_]*`, at most
  128), not `PATH`, `HOME`, `TERM`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, ... nor `MENINX_*` /
  `CLAUDE_CODE_*`. Values: one line, at most 32 KiB; at most 200 per profile.
- **`meninx_profile_secret {action, ...}`** (`service/profile.rs`; values never returned):

  | `action` | fields | does |
  |---|---|---|
  | `list` (default) | | the names |
  | `import` | `file` (absolute), `keys: [{key, name?}]` | copies values from the user's env file (`KEY=value`, `export`, quotes, `#` comments; the last of a repeated key) without the agent reading them; `name` renames a key that is no valid name (`249_PASSWORD` -> `SERVER_249_PASSWORD`). All keys or none |
  | `set` | `name`, `value` | for a value the user typed to the agent anyway |
  | `delete` | `name` | |

  Every change is audited with the names only (`profile.secret <slug>: ...`); an agent's is
  shown to the user (`Notify::ConfigurationEdited`, no files), then `ConfigurationsChanged`.
  Writers (tool and page, `service/profile.rs::secret_change`) are serialized by the
  configuration store's lock. Running sessions get a change on their next start.
- **MCP servers**: `${secret:NAME}` in a server's `args` or `env` values is filled in from the
  secrets at launch (`meninx_agents::resolve_secret_refs`), so the committed `mcp/<name>.json`
  holds only the name; other `${...}` stay as written (e.g. for `mcp-remote`'s own `${AUTH}`).
  A server that refers to a missing secret is left out with a session note naming the server
  and the secret. The filled-in values reach only the generated launch (`<scratch>/mcp.json`,
  Codex `-c mcp_servers...`), as `env` values did before.
- **Profiles page** (`meninx-app/src/profile_secrets_ui.rs`, section 비밀값 / Secrets after MCP):
  the names with 바꾸기 (fills the name field) and 삭제 (inline confirm), a name + masked value
  row with 저장, and 가져오기: an env file path on the server's machine, the key, the name to
  save as. Applies at once (not with the page's 저장); refusals show under the section
  (`invalid-secret-name`, `reserved-secret-name`, `invalid-secret-value`, `too-many-secrets`,
  `secret-key-missing`, `secret-not-found`, `secret-io`). App script: `MENINX_APP_SCRIPT_ONLY=secrets`.
- Why an import: an agent that read the user's `.env` to remember a server's login printed a
  password whose name starts with a digit, which its own masking regex missed (2026-11-30).
  With the import the value goes from the file to the store inside Meninx.

### Encryption (`meninx-core/src/secret_crypt.rs`)

Every value in a secrets file is sealed: XChaCha20-Poly1305 with a random 24-byte nonce and the
entry's key (the secret's name; `who\tprompt` for an SSH password) as associated data, written
`v2:<base64(nonce || ciphertext)>`. One 32-byte key per secrets folder (per data dir):

- **Where**: the OS credential store (`keyring`: Windows Credential Manager, macOS Keychain;
  service `meninx`, account `secrets-key:<first 8 bytes of SHA-256 of the folder path>`), else
  `<data>/secrets/.key` (base64; `0600` on Unix). Linux always uses the file (no Secret Service
  in the static remote builds or on headless hosts); so does a Windows logon that cannot reach
  the Credential Manager (e.g. a daemon started over an SSH key logon). A `.key` file, once
  there, wins: the key never moves.
- **Never replaced**: while some file of the folder holds a sealed value, a missing or unreachable
  key is an error (reading the secrets fails, sessions start without them, logged), never a new
  key that would lose them.
- **Older files**: plain `NAME=value` lines are read as they are and the file is sealed the next
  time it is read or written.
- **What it protects**: the files (copies, backups, a stray `cat`). Not the values from
  programs of the same OS user (they can ask the OS store too); sessions get the values they
  need as environment variables anyway.
- Tests use the file key (`cfg(test)`); `MENINX_SECRETS_KEY_FILE=1` turns the OS store off for a
  daemon.

### Common profile (공용)

Instructions, skills, MCP servers and secrets for every session of every profile of a server
(each server has its own: Local's lives on this PC, a remote server's there).

- **Storage**: slug `_common` (`COMMON_CONFIGURATION`; never a valid slug of an ordinary
  profile), a profile folder with its history like any other, `secrets/_common.env`. Never in
  `configurations.json` / `configuration.list`: `configuration.common` gives it
  (`ConfigurationInfo::common`). Made on the first open; never deleted; never a session's
  profile (`session.create` refuses it). Its name, default repos, work mode and bot settings stay
  fixed; it is edited with the usual requests by its slug (`configuration.update`, `skill.*`,
  `secret.*`, history and restore).
- **Layering** (`Configuration::layered_on`, `ConfigurationStore::layered`, used by the launch):
  the common instructions first, then the profile's (a blank line between); skills and MCP
  servers of both, the profile's winning on the same skill folder name / MCP name (ignoring
  case); secrets of both, the profile's winning on the same name. Memory and renderers stay the
  profile's. A session without a profile (프로필 없음) gets nothing of it.
- **After a change**: `configuration_changed(_common)` regenerates the root files of every
  workspace session that has a profile.
- **Agents**: `meninx_profile_get` shows what the common profile adds (`common_profile`:
  whether it has instructions, its skill and MCP names); only the user changes it.
- **Profiles page**: a 공용 row above the profiles; its page has 지침, 스킬, MCP 서버, 비밀값 and
  변경 이력 (no name, 기본 작업, delete). SSH passwords are not a profile matter (never given
  to sessions): they are shown in 설정 → 서버 (below).

### SSH passwords

What ssh asks when Meninx connects (a password, a key passphrase), saved per server so it is
answered without asking: Local's by the app when it connects to servers (`docs/ssh-askpass.md`),
every server's by its daemon for its 원격(SSH) sessions (`docs/ssh-workspace.md`). Kept in
`secrets/_common.ssh` beside the common profile's secrets (the same sealing key), sealed, never given to sessions as environment variables and
never listed by `secret.list` or `meninx_profile_secret`.

- An entry is `(who, prompt key)`: the account ssh reaches, `ssh user@hostname` (`:port`
  unless 22) as `ssh -G` resolves the connection's host (`meninx_proto::askpass::ssh_account`;
  as given when ssh cannot resolve it, and for other connections), and the question's key, `*password` for every password question
  (`me@host's password:`), else ssh's text trimmed (`Enter passphrase for key '…':`). Lines are
  `base64url(who \t key)=v2:…`.
- **One key for saving and asking:** the daemon keys what it saves (`ssh_secret.set` / `.delete`)
  and what its broker asks (원격(SSH) folders) by the account, and the app's broker looks a
  connection up by it too, so a `~/.ssh/config` alias (`Host box`, `HostName 10.0.0.5`,
  `User me`) and `me@10.0.0.5` are one entry. Entries saved under another name (before this,
  or a config that changed) are re-keyed when the list is read (`secrets::ssh_rekey`).
- **Saved** from the askpass dialog (이 PC에 저장) or the server dialog (비밀번호 + 이 PC에 저장), through
  Local's daemon (`ssh_secret.set`); without 저장 the server dialog's password is only
  remembered until the app exits. The 새 세션 dialog's 원격(SSH) password goes to the session's
  server before it connects (찾아보기… or 만들기): `ssh_secret.set` with 저장, else
  `ssh_secret.keep` (the daemon's memory until it exits, protocol 38; forgotten when ssh refuses
  it). Typed per server and never logged.
- **Used** by the app's askpass broker: on every Local list refresh it gets the values
  (`ssh_secret.values`, asked of Local only) and answers matching questions; one that ssh asks
  again was wrong: the broker drops it and the app deletes it (`ssh_secret.delete`). The daemon
  answers its own ssh with `secrets::ssh_answer` (`docs/ssh-workspace.md`).
- **Shown** in 설정 → 서버 (SSH 비밀번호, the shown server's list: connection, 비밀번호 or the
  passphrase question, 삭제, and a row to add one). Other servers list names only
  (`ssh_secret.list`); values go to the app only from Local (`ssh_secret.values`).

### Concurrency

Several sessions may use one profile and edit it at the same time. Edits are **optimistic**:
nothing is locked while an agent reads and thinks. The check happens when the edit is applied,
under the configuration store's mutex, so check and write are one step and two edits never
interleave.

- A patch carries its own base: the exact text it replaces. If another session changed that
  text in between, the patch no longer finds it and is refused; a patch elsewhere in the same
  file still applies.
- A whole-file write or delete names the revision it was based on (`rev` = FNV-1a 64 of the
  bytes, 16 hex digits; compares versions of one file, not a security hash).
- A refused call applies nothing (all operations or none) and tells the agent why, with the
  file's current text and revision for `Stale` / `NoMatch`: the agent re-applies its change to
  that text and calls again. Nobody arbitrates: the agent that made the change redoes it, the
  user can undo anything from the history.
- A whole-profile lock (an "edit mode" other sessions wait for) was considered and rejected:
  locks left behind by ended sessions, agents waiting while another one thinks, and unrelated
  edits serialized, for a case that is rare (profile edits are few) and that the check above
  already handles.
- The profiles page still saves the whole profile (`configuration.update`, last writer wins).
  It shows a newer saved version at once when nothing is edited there; with unsaved edits it
  keeps them and marks the profile 다른 곳에서 바뀜 / Changed elsewhere (saving overwrites the
  other change, 되돌리기 loads it). Both versions stay in the history.

### After an edit

- The change is a commit (`agent`, with the session's id and title and the reason), audited
  (`profile.edit <slug>: <files>`).
- `configuration_changed`: workspace sessions using the profile get their root files (copied
  skills, guidance) regenerated; agents see the rest (instructions, MCP, memory index) on their
  next start. Not after an edit of memory files only (only `ConfigurationsChanged`).
- `Notify::ConfigurationsChanged`, then `Notify::ConfigurationEdited {slug, name, session,
  session_title, summary, files}`: the app shows a notice (세션이 “…” 프로필을 바꿨어요).

## Protocol

| Request | Response |
|---|---|
| `configuration.history { slug, limit }` | `ConfigurationHistory(Vec<ConfigurationChange { id, time, source, summary, session, session_title, files }>)`, newest first (limit 1..=500) |
| `configuration.restore { slug, id }` | `Configuration` (the restored profile) |
| `secret.list { slug }` | `SecretNames(Vec<String>)` (sorted; values never sent) |
| `secret.set { slug, name, value }` / `secret.import { slug, file, keys: [(key, name)] }` / `secret.delete { slug, name }` | `SecretNames` after the change |

| `configuration.common` | `Configuration` (the common profile) |
| `ssh_secret.list` | `SshSecrets(Vec<(who, prompt key)>)` |
| `ssh_secret.values` | `SshSecretValues(Vec<(who, prompt key, value)>)` (the app's broker; Local only) |
| `ssh_secret.set { who, prompt, value }` / `ssh_secret.delete { who, prompt? }` | `SshSecrets` after the change |

`PROTO_VERSION` 24 added the `secret.*` requests; 37 the common profile and `ssh_secret.*`.

## UI (`meninx-app/src/profile_history_ui.rs`)

The profiles page has a 변경 이력 / Change history section: the last 30 changes (who: 세션 “title”,
프로필 화면, 이전 버전으로 되돌림, 기록 시작; when; an agent's reason; the changed files). Every row
but the newest has 이 버전으로 with an inline confirm. The list reloads when the page or the
picked profile changes and on every configuration change.

## Not done yet

- Approval before an agent's edit applies (e.g. only for deletes or whole-file rewrites):
  proposals were discussed and left out; history + undo is the safety net.
- Item locks (`lock` a skill or instruction against agent edits).
- Diff view of a change in the history (only the changed file names are shown).
- Plain MCP `env` values are still committed as typed: the page does not warn when a value
  looks like a token instead of a `${secret:NAME}` reference.
- A memory view on the profiles page (memory files show up in the history only).
