# Meninx UI strings: English (reference and fallback locale).
#
# Rules (see AGENTS.md):
# - Every message here must exist in every other locale with the same variables;
#   the build fails otherwise.
# - A variable is an i64 parameter of the generated tr:: function when it is used as a
#   plural selector or in NUMBER(); otherwise it is &str.
# - No message references ({ other-message }); keep messages self-contained.

# The language's name in itself (reserved; shown in the language picker).
language-name = English

## Navigation rail (left edge: pages and the server status)

nav-work = Work
nav-agents = Agents
nav-configurations = Profiles
nav-repos = Repos
nav-widgets = Widgets
sessions-hide = Hide session list
sessions-show = Show session list
rail-server = Server: { $target } · { $state }
rail-server-version = Server: { $target } · { $state } · { $version }
conn-state-connecting = connecting
conn-state-connected = connected
conn-state-reconnecting = reconnecting
conn-state-disconnected = disconnected

## Sidebar

settings = Settings
sessions-label = Sessions
new-session = New session
no-sessions = No sessions yet. Click + to start one.
bots-label = Bots
no-bots = No bots yet. A bot works across every session's workspace.
bot-scope-note = A bot has no workspace of its own: it works in the folder that holds every session's workspace. It reads them all, messages the other sessions and starts worker sessions; writing into a session's folder asks you first.
profile-kind-label = Kind
profile-kind-plain = Profile
profile-kind-bot = Bot
profile-kind-plain-note = A profile gives sessions their instructions, skills and MCP servers.
profiles-group-plain = Profiles
bot-badge = Bot
bot-state-idle = Not started
bot-state-running = Running
bot-state-stopped = Stopped
bot-start = ▶ Start bot
bot-open = Open conversation →
bot-banner = Write what this bot does and save, then start the bot.
bot-settings = Bot settings
bot-section = Bot
bot-avatar-label = Avatar
bot-avatar-change = Change
bot-avatar-search = Find an icon (e.g. bug, review)
bot-avatar-none = No icon matches.
bot-job-section = What it does
bot-job-note = Who this bot is and what it does, in your words. The bot gets it every time it starts; it can also keep it up to date itself (meninx_profile_edit).
bot-run-section = Run
bot-run-note = A changed agent or account applies from the next start (a new conversation).
bot-autostart = Start again when the app opens
bot-policy-section = Permissions
bot-policy-note = Writing in another session's workspace. The bot's own folder is always free.
bot-policy-read-only = Read only
bot-policy-ask = Ask every time
bot-policy-allow = Allow without asking
bot-automation-section = Automation
bot-automation-note = Meninx wakes the bot by itself while it runs. What happens during its turn is told together afterwards.
bot-signals-label = Wake when
bot-trigger-add = Add a trigger
bot-triggers-empty = None yet: the bot only moves when you talk to it.
bot-trigger-remove = Remove
bot-hook-none = No hook: the bot is told every signal.
bot-hook-change = Other file
bot-hook-off = Remove the hook
bot-hook-type = Edit the command
bot-hook-help = Hook input and output
bot-hook-help-title = What a hook reads and writes
bot-hook-help-when-title = When it runs
bot-hook-help-when = When something matching the wake triggers happens. What happens while the bot is answering is collected and handed over in one run. One run at a time, and each must end within 10 seconds. With "Also run it every minute" it also runs every minute without events (tick is true, events is empty). Waking regularly and every day at a time wake the bot directly, without the hook.
bot-hook-help-input-title = Input: standard input
bot-hook-help-input = One UTF-8 JSON object on standard input. An event's index is how the output points at it. Its text is what the bot is told when the hook adds no words of its own. sessions are the sessions the bot may hear of, with their state as last seen.
bot-hook-help-types = Values of events[].type:
bot-hook-help-output-title = Output: standard output
bot-hook-help-output = Exit with code 0 and write one UTF-8 JSON object on standard output. deliver holds what the bot is told.
bot-hook-help-case-all = Tells every event in Meninx's words.
bot-hook-help-case-pick = Tells only the events with index 0 and 2 and drops the rest.
bot-hook-help-case-text = Tells event 2 in the hook's words instead.
bot-hook-help-case-line = Sends the bot a line about no event.
bot-hook-help-case-none = Tells nothing: the bot is not woken. No output at all does the same.
bot-hook-help-limits = They can be mixed (e.g. [0, "a note"]). Texts are at most 4000 characters, control characters are removed, and at most 20 lines of the hook's own per run. While the bot is answering, what is told waits until it is done.
bot-hook-help-fail-title = When it fails
bot-hook-help-fail = A hook that exits with another code, takes longer than 10 seconds, writes something that is not such JSON, or is not allowed decides nothing: the bot is told every event of that run in Meninx's words. The last error shows on this page.
bot-hook-help-env-title = Environment and folders
bot-hook-help-env = It runs in the profile's hooks folder. MENINX_HOOK_STATE: a folder for the hook's own files (counters, logs, what it has seen); write there, since writing into the hooks folder ends its approval. MENINX_BOT_SESSION: the bot's session ID. MENINX_PROFILE: the profile's name. The profile's secrets are set too (a webhook URL, a token). Python runs in UTF-8 mode.
bot-hook-help-example-title = Example (Python)
bot-hook-type-done = Done
bot-signal-answer-done = A session finished its answer
bot-signal-needs-input = A session waits for you (a permission or a question)
bot-signal-exited = A session ended by itself
bot-signal-pr = A pull request was opened, merged or closed, conflicts, got a review or comments, or its checks are done
bot-signal-git = Commits were pushed or merged, or a merge stopped at conflicts
bot-signal-terminals = A terminal of a session ended by itself
bot-signal-lifecycle = A session was created or deleted, or its worktrees are ready
bot-stuck-label = A session stays in one turn for
bot-stuck-minutes = { NUMBER($count) } min or longer
bot-stuck-hours = { NUMBER($count) } h or longer
bot-signal-scope-label = Sessions
bot-signal-scope-workers = Its workers only
bot-signal-scope-all = Every session
bot-schedule-label = Wake regularly
bot-daily-label = Wake every day at
bot-hook-label = Hook
bot-hook-note = A script of your own picks what the bot is told: it reads the signals as JSON on standard input and answers on standard output. Pick its file on the server; it is copied into the profile's hooks folder and run there.
bot-hook-placeholder = python on_signal.py
bot-hook-add = Pick file
bot-hook-files = Files: { $files }
bot-hook-tick = Also run it every minute
bot-hook-save-first = Save to see whether it is allowed.
bot-hook-dir = Hooks folder: { $path }
bot-hook-trusted = Allowed: it decides what the bot is told.
bot-hook-untrusted = Needs your approval. Until then it does not run and the bot is told every signal.
bot-hook-command-changed = Command: { $command }
bot-hook-file-changed = Changed: { $path }
bot-hook-file-added = Added: { $path }
bot-hook-file-removed = Removed: { $path }
bot-hook-trust = Allow
bot-hook-unreadable = The hooks folder cannot be read: { $detail }
bot-hook-error = Its last run failed, so the bot was told every signal: { $detail }
bot-schedule-off = Off
bot-schedule-minutes = Every { NUMBER($count) } min
bot-schedule-hours = Every { NUMBER($count) } h
session-title-placeholder = Session title
restart = Restart
rename = Rename
delete = Delete

## Session status

status-stopped = stopped
status-starting = starting
status-running = running
status-exited = exited
status-exited-code = exited ({ $code })
status-failed = failed

## Agent kinds


## Centre

no-session-selected = No session selected
process-exited = Process exited
process-exited-code = Process exited with code { $code }
session-start-failed = The session could not be started
session-stopped = Session stopped
start-agent = Start { $agent }

## Detail area

show-detail = Show detail
hide-detail = Hide detail
show-side = Show changes panel
hide-side = Hide changes panel
detail-toggle = Detail area
composer-placeholder = Message (Enter to send, Shift+Enter for a new line, ↑ for earlier ones)
composer-send-tip = Send (Enter): paste into the terminal and press Enter
attach-to-input = Attach to input
attach-no-folder-remote = A folder cannot be sent to a remote server; drop its files instead.
web-back = Back
web-forward = Forward
web-reload = Reload
devtools-toggle = Developer tools (F12)
devtools-place = Where developer tools open
devtools-title = Developer tools
devtools-dock-bottom = Dock below
devtools-dock-right = Dock right
devtools-dock-window = Open in a separate window
devtools-close = Close developer tools
url-placeholder = Enter a URL
no-session = No session

## Detail window (the detail area in a window of its own, like Hermes Desk's region window)

detail-grip = Drag to move all of these tabs to another window
detail-drag-window = Window { $n }
detail-drag-many = { $count ->
    [one] { $name }
   *[other] { $name } and others ({ $count } items)
}
detail-drag-new-window = Into a new window
detail-drag-new-window-many = { $count ->
    [one] 1 item into a new window
   *[other] { $count } items into a new window
}
detail-drag-reorder = Reorder
detail-drag-to-app = Into the app window
detail-drag-to-window = Into window { $n }
detail-drag-nowhere = Drop it on a detail area
detail-drop-here-app = Drop to show it in the app window
detail-drop-here-window = Drop to show it in window { $n }
detail-drop-strip = Drop here to show it in the app window
detail-menu-tip = Detail windows
detail-menu-main = App window's detail pane
detail-menu-empty = empty
detail-menu-window = Window { $n }
detail-menu-count = { $count ->
    [one] 1 item
   *[other] { $count } items
}
detail-menu-hidden-count = { $count ->
    [one] 1 item · hidden
   *[other] { $count } items · hidden
}
detail-menu-show-all = Show all
detail-menu-merge-all = Merge every window into the app
item-move-new-window = Move to a new window
item-move-to-app = Move to the app window
item-move-to-window = Move to window { $n }
detail-window-title = Detail · { $session }
detail-window-title-idle = Detail
detail-window-pin = Always show above the app window
detail-window-unpin = Unpin (no longer shown above the app)
detail-window-merge = Merge into app
detail-window-merge-tip = Merge into the app window
detail-window-closed-others = { $count ->
    [one] A tab of another session went back to the app window too
   *[other] { $count } tabs of other sessions went back to the app window too
}
window-minimize = Minimize
window-maximize = Maximize
window-restore = Restore Down
rail-settings = Open items settings
rail-side = Tab position
rail-left = Left
rail-right = Right
close-all = Close all tabs
close-all-tip = Closes every tab opened from Changes, History and Explore (the web page stays)
close-idle = Close idle items
close-idle-tip = Closes saved files, changes and commits; files with unsaved edits stay
close-others = Close other items
close-many-title = Unsaved changes
close-many-body = These files have unsaved edits. Closing them discards the edits.
close-many-discard = Discard and close
close-many-save = Save and close
open-items-none = None
item-copy-path = Copy path
item-copy-rel = Copy relative path
item-reveal-windows = Show in Windows Explorer
item-reveal-finder = Reveal in Finder
item-reveal-files = Show in the file manager
item-open-vscode = Open in VS Code
item-copy-sha = Copy commit SHA
item-copy-subject = Copy commit subject
item-copy-url = Copy address
item-open-external = Open in external browser
item-copied-path = Path copied
item-copied-rel = Relative path copied
item-copied-sha = Commit SHA copied
item-copied-subject = Commit subject copied
item-copied-url = Address copied
item-reveal-os-failed = Could not open the file explorer: { $error }
item-vscode-failed = Could not open VS Code: { $error }
item-external-failed = Could not open the external browser: { $error }
chg-filter = Filter
explore-settings = File search settings
explore-hide-ignored = Hide gitignored files
explore-hide-ignored-tip = When checked, files and folders matched by .gitignore are left out of the results
explore-more = { $count ->
    [one] 1 more. Narrow the search.
   *[other] { $count } more. Narrow the search.
}
foot-update-branch = Update branch
foot-update-branch-hint = Brings the base branch's new commits into the PR branch on GitHub
foot-branch-updating = Updating the branch
foot-update-branch-failed = Branch update refused: { $error }
badge-checking = Checking
badge-failed = Check failed
badge-none = No changes
badge-none-tip = Nothing to commit, push or merge
badge-dirty = Commit needed
badge-ahead = Push needed
badge-publish = Publish needed
badge-ahead-tip = { $count ->
    [one] 1 commit not on the remote yet
   *[other] { $count } commits not on the remote yet
}
badge-pr = PR open
badge-pr-conflict = PR conflict
badge-unmerged = Has commits
badge-unmerged-tip = { $count ->
    [one] 1 commit not merged into the parent or base branch yet
   *[other] { $count } commits not merged into the parent or base branch yet
}
badge-merged = Merged
badge-merged-tip = Merged into the base branch (on the remote)
badge-merged-local-tip = Merged into the local base branch · not on the remote yet
badge-in-parent = Merged to parent
badge-in-parent-tip = Merged into the parent session's branch · not in the base branch yet
badge-pr-merged = PR merged
badge-pr-merged-tip = The PR was merged on GitHub · git does not see this branch's commits in the base branch (a squash merge, or not fetched yet)
badge-repo-ahead = { $count ->
    [one] 1 commit to push
   *[other] { $count } commits to push
}
badge-repo-publish = { $count ->
    [one] 1 commit to publish
   *[other] { $count } commits to publish
}
badge-repo-unmerged = { $count ->
    [one] 1 unmerged commit
   *[other] { $count } unmerged commits
}
badge-repo-merged-local = Only in the local base branch
badge-repo-in-parent = Not in the base branch yet
badge-repo-pr-merged = Squash merge, or not fetched yet
badge-base-gone = Base deleted
badge-base-gone-tip = Base branch deleted on the remote: { $base } · change the session's base branch
badge-repo-base-gone = Deleted on the remote: { $base } · change the base branch
badge-repo-base-gone-in = Deleted on the remote: { $base } · all commits are already in { $default }
branch-refresh-tooltip = Check every session's status again
group-terminal = Terminal
browser-new-tab = New tab
browser-route-tip-server = This page went through the server “{ $server }”.
browser-route-tip-local = This page opened from this PC's network. Click to change.
browser-route-title = Route for { $host }
browser-route-loopback = localhost always goes to the server “{ $server }”.
browser-route-note = A tab of the server “{ $server }”. localhost always goes to the server.
browser-route-server = Open through the server “{ $server }”
browser-route-server-hint = For intranet hosts, the server's DNS and IP
browser-route-local = Open from this PC
browser-route-local-hint = This PC's internet (default)
browser-route-banner = { $host } could not be opened from this PC. It may open through the server “{ $server }”.
browser-route-banner-open = Open through the server
server-browser = Browser routes
server-browser-hint = In this server's tabs these addresses open through the server; others open from this PC.
server-browser-always = always
server-browser-placeholder = jenkins.corp, *.corp, 10.0.0.0/8
server-browser-all = Send every address through the server
server-browser-all-hint = Can be slower, and sites do not open when the server has no internet.
route-host-empty = Type an address.
route-host-everything = For every address, use the switch below.
route-host-invalid = Use a host name, *.name, an IP or a range such as 10.0.0.0/8.
route-host-loopback = localhost always goes to the server already.
route-host-duplicate = It is already in the list.
bookmark-add = Add to bookmarks
bookmark-remove = Remove from bookmarks
bookmark-rename = Rename
new-scope-session = This session
new-scope-global = Shared
new-scope-session-hint = Belongs to this session. Closed when the session is deleted.
new-scope-global-hint = Opens without a session. Stays when you switch or delete sessions.
new-web = Web
new-web-open = Open web page
new-widgets = Widgets
widget-grant-note = Its page can then call them by itself. A widget written by the agent runs with your permissions in Meninx.
new-web-placeholder = Address or search (e.g. localhost:5173)
uterm-in-home = Home folder
uterm-pick-folder = Choose folder…
uterm-start-in = Start in
uterm-default-shell = Default shell
uterm-make-default = Make default
uterm-open-admin = Open as administrator (asks UAC)
uterm-admin-setup = Needs gsudo or Windows sudo (Inline) to open as administrator
uterm-admin = Admin
pick-term-title = Terminal start folder
pick-skill-title = Import a skill folder
pick-hook-title = Pick the hook file
pick-hook-note = Files on the server. Double-click a folder to open it, a file to pick it. The file is copied into the profile's hooks folder and becomes the hook's command.
pick-hook-select = Pick this file
new-running-servers = { $count ->
    [one] Running server · 1
   *[other] Running servers · { $count }
}
new-running-servers-remote = Ports of the server ({ $server }): this PC opens them only through a port forward.
global-item-tip = Shared (no session · stays when the session is deleted)
common-current = current
common-pin = Pin as a common tab (shown in every session)
common-unpin = Unpin (back to this session)
new-item = New
new-item-tip = Open new (terminal · web page · Alt+click: shared)
uterm-new-title = Terminal
uterm-in-session = Terminal · session folder
uterm-running = Running
uterm-done = Exited
uterm-failed = Exited (code { $code })
uterm-stop = Stop
uterm-rerun = Run again
uterm-remove = Remove from list
uterm-stop-remove = Stop and remove from list
uterm-copy-command = Copy command
err-uterm-no-shell = No shell was found on the server.
err-uterm-admin-unavailable = “{ $shell }” cannot be opened as administrator: install gsudo or turn on Windows sudo in Inline mode.
err-uterm-not-found = The terminal is gone: { $id }
item-copied-command = Command copied
scripts-title = Scripts
scripts-refresh = Find again
scripts-search = Scripts · file name
scripts-run = Run
scripts-running = Running · show the terminal
scripts-search-toggle = Search
scripts-expand-all = Expand all
scripts-collapse-all = Collapse all
scripts-stack-expand = Expand all of { $label }
scripts-stack-collapse = Collapse all of { $label }
scripts-stack-files = { $count ->
    [one] { $count } file
   *[other] { $count } files
}
scripts-none = No scripts to run were found
scripts-no-match = No matching scripts
scripts-favorites = Favorites
scripts-favorite-add = Add to favorites
scripts-favorite-remove = Remove from favorites
rail-pin = Pin the tab list
rail-unpin = Unpin the tab list
rail-empty = No open items

## New-session dialog

agent-label = AGENT
title-label = TITLE (OPTIONAL)
title-placeholder = Defaults to agent · repo
cancel = Cancel
create = Create
creating = Creating…

## Delete dialog

delete-session-title = Delete session “{ $title }”?
delete-session-body = The process is stopped and the session is removed from the list.
delete-remove-worktree = Also remove its worktree (uncommitted changes are lost)
delete-branch = Also delete its branch (unpushed commits are lost; the base and main branches are kept)
deleting = Deleting…

## Settings dialog

language-label = LANGUAGE
language-system = System
save = Save
add = Add
close = Close

## Connection and server (sidebar footer, settings)

conn-connecting = Connecting to the server…
conn-connected = Connected · server { $version }
conn-reconnecting = Connection lost. Reconnecting…
conn-disconnected = Disconnected: { $detail }
old-server-title = Restart the server
old-server-body = The running server is from another Meninx build and speaks another protocol, so this app cannot connect to it. Restarting ends that server (its running sessions stop) and starts this app's server. Sessions are kept and can be started again.
old-server-note = Not connected: the running server is from another Meninx build. Restart it to connect.
old-server-confirm = Restart server
old-server-failed = Could not stop the server: { $error }
conn-retry = Reconnect
conn-closed = Connection closed.
conn-read-only = Not connected: the terminal is read-only.
conn-local = Local
server-label = SERVER
server-note = Sessions keep running in the background server when this window closes.
settings-tab-server = Server: { $name }
settings-tab-pc = This PC
settings-server-note = Kept on this server: the same from any PC connected to it. Pick another server in the title bar to see its settings.
settings-pc-note = Kept by the Meninx app on this PC: the same whichever server is shown.
stop-server = Stop
stop-server-confirm = Stop server
stop-server-title = Stop the server “{ $name }”?
stop-server-body = Every session (agents and shells) is stopped and the background server exits. Worktrees stay on disk.
stopping = Stopping…
stop-server-slow = The server is not answering. Force stop ends its process right away; sessions that are still running are cut off.
stop-server-force = Force stop

conn-target = Server: { $target }
ssh-host-placeholder = user@host
ssh-command-placeholder = Empty: the host's newest Meninx server (Linux or Windows)
server-env-override = MENINX_REMOTE={ $value } replaces the server list.
conn-off = Not connected (auto-connect is off).
server-state-off = not connected
server-state-stopped = stopped
server-start = Start
server-off-title = The { $server } server is off
server-off-body = Start the server to load its sessions.
server-off-start = Start server
conn-stopped = The server is off.
server-count-working = { NUMBER($n) } working
server-count-waiting = { NUMBER($n) } waiting
server-count-fresh = { NUMBER($n) } new
server-badge-tip = Other servers: { NUMBER($waiting) } waiting for you, { NUMBER($fresh) } new answers
server-count-asking = { NUMBER($n) } asking
server-badge-asking-tip = Other servers: { $n ->
    [one] { NUMBER($n) } question waits for your approval
   *[other] { NUMBER($n) } questions wait for your approval
}
server-tab-asking-tip = { $n ->
    [one] { NUMBER($n) } question waits for your approval
   *[other] { NUMBER($n) } questions wait for your approval
}
server-asking-toast = Server “{ $server }” asks for your approval ({ NUMBER($n) })
server-asking-switch = Switch
server-manage = Manage servers…
server-tab-badge-tip = { NUMBER($waiting) } waiting for you, { NUMBER($fresh) } new answers
server-menu-tip = Servers
server-add = Add server
server-edit = Edit
server-edit-title = Edit server
server-dialog-sub = Meninx runs the meninx-server there through the connection below.
server-via-label = Connection
conn-tailscale-label = Machine
conn-tailscale-hint = A name from tailscale status (Tailscale SSH: Linux and macOS hosts)
conn-wsl-label = Distribution
conn-wsl-hint = A name from wsl -l on this PC
conn-docker-label = Container
conn-docker-hint = A running container's name or id
conn-target-label = Target
conn-file-error = { $file }: { $why }
err-server-host = Enter the { $label } (no spaces).
err-connection-unknown = No connection “{ $id }” (built in or in connections/*.toml).
server-host-label = SSH host
server-host-hint = user@host, or a Host name from ~/.ssh/config
server-name-label = Name
server-name-hint = Shown in the title bar's server menu. Blank: the host.
server-advanced = Advanced (server command)
server-command-label = Server command
server-auto-connect-hint = Auto-connect: stay connected while another server is shown
server-password-label = Password (optional)
server-password-placeholder = Empty: a key, or asked when connecting
server-password-hint = Answers this host's password question. Without saving it is kept until Meninx closes.
server-password-save = Save the password on this PC (Settings → Server, SSH passwords, sealed)
server-test = Test connection
server-testing = Checking…
server-installing = Installing the server…
server-missing = No Meninx server on this server ({ $platform }).
server-no-build = This app has no Meninx server for { $platform }.
server-differs = An older build is installed ({ $version }). Updating installs this app's build beside it; a running server switches when it is idle.
server-newer = This server runs a newer build ({ $version }) that does not work with this app. Update this Meninx.
server-incompatible = The installed server ({ $version }) does not work with this app. Updating restarts it: its sessions stop.
server-stale-again = The older server (protocol { $proto }) started again right after the restart: an older Meninx app running on that host starts its own server. Update the Meninx on that host.
server-respawned = The older server (protocol { $proto }) started again right after the restart: an older Meninx app running on that PC starts its own server. Closing that app switches to the installed server (its window closes and its sessions stop; update it later).
server-stop-app = Close that Meninx
server-stale = The installed server ({ $version }) is up to date, but the running server is an older one (protocol { $proto }). Restarting starts the installed one: its sessions stop.
server-install = Install
server-update = Update
server-test-failed = Could not connect: { $detail }
server-auto-connect = Auto-connect
server-name-placeholder = Name (default: the host)
server-local-detail = This computer
server-list-note = Each server has its own sessions, repos, accounts and profiles. Pick the shown one in the title bar. Servers with auto-connect stay connected while another is shown.
err-ssh-host = Enter an SSH host such as user@host.
font-label = FONTS
font-ui = UI
font-code = Code
font-terminal = Terminal
font-default = Default ({ $name })
font-reset = Default
font-placeholder = Type or pick a font
font-restart-note = The UI font applies after the app restarts.
font-system = system
browser-mode-label = BROWSER
browser-mode-windowed = Windowed
browser-mode-offscreen = Classic (off-screen)
browser-mode-note = Windowed draws pages in windows of their own, like Chrome (drag and drop, select lists, dialogs, context menus). Trial feature. A change applies after the app restarts.
browser-mode-restart-note = The new browser mode applies after the app restarts.
browser-mode-env = Fixed by the environment variable MENINX_BROWSER_WINDOWED={ $value }.
on-close-label = WHEN THE WINDOW CLOSES
on-close-ask = Ask
on-close-keep = Keep agents running
on-close-stop = Stop agents and server
tab-place-label = WHERE NEW TABS OPEN
tab-place-note = Tabs you open from a tab area open in that area. These settings are for the rest: tabs opened from a side panel (changes, history, scripts), by an agent, a widget or another tab.
tab-place-beside = Open in the area of the tab that opened it
tab-place-beside-note = A page's new window or a widget's openBrowser opens where that tab is. Off: the settings below.
tab-place-browser = Browser
tab-place-canvas = Canvas
tab-place-widget = Widget
tab-place-terminal = Terminal
tab-place-changes = Changes / History
tab-place-kind-focused = Area where a tab of the same kind was last focused
tab-place-focused = Most recently focused area
tab-place-remember = Remember the last position
tab-place-widget-default = Follow the widget's setting
tab-place-no-raise = Don't bring windows forward
tab-place-no-raise-note = The tab shows in its area without bringing its window to the front or taking the keyboard.
tab-place-reveal = Show a hidden area again when none is shown
tab-place-reveal-note = A tab whose area is hidden opens in the most recently used area that is shown. With none shown: on, its area shows again; off, the tab waits there.
close-title = Agents are still running
close-body = { $count ->
    [one] 1 session is
   *[other] { $count } sessions are
} running on the local server.
close-keep = Keep agents running in the background
close-stop = Stop all agents and the server
close-remember = Don't ask again (change it in Settings)

## Errors shown by the app

err-web-view = Web view: { $detail }
err-session-flags-failed = Could not change the session
err-lists-failed = Could not load the lists from the server
err-force-stop-failed = Could not end the server process: { $detail }
err-choose-repo = Choose at least one repository.
err-server-missing = The server program was not found: { $detail }

## Errors from the server and the connection (meninx_proto::ProtoError ids)

err-bad-message = The server sent an invalid message: { $detail }
err-bad-request = The server does not support this request: { $method }
err-proto-version = Incompatible server (protocol { $server }; this app speaks { $client }).
err-not-handshaken = The connection was not set up correctly.
err-unauthorized = The server refused access.
err-session-running = Session { $id } is already running.
err-session-not-running = Session { $id } is not running.
err-spawn-failed = Could not start “{ $program }”: { $detail }
err-internal = Internal server error: { $detail }
err-message-too-large = The request is too large.
err-path-denied = Access to { $path } is not allowed.
err-disconnected = Not connected to the server.
err-timeout = The server did not answer in time.
err-connect-failed = Could not reach the server: { $detail }
err-net-refused = The server's connection to { $host }:{ $port } was refused.
err-net-unreachable = The server could not reach { $host }:{ $port }: { $detail }
err-net-timeout = The server's connection to { $host }:{ $port } timed out.
err-unknown = Server error { $id }: { $details }

## Errors from meninx-core (meninx_core::ErrorMessage)

err-io = { $action } { $path } failed: { $detail }
io-reading = Reading
io-writing = Writing
io-replacing = Replacing
io-creating-directory = Creating directory
io-renaming = Renaming
io-removing = Removing
err-json = Invalid JSON in { $path }: { $detail }
err-no-data-dir = Cannot determine the app data directory (set MENINX_DATA_DIR).
err-invalid-name = Invalid name “{ $name }”: { $reason }
err-account-not-found = Account “{ $name }” of { $provider } not found.
err-account-in-use = { $count ->
    [one] 1 session uses
   *[other] { $count } sessions use
} account “{ $name }”; delete them first.
err-configuration-not-found = Profile “{ $name }” not found.
err-configuration-in-use = { $count ->
    [one] 1 session uses
   *[other] { $count } sessions use
} profile “{ $name }”; delete them first.
err-last-configuration = Cannot delete the last profile “{ $name }”.
err-skill-not-found = Skill “{ $name }” not found.
err-skill-exists = A skill named “{ $name }” exists already.
err-skill-invalid = Not a skill folder (no SKILL.md): { $path }
err-attach-too-large = The attachment is larger than { $max } MB.
err-attach-not-found = The attachment upload “{ $name }” was not found.
err-provider-not-found = The agent “{ $provider }” is not available on the server.
err-provider-no-login = The agent “{ $provider }” has no accounts or login command.
err-invalid-mcp-name = MCP server “{ $name }”: use a unique name of letters, digits, - and _, and a command.
err-invalid-secret-name = “{ $name }” cannot be a secret's name: start with a letter or _, then letters, digits and _ (e.g. SERVER_249_PASSWORD).
err-reserved-secret-name = “{ $name }” is used by Meninx or the agent itself: pick another name.
err-hook-import = The hook file was not added: { $detail }
err-hook-changed = The hook changed meanwhile. Check it again.
err-invalid-secret-value = The value of “{ $name }” must be one line and not empty.
err-too-many-secrets = A profile has at most { $max } secrets.
err-secret-key-missing = “{ $key }” is not in { $file }.
err-secret-not-found = The profile has no secret “{ $name }”.
err-secret-io = The secrets could not be read or written: { $detail }
name-rule-empty = must not be empty
name-rule-too-long = must be at most 64 characters
name-rule-invalid-chars = only lowercase letters, digits, '-' and '_' are allowed
name-rule-bad-start = must start with a letter or digit
err-session-not-found = Session { $id } not found.
err-session-preparing = This session's worktrees are still being created. Try again when they are ready.
err-invalid-session-id = Invalid session id “{ $id }”.
err-not-a-git-repo = { $path } is not a git repository: { $detail }
err-git-spawn = Failed to run git: { $detail }
err-sandbox-setup = The agent's sandbox setup did not finish: { $detail }
err-git = git { $args } failed ({ $status }): { $detail }
err-worktree-exists = Worktree path already exists: { $path }
err-program-not-found = “{ $program }” not found on PATH; install it or add it to PATH.

## File views (meninx-views): file tree, code view, diff view, changes list

tree-new-file = New file
tree-new-folder = New folder
tree-attach = Attach to the input
tree-attach-many = Attach to the input ({ NUMBER($count) })
tree-cut = Cut
tree-copy = Copy
tree-paste = Paste
tree-copy-remote-url = Copy remote file URL
explore-cut-done = { $count ->
    [one] Cut 1 item
   *[other] Cut { $count } items
}
explore-copied-done = { $count ->
    [one] Copied 1 item
   *[other] Copied { $count } items
}
remote-files-note = Files of the server ({ $server }): this PC cannot open them.
explore-paste-remote = Files from this machine cannot be pasted on a remote server yet.
explore-remote-url-copied = Copied the remote file URL
tree-loading = Loading…
tree-name-placeholder = Name
code-find-placeholder = Find
code-find-none = No results
code-find-prev = Previous match (Shift+Enter)
code-find-next = Next match (Enter)
code-goto-placeholder = Go to line (line:column)
code-modified = Modified
code-revert = Revert
code-save = Save (Ctrl+S)
diff-binary = Binary file not shown.
diff-no-changes = No content changes (only metadata such as permissions changed).
diff-renamed-only = Renamed without content changes: { $from } → { $to }
diff-expand-lines = { $count ->
    [one] Show 1 unchanged line
   *[other] Show { $count } unchanged lines
}
diff-unified = Unified view
diff-split = Side-by-side view
diff-no-newline = No newline at end of file
changes-staged = Staged
changes-unstaged = Changes
changes-untracked = Untracked
changes-empty = No changes.
git-modified = Modified
git-added = Added
git-deleted = Deleted
git-untracked = Untracked
git-renamed = Renamed
git-conflicted = Conflicted

# Detail area (open items, side panel)
open-items = Open items
group-browser = Browser
side-changes = Changes
side-explore = Explore
changes-count = { $count ->
    [one] 1 changed file
   *[other] { $count } changed files
}
kind-file = File
kind-changed = Changed
kind-staged = Staged
kind-compare = Disk vs. unsaved edits
side-history = History
kind-commit = Commit
history-empty = No commits.
history-more = Show more
history-unpushed-count = { $count ->
    [one] 1 commit not pushed to a remote
   *[other] { $count } commits not pushed to a remote
}
history-unpushed-mark = Not pushed to a remote yet
history-show-files = Show changed files
history-hide-files = Collapse file list
history-load-failed = Couldn't load the commit list: { $error }
time-just-now = just now
time-minutes = { $count ->
    [one] 1 minute ago
   *[other] { $count } minutes ago
}
time-hours = { $count ->
    [one] 1 hour ago
   *[other] { $count } hours ago
}
time-yesterday = yesterday
time-days = { $count ->
    [one] 1 day ago
   *[other] { $count } days ago
}
time-last-month = last month
time-months = { $count ->
    [one] 1 month ago
   *[other] { $count } months ago
}
time-last-year = last year
time-years = { $count ->
    [one] 1 year ago
   *[other] { $count } years ago
}
file-binary = Binary file ({ $size }): not shown.
file-truncated = Large file ({ $size }): only the first part is shown, read-only.
file-conflict = The file changed on disk since it was opened. Your edits were not saved.
file-changed-on-disk = The file changed on disk. Your edits are not saved yet.
file-deleted-on-disk = The file was deleted on disk.
bar-reload = Reload from disk (discard my edits)
bar-overwrite = Save my version
bar-compare = Compare with the disk
explore-find-placeholder = Find files
explore-contents = Contents
search-case = Match case
search-word = Whole word
search-regex = Regular expression
search-running = Searching…
search-summary = { $matches ->
    [one] 1 result
   *[other] { $matches } results
} in { $files ->
    [one] 1 file
   *[other] { $files } files
}
search-truncated = (limit reached)
search-none = No results.
quick-open-placeholder = Go to file
quick-open-none = No matching files.
def-pick-title = Definitions of “{ $name }”
delete-entry-title = Delete “{ $name }”?
delete-entry-body = The file goes to the recycle bin.
delete-folder-body = The folder and everything in it go to the recycle bin.
delete-many-title = { $count ->
    [one] Delete 1 item?
   *[other] Delete { $count } items?
}
delete-many-body = The selected items go to the recycle bin.
unsaved-title = Save changes to “{ $name }”?
unsaved-body = Your changes are lost if you don't save them.
dont-save = Don't save
browse-up = Parent folder
browse-empty = No subfolders.
browse-git = Git repository
pick-root-title = Add a repository
pick-root-note = Folders on the server. Double-click a folder (or press Enter) to open it.
pick-path-placeholder = Folder path on the server (Enter to open)
pick-start = Computer
pick-select = Select this folder
pick-select-file = Select this file
pick-file-note = Folders and .zip files on the server. Double-click a folder to open it, a file to pick it.
pick-truncated = Too many folders: only the first ones are shown.
remove = Remove

# Phase 2 server errors
err-path-invalid = Invalid path: { $path }
err-fs-not-found = Not found: { $path }
err-fs-exists = Already exists: { $path }
err-fs-permission = Permission denied: { $path }
err-fs-permission-owner = Permission denied: { $path } · owner { $owner }, mode { $mode }, logged in as { $me }
err-fs-dir-not-empty = The folder is not empty: { $path }
err-fs-not-a-dir = Not a folder: { $path }
err-fs-is-a-dir = { $path } is a folder.
err-fs-io = Could not access { $path }: { $detail }
err-fs-conflict = { $path } changed on disk since it was read.
err-fs-bad-encoding = Unknown text encoding: { $encoding }
err-fs-unencodable = { $path } contains characters the { $encoding } encoding cannot store.
err-watch-failed = Cannot watch the folder for changes: { $detail }
err-search-empty = Enter something to search for.
err-search-bad-regex = Invalid regular expression: { $detail }
err-search-bad-glob = Invalid file pattern { $glob }: { $detail }
err-git-bad-rev = Invalid revision: { $rev }
err-git-no-base = Base branch not found: { $base }
err-def-invalid-position = There is nothing to look up at this position.
err-def-unsupported-file = Go to definition is not available for this file type: { $path }
err-def-no-name = Put the cursor on a name to go to its definition.
err-def-external-module = { $spec } is an external module.
err-def-module-not-found = Module not found: { $spec }
err-def-external-name = Defined in the external module { $spec }.
err-def-not-found = No definition found for “{ $name }”.

## Accounts and configurations (settings, new-session dialog)

configuration-label = PROFILE
configuration-none = No profile
configuration-none-note = Starts with the CLI's own settings: no skills, MCP servers, instructions, memory or secrets of a profile.
account-label = ACCOUNT
account-default = Default login (the CLI's own settings)
accounts-note = Add accounts to use several logins of this agent: each has its own CLI login and config folder. Adding one opens its login in a terminal.
account-name-placeholder = Account name
account-add = Add and log in
account-check = Status
account-login = Log in
account-status-checking = checking…
account-logged-in = logged in
account-logged-out = not logged in
account-status-unknown = unknown
account-delete-tooltip = Delete the account and its login files
agent-accounts-title = Accounts
agent-accounts-none = No accounts yet.
agent-accounts-count = { $count ->
    [one] { $count } account
   *[other] { $count } accounts
}
agents-hide = Hide the agent list
agents-show = Show the agent list
agents-none = This server knows no agent CLIs.
agents-not-installed = Not installed
agents-recheck = Check again
agents-recheck-tooltip = Look for the agent CLIs again (installed, updated or logged in since)
agent-state-ready = Ready
agent-state-setup = Needs setup
agent-state-old = Update needed
agent-state-missing = Not installed
agent-version = v{ $version }
agent-min-version = needs { $version }+
agent-not-found = The server can’t find this CLI on its PATH. Install it (or add it to PATH), then press Check again.
agent-too-old = This CLI (version { $version }) is older than Meninx supports: update it to { $min } or newer, then press Check again.
agent-default-note = The login sessions use when no account is picked: the CLI’s own config folder. Log in once and install the Meninx integration before the first session.
agent-step-cli = CLI installed
agent-step-login = Login
integration-not-needed = Meninx integration: not needed
configurations-note = Skills, MCP servers and instructions, added to any agent and account.
configuration-name-placeholder = Profile name
configuration-name-label = Name
profile-add = Add profile
profiles-hide = Hide the profile list
profiles-show = Show the profile list
profiles-none = No profiles yet.
profile-row-detail = { $sessions ->
    [one] 1 session
   *[other] { $sessions } sessions
} · { $skills ->
    [one] 1 skill
   *[other] { $skills } skills
}
profile-unsaved = Unsaved
profile-revert = Revert
profile-delete-question = Delete this profile?
profile-section-basic = Basics
profile-instructions-note = Added after the system (developer) prompt of agents started with this profile.
profile-mcp-note = Local (stdio) MCP servers added to the agent: name, command, arguments, KEY=VALUE environment variables. Write a token as ${"{"}secret:NAME{"}"} (a secret below): only the name is saved here.
profile-secrets = Secrets
profile-secrets-note = Passwords, tokens and keys: every session of this profile gets them as environment variables when it starts. They are kept outside the profile's history and are never shown again; agents see only the names.
secrets-none = No secrets yet.
profile-common = Common
profile-common-row = For every profile · { $skills ->
    [one] 1 skill
   *[other] { $skills } skills
}
profile-common-note = Instructions, skills, MCP servers and secrets here go into every session of every profile on this server. The profile's own come on top: its instructions after these, and on the same name its skill, MCP server or secret wins.
profile-common-secrets-note = Passwords, tokens and keys every session of every profile gets as environment variables when it starts (a profile's secret of the same name wins). Sealed on disk, never shown again; agents see only the names.
ssh-secrets-title = SSH passwords
ssh-secrets-note = Passwords and key passphrases this server answers ssh with when Meninx connects: server connections and this server's remote (SSH) sessions. Saved from the server or new-session dialog, or when ssh asks. A ~/.ssh/config alias and user@host reaching the same account are one entry. Sealed on disk, never given to sessions.
ssh-secrets-none = No SSH passwords saved.
ssh-secrets-note-remote = Passwords and key passphrases this server answers ssh with for its remote (SSH) sessions. Sealed on this server, never given to sessions.
ssh-password-save = Save the password on this server (Settings → Server, SSH passwords, sealed)
ssh-password-hint = Answers this host's password question. Without saving it is kept until the server restarts.
ssh-password-placeholder = Empty: a key or the saved password
ssh-secret-password = Password
secrets-failed = The secrets could not be read: { $error }
secret-name-placeholder = NAME
secret-value-placeholder = Value
secret-replace = Replace
secret-delete-question = Delete this secret?
secret-import-label = Import from an env file on the server's computer (the value is copied directly)
secret-file-placeholder = Absolute path of the .env file
secret-key-placeholder = Key in the file
secret-import-name-placeholder = Save as (default: the key)
secret-import = Import
secret-saved = Saved the secret { $name }
secret-imported = Imported the secret { $name }
secret-deleted = Deleted the secret { $name }
profile-outdated = Changed elsewhere
profile-outdated-tooltip = This profile changed while you were editing it (for example, a session saved something). Saving overwrites that change; Revert loads the new version.
profile-history = Change history
profile-history-note = Every change is kept: edits on this page and what sessions save to the profile. You can go back to any version.
profile-history-none = No changes recorded yet.
profile-history-failed = Could not read the history: { $error }
profile-change-agent = Session “{ $session }”
profile-change-ui = Profiles page
profile-change-restore = Restored an earlier version
profile-change-import = History started
profile-restore = Restore this version
profile-restore-question = Go back to this version?
profile-restore-confirm = Restore
profile-restored = Profile restored
profile-edited = A session updated the “{ $profile }” profile
profile-edited-body = { $session }: { $summary }
profile-memory-saved = A session saved to the memory of the “{ $profile }” profile
mcp-none = No MCP servers.
configuration-delete-tooltip = Delete the profile
configuration-instructions = Instructions
configuration-skills = Skills
skills-count = { $total ->
    [one] 1 skill
   *[other] { $total } skills
}, { NUMBER($on) } on
skills-none = No skills yet.
skills-note = Changes apply right away, to new sessions. Each skill is a folder with a SKILL.md, kept with the profile.
profile-renderers = Canvas renderers
profile-renderers-note = Pages that draw what the agent sends to meninx_canvas under their name. Turn on the ones this profile uses; changes apply at once, also in running sessions. Renderers are installed in Settings.
profile-renderers-none = No renderers are installed. Install them in Settings -> Canvas renderers.
renderer-manage = Manage in Settings
renderers-settings-note = Renderers installed on this server, for every profile. Installing turns one on nowhere: turn it on in the profile pages that use it. Removing one turns it off in every profile.
renderers-settings-none = No renderers are installed. Examples (A2UI, React) are in docs/examples/renderers of the Meninx repository.
renderer-on-in = On in: { $profiles }
renderer-on-nowhere = On in no profile yet.
renderer-turn-on-hint = Turn it on in the profile pages that use it (Profiles -> Canvas renderers).
renderer-kind = kind: { $kind }
renderer-content = content: { $content }
renderer-events = events: { $events }
renderer-guide = has a guide
renderer-broken = Cannot be used: { $why }
renderer-tools-none = Calls no Meninx tools.
renderer-tools-note = Meninx asks you before a page of this renderer first calls these, and again whenever its files change. A blocked one fails even though the renderer lists it.
renderer-install = Install renderer
renderer-install-title = Install a canvas renderer
renderer-install-note = Meninx keeps it in its data folder on the server. Installing turns it on nowhere: turn it on in each profile that uses it.
renderer-source-kind = Install from
renderer-kind-folder = Folder
renderer-kind-zip = Zip file
renderer-kind-url = URL
renderer-kind-git = Git
renderer-folder-placeholder = A folder on the server (Browse…)
renderer-zip-placeholder = A .zip file on the server (Browse…)
renderer-browse = Browse…
renderer-url-placeholder = https://…/renderer.zip
renderer-sha-placeholder = SHA-256 of the zip (optional)
renderer-git-placeholder = Repository (https://… or git@…)
renderer-ref-placeholder = Branch or tag (optional)
renderer-install-go = Install
renderer-installing = Fetching…
renderer-choose = More than one renderer was found. Pick the one to install:
renderer-replace-ask = A renderer { $id } is installed already. Replace its files with these?
renderer-replace = Replace
renderer-candidate-installed = installed
renderer-installed-done = Installed { $name } ({ $id }).
renderer-update-title = Update the { $id } renderer
renderer-update-note = It is fetched again from where it was installed from. If that moved, pick where to fetch it from now. Profiles that turned it on keep it on.
renderer-updated-done = Updated { $name } ({ $id }).
renderer-pick-folder-title = Choose the renderer's folder
renderer-pick-zip-title = Choose the renderer's .zip file
renderer-use = Use in this profile
renderer-source = From { $kind }: { $where }
renderer-update = Update
renderer-remove = Remove
renderer-remove-confirm = Remove from all profiles
skill-new = New skill
skill-import = Import folder
skill-name-placeholder = Name (e.g. pdf-tools)
skill-description-placeholder = What it does and when to use it
skill-new-note = Creates a SKILL.md you can edit afterwards.
skill-create = Create
skill-edit = Edit
skill-edit-tip = Edit SKILL.md
skill-delete-tip = Delete the skill
skill-edit-title = Edit skill
configuration-mcp = MCP servers (stdio)
configuration-sessions = { $total ->
    [one] 1 session
   *[other] { $total } sessions
}, { NUMBER($running) } running
mcp-name-placeholder = name
mcp-command-placeholder = command
mcp-args-placeholder = arguments
mcp-env-placeholder = KEY=value

# Repositories (Hermes Desk's repo registry, 레포 page, session workspaces)
group-login = Login terminals
no-repos = No repositories
repos-title = Repositories
repos-none = No repositories registered.
repos-hide = Hide the repository list
repos-show = Show the repository list
repo-add = Add repo
repos-pick-note = Add a repository or pick one on the left.
repos-note = Sessions get one worktree per repository in their own folder. Only registered git repositories can be used.
repo-no-sessions = No session uses this repository.
repo-unregister = Unregister
repo-unregister-keep-files = Unregister (keep files)
repo-base-label = BASE BRANCH
repo-base-unknown = (could not be determined)
repo-sessions-label = { $count ->
    [one] 1 SESSION
   *[other] { $count } SESSIONS
}
provider-support-modes = { $provider }: workspace { $workspace } · original repo { $original } (skills, MCP, instructions)
configuration-default-repos = Default repositories
workspace-label = WORKSPACE
use-worktrees-note = The session gets its own folder with a worktree of each checked repository (branch meninx/<session-id>), separate from the originals.
session-kind-worktrees = Worktrees
session-kind-original = Original repositories
worktree-repos-label = Repositories to create worktrees for
new-repos-search = Search repositories (name or path)
new-repos-search-none = No repositories match.
pick-picked = Selected
pick-other-repos = Other repositories
pick-other-sessions = Other sessions
new-repos-selected = { $count ->
    [one] 1 selected
   *[other] { $count } selected
}
new-repo-chip-remove = Uncheck
no-repos-empty-workspace = No repositories registered. Register one, or pick Folder to work without a repository.
empty-workspace-note = Check at least one repository. To work without one, pick a folder instead.
worktree-repos-note = The first selection is the profile's default repositories; repositories can be added later from the session's ⚙.
original-repos-note = The session gets its own folder; the checked repositories are worked on in their own folders, on the branch they have checked out. No worktree or session branch is made.
original-repo-warning = The agent edits and commits directly in the checked repositories' own folders. Other sessions and your own work in those repositories can get mixed up; clean up uncommitted changes first.
original-repo-label = Original repositories to work in
no-repos-register-first = No repositories registered. Register one on the Repos page first.
session-name-label = Session name
session-repos-label = Repositories · branch ← base
session-repo-detach = Remove this worktree from the session (its branch is kept)
session-repos-add-label = Add repositories
session-repos-note = Added repositories get a worktree in the session folder in the background after you save (the session list shows Creating worktrees); a running agent sees them in its guidance after a restart.
session-repos-no-workspace = This session works in a repository directly and has no workspace, so repositories cannot be added.
session-repos-open = Session repositories
activity-working = Working
activity-needs-input = Needs you
activity-new-answer = New answer
activity-preparing = Creating worktrees
activity-handoff = Handing off
child-create-menu = Add a child session
child-dialog-title = Child session of “{ $parent }”
child-title-placeholder = Title (empty: derived)
child-separate = Own worktrees
child-separate-hint = Branched from the parent’s branches; merge it back later.
child-separate-folder = Own folder
child-separate-folder-hint = Works in a session folder of its own.
child-shared = Shared folder
session-own-worktrees = Works in its own worktrees (branches)
session-unguarded = Writes outside this session are not guarded: its account has no current Meninx integration. Install it from the account's settings (Accounts), then approve the hooks once in the CLI.
child-shared-hint = Works in the parent’s folder and worktrees.
child-repos-label = Repositories (the parent’s)
child-agent-hint = Starts with the parent session’s agent, account and profile.
child-create = Create
child-merge = Merge into the parent
child-sync = Get the parent’s changes
group-menu = Group under a new parent
group-dialog-title = Group under a new parent session
group-dialog-body = The selected sessions become child sessions of a new parent session. They keep their folders, branches and conversations. The new parent is made like a new session: pick its agent and workspace (worktrees, original repositories, a folder, SSH or none).
group-sessions-label = Sessions (top-level only)
group-sessions-search = Search sessions (name or repository)
group-sessions-search-none = No sessions match.
group-sessions-note = An empty title joins the selected sessions’ titles.
group-create = { $count ->
    [one] Group 1 session
   *[other] Group { $count } sessions
}
handoff-menu = Hand off session
handoff-cancel-menu = Cancel handoff
handoff-dialog-title = Hand off “{ $title }”
handoff-explain = The session, its child sessions and their messages stay; only the agent conversation is replaced by a new one.
handoff-method-label = Method
handoff-auto = Auto
handoff-auto-hint = The current conversation summarizes if it can, otherwise the new conversation does.
handoff-previous = Current conversation summarizes
handoff-previous-hint = The current conversation writes a handoff document, then a new conversation starts from it.
handoff-summarize = New conversation summarizes
handoff-summarize-hint = The new conversation reads the previous transcript and writes the document first. For a stuck or ended session.
handoff-transcript = Hand over without a summary
handoff-transcript-hint = The new conversation reads the previous transcript (from its last compaction on) as it is, without a summary.
handoff-submit = Hand off
notice-handoff-running = Handing off to a new conversation…
notice-handoff-done = Handed off to a new conversation ({ $method })
notice-handoff-failed = Could not hand off the session
notice-handoff-cancelled = Handoff cancelled
notice-handoff-cancel-failed = Could not cancel the handoff
family-fold = Fold child sessions
family-unfold = Unfold child sessions
merge-nothing = Nothing to merge.
merge-merged = { $name }: merged
merge-up-to-date = { $name }: already up to date
merge-conflicts = { $count ->
    [one] { $name }: 1 file in conflict; resolve it in Changes and commit
   *[other] { $name }: { $count } files in conflict; resolve them in Changes and commit
}
merge-failed = { $name }: failed, nothing changed ({ $error })
integration-checking = Checking the Meninx integration…
integration-missing = Meninx integration: not installed
integration-installed = Meninx integration: installed
integration-outdated = Meninx integration: outdated
integration-install = Install
integration-update = Update
integration-uninstall = Remove
integration-tooltip = Adds only what Meninx needs to this login’s CLI settings (your own settings stay). Depending on the CLI: Meninx’s hooks (so Meninx sees what the agent does and can refuse edits in shared folders), or Meninx’s folders (session folders, registered repositories) as trusted folders, so sessions start without folder trust questions. If the CLI needs its sandbox set up to write, that is done once too (Windows: an administrator prompt).
integration-approve = Approve Meninx’s hooks once in the { $provider } CLI with { $command }.
update-button = Build Meninx and restart
update-ready = New build ready · click to restart
update-confirm-title = Build Meninx and restart
update-confirm-body = Pulls the repository (if it cannot, builds the code as it is) and builds a new Meninx. You can keep using this Meninx while it builds; when it is done a restart icon appears in the footer. Clicking it closes Meninx and opens the new build. The server and its sessions stay (if the server protocol changed, restart the server yourself). If the new Meninx does not come up, the previous one comes back.
update-start = Build and restart
update-step-pulling = Pulling the repository (1/2)
update-step-building = Building (2/2)
update-step-swapping = Restarting
update-done = Meninx updated ({ $from } → { $to })
update-done-same = Meninx rebuilt
update-done-later = Build done: the next start uses it
update-failed = Meninx update failed: { $detail }
update-rolled-back = The new build did not come up: the previous Meninx is back
update-start-failed = Could not start the update: { $error }

# Account usage in the status bar (usage_ui.rs, docs/usage.md)
usage-tooltip = Usage of this session's account
usage-loading = Reading usage…
usage-short-hours = { $n }h
usage-short-days = { $n }d
usage-short-week = wk
usage-window-hours = { $n }-hour limit
usage-window-days = { $n }-day limit
usage-window-week = Weekly limit
usage-window-model = { $label } · { $model }
usage-resets-in = resets in { $time }
usage-dur-days = { $d }d { $h }h
usage-dur-hours = { $h }h { $m }m
usage-dur-minutes = { $m }m
usage-tokens-title = Last { $hours } hours
usage-tokens-short = { $tokens } tokens · { $hours }h
usage-tokens-input = Input
usage-tokens-output = Output
usage-tokens-cache = Cache read / write
usage-problem-logged-out = Not logged in
usage-problem-expired = Login expired: the CLI renews it when it runs
usage-problem-expired-short = Login expired
usage-problem-no-data = No usage logged yet
usage-problem-unavailable = Not readable on this system
usage-problem-failed = Could not read usage: { $detail }
usage-problem-failed-short = Usage unavailable
usage-as-of = As of { $when }
usage-updated = Updated { $when }
usage-refresh = Refresh
usage-all-accounts = All accounts
usage-default-login = { $provider } (default)
session-restart = Restart session
session-pin = Pin
session-unpin = Unpin
session-archive = Move to archive
session-unarchive = Take out of archive
session-edit-start = Edit sessions
session-edit-end = Finish editing
session-edit-check-all = Select all
session-edit-none = Select sessions
session-edit-count = { $count ->
    [one] 1 selected
   *[other] { $count } selected
}
session-edit-more = More
session-edit-done = Done
session-edit-delete-title = { $count ->
    [one] Delete 1 session
   *[other] Delete { $count } sessions
}
session-edit-delete-body = The selected sessions are stopped and removed from the list. Child sessions are deleted before their parents.
session-edit-delete-warning = Uncommitted changes and unpushed commits are lost with the worktrees and branches. To see what is left first, delete sessions one at a time.
session-edit-delete-confirm = { $count ->
    [one] Delete 1
   *[other] Delete { $count }
}
list-edit-start = Edit list
list-edit-none = Select items
list-delete-profiles-title = { $count ->
    [one] Delete 1 profile
   *[other] Delete { $count } profiles
}
list-delete-profiles-body = The selected profiles are deleted. A profile that sessions still use is not deleted.
list-delete-repos-title = { $count ->
    [one] Unregister 1 repository
   *[other] Unregister { $count } repositories
}
list-delete-repos-body = The selected repositories leave the list; their files stay. A repository that sessions still use is not unregistered.
list-delete-repos-confirm = { $count ->
    [one] Unregister 1
   *[other] Unregister { $count }
}
list-delete-widgets-title = { $count ->
    [one] Delete 1 widget
   *[other] Delete { $count } widgets
}
list-delete-widgets-body = Their tabs close and their shared data is erased. Agents can register them again.
archive-label = Archive
archive-fold = Fold archive
archive-unfold = Unfold archive
session-open-folder = Open working folder
session-copy-folder = Copy working folder path
session-copy-id = Copy session ID
session-settings = Session settings
session-copied-folder = Working folder path copied
session-copied-id = Session ID copied
session-open-folder-failed = Could not open the working folder: { $error }
no-repos-in-session = This session has no repositories. Add one with ⚙.
err-some-worktrees-failed = Some worktrees could not be created
err-repo-not-found = Repository { $id } is not registered.
err-repo-in-use = { $count ->
    [one] 1 session uses
   *[other] { $count } sessions use
} repository “{ $name }”; delete them first.
err-repo-not-attached = Repository “{ $name }” is not attached to this session.
err-not-a-workspace-session = Session { $id } works in a repository directly (no workspace).
err-family-needs-workspace = Session { $id } is neither a worktree nor a “None” session: it cannot have child sessions.
err-family-too-deep = Child sessions go at most two levels deep.
err-repo-not-in-parent = The parent session has no repository “{ $name }”.
err-repo-already-attached = The session already works on the repository “{ $name }”.
err-handoff-not-agent = Only agent sessions can be handed off.
err-handoff-busy = This session is already being handed off.
err-handoff-none = This session is not being handed off.
err-handoff-no-transcript = Meninx cannot read the conversations of the agent “{ $provider }”. Let the current conversation summarize instead.
err-handoff-no-conversation = This session has no recorded conversation to hand off.
err-handoff-timeout = The current conversation did not write the handoff document in time.
err-handoff-exited = The agent ended before writing the handoff document.
err-handoff-no-document = The current conversation ended its turn without writing the handoff document.
err-handoff-transcript-failed = Could not export the previous conversation: { $detail }
err-widget = Widget: { $detail }
err-widget-changed = The draft of the “{ $widget }” widget changed since you were asked. Ask the agent to register it again.
err-widget-not-allowed = The widget may not use { $tool } (not declared or not allowed).
err-widget-blocked = You blocked { $tool } for this widget (widgets page).
err-approval-not-found = That approval is gone already.
err-session-has-children = { $count ->
    [one] This session has a child session; delete it first.
   *[other] This session has { $count } child sessions; delete them first.
}
err-repo-used-by-children = { $count ->
    [one] A child session works in
   *[other] { $count } child sessions work in
} repository “{ $name }”.
err-shared-child-repos = A shared child session uses its parent's repositories: change them in the parent.
err-group-no-sessions = Select the sessions to group.
err-group-parents-differ = Only sessions with the same parent can be grouped.
err-group-shared-child = “{ $title }” shares its parent’s folder: it cannot move to another parent.
err-group-not-agent = “{ $title }” is not an agent session (a bot or a login terminal): it cannot be grouped.

## Base branches, 기준 브랜치 최신화, git init of a plain folder (Hermes Desk)
base-mode-fixed = Fixed branch
base-mode-rule = Pick by rule
base-rule-active-warning = A rule picks the base branch right now. Saving here removes the rule and uses a fixed branch.
base-fixed-note = The default base branch of new sessions. Each session can use another branch (new-session dialog, session repositories); a session's status follows its own base branch. Changing it keeps the base branch of existing sessions.
base-fixed-pick-note = Local and remote-tracking branches. Saving does not fetch from the remote.
base-auto = Automatic (default branch)
base-loading = Loading branches…
base-missing = { $branch } (not present locally)
base-missing-error = The configured branch does not exist. Pick another branch or reset to automatic.
base-auto-note = Automatic: main → master → origin's default branch → the current branch. Remote-tracking branches are used as last fetched on this computer.
base-reset-auto = Reset to automatic
base-saved = Saved.
base-rule-note = Every new worktree checks the remote's branch list and starts from the highest version among the branches matching the rule. If the remote cannot be reached or nothing matches, creating fails instead of using the previous branch.
base-rule-remote = Remote
base-rule-pattern = Candidate pattern
base-rule-pattern-note = * matches anything, including /
base-rule-match = Allowed format (regex, optional)
base-rule-match-placeholder = Empty: every branch matching the pattern
base-rule-version-note = Compared by version numbers (2026.9 < 2026.19 < 2026.20). To exclude suffixed branches such as -rc or -hotfix, set an allowed format.
base-rule-current = Branch that applies now
base-rule-recheck = Check remote again
base-rule-no-pick = No matching branch → creating sessions fails
base-rule-loading = Loading remote branches…
base-rule-excluded = excluded by the allowed format
base-rule-clear = Remove rule
base-rule-last-pick = Last session: { $last } · from the next session: { $pick }
new-refresh-base = Refresh base branch
new-refresh-base-note = Creates from the remote's latest commit. The local base branch is not changed; if fetching fails, that repository is not created.
new-base-note = Each repository gets a new branch from its base branch, and the session's status is measured against that base. The default is the repository's base branch.
base-pick-label = Base branch
base-no-origin-branches = No origin branches
base-changed-by-rule = Base branches changed by their rule
session-repos-base-note = Per repository, what the session's status is measured against. Changing it does not recreate or rebase the session branch.
init-repo-title = Not a Git repository
init-repo-message = This folder is not a Git repository. Initialise it and add it?
init-repo-detail = Runs git init in this folder, makes a first commit of the current files and adds it as a repository. The folder gets a .git folder; every file not in .gitignore goes into the first commit.
init-repo-no-remote = Without a remote, push and pull requests are not available (they work once a remote is added).
init-repo-confirm = Initialise and add
err-not-a-git-folder = { $path } is not a Git repository.
err-folder-not-found = Folder not found: { $path }
err-corrupt-git-dir = A broken .git is in the way, so the folder was not initialised: { $path }
err-git-timeout = git { $command } was stopped after { $secs } s.
err-base-refresh-failed = Refreshing the base branch failed: { $detail }
err-base-no-remote = The base branch has no remote. Turn off refreshing the base branch or set an upstream.
err-base-not-branch = Choose a base branch to refresh.
err-base-fetch-failed = Could not fetch the base branch: { $detail }
err-base-rule-no-match = No remote branch matches the base branch rule.
err-invalid-base-rule-remote = The remote name is not valid.
err-invalid-base-rule-pattern = Enter a candidate pattern.
err-invalid-base-rule-match = The regex is not valid.
err-remote-not-found = There is no remote “{ $remote }”.
err-remote-list-failed = Could not list the remote branches: { $detail }
err-invalid-base-branch = The base branch is not valid or not present locally: { $branch }
err-origin-branch-missing = origin has no branch { $branch } (turn on refreshing the base branch).
err-origin-branch-unknown = origin has no branch { $branch } (fetch and try again).

## Session list: configuration filter (all) and sorting

configurations-all = All
group-fold = Collapse “{ $name }”
group-unfold = Expand “{ $name }”
session-sort = Sort sessions
session-sort-tooltip = Sort sessions: { $summary }
session-sort-default = Default order
session-sort-reset = Default order
session-sort-default-note = Default order. Add a criterion to sort automatically.
session-sort-add = Add sort criterion
session-sort-help = Criteria apply from the top; use the arrows to change priority. Profile groups stay, equal values keep their previous order and items without a value come last.
sort-key-name = Name
sort-key-updated = Last activity
sort-key-created = Created
sort-key-activity = Run state
sort-key-profile = Profile
sort-asc = Ascending
sort-desc = Descending
sort-move-up = Raise priority
sort-move-down = Lower priority
sort-remove = Remove criterion

## Changes tab actions (Hermes Desk ChangesPanel / StashSection / CommitContextMenu / BranchSelect)
chg-select-all = Select all
chg-stash-all-tip = Stash changes (stash)
chg-stash-checked-tip = { $count ->
    [one] Stash 1 checked file (stash)
   *[other] Stash { $count } checked files (stash)
}
chg-stash-checked-body = { $count ->
    [one] Stash the checked file
   *[other] Stash the { $count } checked files
}
chg-stash-all-body = { $count ->
    [one] Stash the 1 change
   *[other] Stash all { $count } changes
}
chg-stash-memo = Note (optional)
chg-stash-untracked = New (untracked) files are stashed too
chg-stash-confirm = Stash
chg-stash-done = { $count ->
    [one] Stashed 1 change
   *[other] Stashed { $count } changes
}
chg-stash-failed = Stash failed: { $error }
chg-discard-tip = Discard changes (back to the last commit)
chg-reveal = Show in Explore
chg-discard = Discard changes
chg-discard-checked = { $count ->
    [one] Discard all checked files (1)
   *[other] Discard all checked files ({ $count })
}
chg-discard-body = The uncommitted changes of these files go back to the last commit. Discarded changes cannot be recovered.
chg-discard-new = New files will be deleted.
chg-discard-done = { $count ->
    [one] Discarded the changes of 1 file
   *[other] Discarded the changes of { $count } files
}
chg-discard-failed = Some files could not be reverted:
    { $error }
chg-stash-title = Stash
chg-stash-auto = Stashed when switching branches
chg-stash-no-memo = No note
chg-stash-meta = { $count ->
    [one] 1 file · { $time }
   *[other] { $count } files · { $time }
}
chg-no-branch = no branch
chg-stash-pop-tip = Pop: restore the changes and remove them from the stash
chg-stash-apply-tip = Apply: restore the changes and keep them in the stash
chg-stash-drop-tip = Drop
chg-stash-popped = Popped the stash
chg-stash-applied = Applied the stash
chg-stash-dropped = Dropped the stash
chg-stash-pop-failed = Pop failed: { $error }
chg-stash-apply-failed = Apply failed: { $error }
chg-stash-drop-failed = Drop failed: { $error }
chg-stash-conflicts = { $count ->
    [one] 1 file conflicted. Resolve it in Changes (the stash was kept).
   *[other] { $count } files conflicted. Resolve them in Changes (the stash was kept).
}
chg-stash-others = { $count ->
    [one] Show 1 stash of other branches
   *[other] Show { $count } stashes of other branches
}
chg-stash-mine = Show this branch's only
chg-stash-drop-title = Drop stash
chg-stash-drop-body = { $count ->
    [one] Drops “{ $title }” with its change. This cannot be undone.
   *[other] Drops “{ $title }” with its { $count } changes. This cannot be undone.
}
chg-stash-drop = Drop
chg-copy-sha = Copy SHA
chg-copy-subject = Copy commit subject
chg-copied-sha = Copied the commit SHA
chg-copied-subject = Copied the commit subject
chg-copy-failed = Copy failed
chg-commit-checkout = Check out this commit (detached HEAD)
chg-commit-branch = Create a branch from this commit
chg-commit-revert = Revert this commit (revert)
chg-commit-cherry-pick = Apply to the current branch (cherry-pick)
chg-commit-checkout-desc = Switches to a detached HEAD that belongs to no branch. Create a branch first for new work.
chg-commit-branch-desc = Creates a new local branch at the selected commit and switches to it. No remote tracking branch is set.
chg-commit-revert-desc = Adds a new commit to the current branch that undoes the selected commit. Existing history is not rewritten.
chg-commit-cherry-pick-desc = Applies the selected commit's changes to the current branch as a new commit.
chg-commit-target = Target: { $path }
chg-commit-branch-name = New branch name
chg-commit-warning = Nothing runs while there are uncommitted or untracked files or a merge / rebase / cherry-pick / revert in progress. Reverting or cherry-picking merge commits is not supported. If a conflict happens, resolve or abort the git operation outside and try again.
chg-commit-run = Confirm and run
chg-commit-done = Git operation completed
chg-refresh = Refresh repository state
chg-picker-repos = Repos
chg-picker-branches = Branches
chg-new-branch = New branch
chg-branch-search = Search branches
chg-local = Local
chg-remote = Remote
chg-more-rows = { $count ->
    [one] 1 more — narrow it down with the search
   *[other] { $count } more — narrow it down with the search
}
chg-fetch-failed = Couldn't fetch the remote list (check authentication)
chg-in-use-main = Also checked out in the main repo ({ $path }) — you can switch to it
chg-in-use-session = In use by session { $session }, so you can't switch to it
chg-in-use-path = In use at { $path }, so you can't switch to it
chg-remote-tip = Remote branch — fetched, then switched to
chg-switch-title = Switch branch
chg-switch-body = Switches this session's worktree: { $from } → { $to }
chg-switch-remote-body = Fetches the remote branch { $remote }/{ $branch } as a local branch of the same name and switches this session's worktree: { $from } → { $branch }
chg-dirty = { $count ->
    [one] 1 uncommitted change
   *[other] { $count } uncommitted changes
}
chg-mode-carry = Bring them along
chg-mode-stash = Stash on the current branch
chg-mode-carry-note = Moves the changes as they are (no switch on a conflict)
chg-mode-stash-note = Stashes them on the current branch (restore them when you come back)
chg-switch-agent-note = If the agent is working, the files it works on change. Switch while the conversation is idle.
chg-switch-fetching = Fetching and switching… ({ $remote }/{ $branch })
chg-switch = Switch
chg-switched = Switched branch: { $branch }
chg-switched-stash = Stashed the changes and switched branch: { $from } → { $to }
chg-switched-remote = Fetched the remote branch and switched: { $remote }/{ $branch }
chg-switch-failed = Switching branches failed: { $error }
chg-switch-remote-failed = Switching to the remote branch failed: { $error }
chg-branch-name = Branch name
chg-branch-taken = This branch already exists
chg-base-branch = Base branch
chg-created = Created a new branch and switched to it: { $base } → { $name }
chg-create-failed = Creating the branch failed: { $error }
err-git-bad-branch = Not a valid branch name: { $name }
err-git-branch-exists = Branch { $name } already exists.
err-git-branch-checked-out = Branch { $branch } is checked out in another worktree: { $path }
err-git-unknown-remote = No such remote: { $remote }
err-git-detached = Not on a branch (detached HEAD).
err-git-no-upstream = The branch has no upstream.
err-git-push-changed = The branch changed after it was checked; nothing was pushed.
err-git-busy = Another git action is running in this worktree.
err-git-in-progress = A merge, rebase, cherry-pick or revert is in progress.
err-git-dirty = There are uncommitted or untracked files.
err-git-merge-commit = Reverting or cherry-picking a merge commit is not supported.
err-git-stash-empty = Nothing to stash.
err-git-stash-gone = The stash no longer exists.
err-git-refresh-moved = The branch changed meanwhile; open the dialog again.
err-git-refresh-conflict = Moving { $sha } { $subject } would conflict ({ $files }{ $more ->
    [0] {""}
   *[other] {" "}and { $more } more
})
err-git-merge-tree = git 2.40 or newer is needed (merge-tree): { $detail }

## Changes footer and pull requests

foot-commit = Ask to commit
foot-commit-pick = Pick the files to commit
foot-commit-partial = { $count ->
    [one] The agent commits the 1 selected file
   *[other] The agent commits the { $count } selected files
}
foot-commit-all = The agent looks at the changes, writes a commit message and commits
foot-prompt-failed = Could not send the request: { $error }
foot-more = More
foot-no-remote = No remote
foot-no-remote-tip = A local repository without a remote. Push and pull work once you add a remote (origin).
foot-sync-publish = Publish branch
foot-sync-pull = Pull
foot-sync-push = Push
foot-sync-fetch = Fetch
foot-sync-options = Sync options
foot-menu-fetch = Fetch
foot-menu-pull = Pull (merge)
foot-menu-rebase = Pull (rebase)
foot-menu-caution = Needs care
foot-menu-force-push = Force push
foot-menu-reset = Overwrite with the remote
foot-hint-fetch = Checks the remote's latest state
foot-hint-merged = PR #{ $number } was merged. Nothing left to push · click to check the remote's latest state
foot-hint-merged-gone = PR #{ $number } was merged. Nothing left to push (remote branch deleted after the merge) · click to check the remote's latest state
foot-hint-publish = { $count ->
    [0] Not on the remote yet. Publishing pushes it to the remote (origin)
    [one] Not on the remote yet. Publishing pushes it to the remote (origin) · 1 commit
   *[other] Not on the remote yet. Publishing pushes it to the remote (origin) · { $count } commits
}
foot-hint-publish-gone = { $count ->
    [0] The remote branch was deleted (e.g. after a merge). Publishing pushes this branch again · nothing new to push
   *[other] The remote branch was deleted (e.g. after a merge). Publishing pushes this branch again · { $count } commits not on the remote
}
foot-hint-publish-pr = { $count ->
    [0] PR #{ $number } is open for this branch. Publishing adds to PR #{ $number }; afterwards it shows as push
   *[other] PR #{ $number } is open for this branch. Publishing adds { $count } commits to PR #{ $number }; afterwards it shows as push
}
foot-hint-pull = { $behind ->
    [one] 1 new commit on the remote
   *[other] { $behind } new commits on the remote
}{ $ahead ->
    [0] {""}
   *[other] {" "}({ $ahead } only local)
}
foot-hint-push = { $count ->
    [one] Pushes 1 commit to { $upstream }
   *[other] Pushes { $count } commits to { $upstream }
}
foot-hint-push-pr = { $count ->
    [one] Pushes 1 commit to { $upstream } · added to the open PR #{ $number }
   *[other] Pushes { $count } commits to { $upstream } · added to the open PR #{ $number }
}
foot-published = Published { $branch } to the remote
foot-pushed = Pushed { $branch }
foot-force-pushed = Force-pushed { $branch }
foot-pulled = Pulled the remote changes into { $branch }
foot-rebased = Rebased { $branch } on the remote changes
foot-reset-done = Overwrote { $branch } with the remote state
foot-sync-failed = { $op } failed: { $error }
foot-op-fetch = Fetch
foot-op-push = Push
foot-op-publish = Publish branch
foot-op-force-push = Force push
foot-op-pull = Pull
foot-op-rebase = Pull (rebase)
foot-op-reset = Overwrite with the remote
foot-remote-branch = the remote branch
foot-reset-title = Overwrite with the remote state?
foot-reset-body = { $count ->
    [0] Makes the local branch identical to { $upstream }. Local-only commits and uncommitted changes are lost and cannot be restored.
   *[other] Makes the local branch identical to { $upstream }. The { $count } local-only commits and uncommitted changes are lost and cannot be restored.
}
foot-reset-confirm = Overwrite
foot-force-title = Force push?
foot-force-body = { $count ->
    [0] Overwrites the remote branch with the local history. Refused for safety if someone pushed since the last fetch (--force-with-lease).
   *[other] Overwrites the remote branch with the local history ({ $count } remote-only commits are lost). Refused for safety if someone pushed since the last fetch (--force-with-lease).
}
foot-merge-item = Merge · #{ $number }
foot-merge-hint = The app merges this PR into the base branch
foot-merge-uncommitted = There are uncommitted changes
foot-merge-unpushed = There are commits not pushed yet
foot-view-pr = View PR
foot-close-item = Close PR · #{ $number }
foot-close-hint = Closes it without merging. The branch and commits stay
foot-recheck-item = PR needs a check
foot-recheck-hint = Check what changed after the request before the PR goes up
foot-create-pr = Open PR
foot-pr-hint = Pick the target branch; the agent writes the PR title and body, the app pushes and opens the PR
foot-pr-needs-workspace = PR requests work in workspace sessions
foot-pr-no-remote = A local repository without a remote cannot open a PR
foot-pr-nothing = No commits to put up
foot-continue = Continue on a new branch
foot-continue-hint = Makes a new branch from the latest base branch and moves the commits and changes you pick
foot-blocker-merged = Already merged
foot-blocker-closed = The PR is closed
foot-blocker-draft = It is a draft PR
foot-blocker-changes-requested = Changes were requested
foot-blocker-blocked = GitHub branch protection (required checks, reviews, …) has not passed yet
foot-blocker-conflict = It conflicts with the base branch
foot-blocker-behind = The base branch is ahead (update the branch)
foot-blocker-not-mergeable = GitHub says it cannot be merged
foot-recheck-strip = The PR needs a check before it goes up
foot-recheck-strip-action = Check
foot-recheck-strip-tip = New commits or changes appeared after the PR request; it waits before going up
foot-leftover-strip = There is PR text that was not put up
foot-leftover-strip-action = Open
foot-leftover-strip-tip = In the Open PR dialog you can put it up as is or have it written again
foot-merge-title = Merge PR #{ $number }
foot-merge-method = Merge method
foot-merge-delete-after = Delete the remote branch after merging
foot-merge-delete-branch = Delete the remote branch after merging
foot-merge-guard = Not merged if anything was pushed after the checked commit { $sha }. GitHub branch protection still applies.
foot-merge = Merge
foot-merging = Merging…
foot-merged = Merged PR #{ $number } · { $title }
foot-merged-branch-deleted = {" "}· remote branch deleted
foot-merge-failed = Could not merge PR #{ $number }: { $error }
foot-close-title = Close PR #{ $number }?
foot-close-body = Closes it without merging. The branch and commits stay, and it can be reopened on GitHub.
foot-close-confirm = Close PR
foot-closed = Closed PR #{ $number }
foot-close-failed = Could not close the PR: { $error }
foot-pending-title = Check before opening the PR
foot-pending-loading = Checking unpushed commits and changes…
foot-pending-commit-mode-note = Writing from the commit history does not commit uncommitted files; including files applies to the AI mode only.
foot-pending-intro = { $repo } · { $branch } · Unchecked items stay out of this PR and remain local.
foot-pending-commits = { $count ->
    [one] Include 1 unpushed commit
   *[other] Include { $count } unpushed commits
}
foot-pending-commits-unpublished = { $count ->
    [one] Include 1 commit to publish (branch not on the remote)
   *[other] Include { $count } commits to publish (branch not on the remote)
}
foot-pending-commits-unpublished-note = This branch is not on the remote yet: without them there is nothing to open a PR from.
foot-pending-commits-on = Pushed together with the PR.
foot-pending-commits-off = Left out: not pushed, kept local. The PR is made from origin/{ $branch } on the remote.
foot-pending-files = { $count ->
    [one] Include 1 uncommitted file
   *[other] Include { $count } uncommitted files
}
foot-pending-files-on = The AI commits them before writing the PR.
foot-pending-files-off = Left out: not committed, left as they are.
foot-pending-files-off-commits = Leaving the commits out leaves these out too (a new commit would not go up).
foot-pending-continue = Continue
foot-pending-continue-some = Continue without some
foot-more-count = { $count ->
    [one] and 1 more
   *[other] and { $count } more
}
foot-excluded = Left out: { $parts } — they stay local
foot-excluded-commits = { $count ->
    [one] 1 unpushed commit
   *[other] { $count } unpushed commits
}
foot-excluded-files = { $count ->
    [one] 1 uncommitted file
   *[other] { $count } uncommitted files
}
foot-pr-title = Open PR · { $repo }
foot-pr-request-error = Could not check the PR request: { $error } · check for an existing PR instead of a new AI request.
foot-pr-existing = PR #{ $number } is already open
foot-pr-open-existing = Open the existing PR
foot-pr-none-open = No open PR for this repository and branch.
foot-pr-same-as = Same content as { $target }
foot-pr-same-as-body = Nothing to put up. Commits not on the base may show, but their content is already in { $target } (e.g. left after a squash merge).
foot-pr-targets-failed = Could not load the remote branches: { $error }
foot-pr-targets-loading = Loading the remote branches…
foot-pr-target = Target branch
foot-pr-target-note = The session's base branch is picked first (picking another one here does not change the session's base).
foot-pr-base-missing = origin has no { $base } branch, so { $target } was picked.
foot-pr-from-commits = Write from the commit history
foot-pr-from-commits-note = Fills the title and body from the included commits. Does not call the AI.
foot-pr-uncommitted-stay = Uncommitted files are not committed automatically and stay local.
foot-pr-preview-failed = Could not load the commit preview: { $error }
foot-pr-preview-loading = Loading the commit preview…
foot-pr-no-commits = No commits to include.
foot-pr-title-label = PR title
foot-pr-title-note = Starts with the latest commit's subject. Edit it freely.
foot-pr-body-preview = { $count ->
    [one] Body preview · 1 commit
   *[other] Body preview · { $count } commits
}
foot-pr-body-show = Show body
foot-pr-body-hide = Fold body
foot-pr-draft = Open as a draft PR
foot-pr-merge-now = Merge right after opening the PR
foot-pr-merge-now-note = Waits for the required checks and merges when they pass. Does not merge (and says so) when a review approval is needed.
foot-pr-merge-now-draft = A draft PR cannot be merged
foot-pr-what-commits-push = The app pushes the commits and opens the PR.
foot-pr-what-commits-remote = The app opens the PR from the commits on the remote.
foot-pr-what-ai = When the agent has prepared the commits and the PR title and body, the app pushes and opens the PR.
foot-pr-what-ai-no-files = When the agent has prepared the PR title and body, the app pushes and opens the PR.
foot-pr-what-ai-remote = When the agent has prepared the PR title and body, the app opens the PR from the commits on the remote (no push).
foot-pr-check-existing = Check for an existing PR
foot-pr-check-existing-tip = Only looks up an open PR for this branch, without the AI or a push
foot-pr-reuse-diverged-confirm = The commit history changed since it was written, so it may not match. Click again to put it up with this text.
foot-pr-rewrite = Have the AI write it again
foot-pr-reuse = Put it up with this text
foot-pr-reuse-anyway = Put it up with this text anyway
foot-pr-submit-merge = Open PR and merge
foot-pr-submit-ai = Request PR (AI)
foot-pr-submit-ai-merge = Request PR and merge (AI)
foot-left-title = There is PR text that was written but not put up
foot-left-written = Written { $when }
foot-left-written-reason = Written { $when } · last attempt: { $reason }
foot-left-same = Matches the commits · no commit changed since it was written
foot-left-ahead = { $count ->
    [one] 1 more commit since it was written · not covered by the text
   *[other] { $count } more commits since it was written · not covered by the text
}
foot-left-diverged = The commits it was written for are no longer on the branch (rebase / reset) · it may not match
foot-left-unknown = No record of the commit it was written for, so it cannot be checked
foot-left-pr-title = PR title
foot-left-empty = (empty)
foot-left-show = Show text
foot-left-fold = Fold
foot-job-title = { $repo } PR request
foot-job-preparing = Making the PR title and body from the commit history…
foot-job-writing = The session commits and writes the PR title and body… (Meninx cannot see when the agent's turn ends: it goes on once the PR file is written, or when you click Create PR)
foot-job-file = PR file: { $path }
foot-job-retry = Ask again
foot-job-create-now = Create PR
foot-job-open = Open
foot-job-cancelled = { $repo } PR request cancelled
foot-job-merge-cancelled = { $repo } merge wait cancelled
foot-job-merge-cancelled-body = The PR stays open.
foot-job-creating-title = Opening the { $repo } PR
foot-job-creating-push = Pushing and opening the PR on GitHub…
foot-job-creating-remote = Opening the PR on GitHub from the commits on the remote…
foot-job-prepare-failed = Could not make the { $repo } PR text
foot-job-send-failed = Could not send the { $repo } PR request
foot-job-check-failed = The { $repo } pre-PR check failed
foot-job-commit-send-failed = Could not send the { $repo } commit request
foot-job-create-failed = Could not open the { $repo } PR
foot-job-page-title = The { $repo } PR has to be opened on its page
foot-job-page-hint = { $reason } · Open shows the PR creation page
foot-job-page-hint-no-merge = { $reason } · Open shows the PR creation page (not merged)
foot-job-created = Opened { $repo } PR #{ $number }
foot-job-exists = { $repo } already has the open PR #{ $number }
foot-job-mergeable-unknown = Conflicts are not known yet. Refresh to check.
foot-job-exists-no-merge = An existing PR is not merged automatically.
foot-job-conflict-title = { $repo } PR #{ $number } · conflicts with the base branch
foot-job-conflict-body = The PR is open. Resolve the conflicts with { $base } to merge it.
foot-job-recheck-title = { $repo } PR needs a check before it goes up
foot-job-recheck-body = After the request: { $parts }. Nothing goes up before you check.
foot-drift-rewritten = the branch history changed (rebase etc.)
foot-drift-commits = { $count ->
    [one] 1 new commit
   *[other] { $count } new commits
}
foot-drift-files = { $count ->
    [one] 1 changed file
   *[other] { $count } changed files
}
foot-job-committing = { $count ->
    [one] The session commits 1 file… checked once more when it is done
   *[other] The session commits { $count } files… checked once more when they are done
}
foot-job-merge-wait-title = Waiting to merge { $repo } PR #{ $number }
foot-job-merge-wait-first = Waiting while GitHub checks whether it can be merged…
foot-job-merge-wait = GitHub is checking whether it can be merged · { $minutes } min waited
foot-job-merge-wait-checks = Checks { $progress } · waiting for { $pending } · { $minutes } min waited. Merges when all pass.
foot-job-merge-timeout = The checks did not finish in time. Merge with Merge in the Changes footer when they are done.
foot-job-merging = Merging…
foot-job-merged = Merged { $repo } PR #{ $number }
foot-job-merged-deleted = The remote branch was deleted too
foot-job-not-merged = { $repo } PR #{ $number } was not merged
foot-stop-target-changed = The PR's target branch changed ({ $from } → { $to }). Not merged.
foot-stop-draft = A draft PR is not merged
foot-stop-review-required = A review approval is needed. Merge with Merge in the Changes footer once approved.
foot-stop-checks-failed = Required checks failed: { $names }
foot-stop-protected = Branch protection (review approval or required checks) has to pass before it can be merged
foot-recheck-intro = { $repo } · These appeared after the PR request. Unchecked items stay out of this PR and remain local.
foot-recheck-rewritten = The branch history changed after the request (rebase, reset, …). It can only go up as it is now, and a push is refused if it differs from the remote.
foot-recheck-commits = { $count ->
    [one] Include 1 commit made after the request
   *[other] Include { $count } commits made after the request
}
foot-recheck-commits-on = Pushed together with the PR.
foot-recheck-commits-on-pushoff = Pushed together with the PR, along with the unpushed commits left out at the request.
foot-recheck-commits-off = Left out: not pushed. The PR is made up to the commits checked at the request.
foot-recheck-commits-off-pushoff = Left out: not pushed. The PR is made from the commits on the remote.
foot-recheck-files-on = The session commits them first, then this check runs once more.
foot-recheck-merge = Merge right after it goes up (set at the request)
foot-recheck-cancel = Cancel the PR request
foot-recheck-commit-go = Commit and continue
foot-later = Later
foot-continue-loading = Fetching the latest base branch…
foot-continue-load-failed = Could not read the branch state: { $error }
foot-continue-intro = Makes a new branch from the latest origin/{ $base } and takes only what you pick. { $branch } stays as it is locally.
foot-continue-fetch-failed = Could not fetch origin/{ $base }; showing the last local state.
foot-continue-name = New branch name
foot-continue-name-placeholder = Empty: { $suggested }
foot-continue-bad-name = This branch name cannot be used
foot-continue-commits = Commits to take
foot-continue-all = Select all
foot-continue-none = Clear all
foot-continue-no-commits = There are no commits that origin/{ $base } does not have.
foot-continue-no-change = No change
foot-continue-in-base = Same content in { $base }
foot-continue-more = { $count ->
    [one] 1 older commit is not listed and is not moved.
   *[other] { $count } older commits are not listed and are not moved.
}
foot-continue-order = Moved oldest first. The picks are tried in advance; nothing runs if they conflict.
foot-continue-conflict = Moving { $sha } { $subject } conflicts. Also pick the earlier commit it relies on, or leave this one out.
foot-continue-conflict-files = { $more ->
    [0] Moving { $sha } { $subject } conflicts ({ $files }). Also pick the earlier commit it relies on, or leave this one out.
   *[other] Moving { $sha } { $subject } conflicts ({ $files } and { $more } more). Also pick the earlier commit it relies on, or leave this one out.
}
foot-continue-check-failed = Could not try the picks: { $error }
foot-continue-files = { $count ->
    [one] Take the uncommitted changes · 1 file
   *[other] Take the uncommitted changes · { $count } files
}
foot-continue-files-off = Not taken. Stashed on { $branch } to take out later.
foot-continue-files-conflict = { $count ->
    [one] 1 file conflicts with the new branch. If it cannot be taken it stays in the stash of { $branch }.
   *[other] { $count } files conflict with the new branch. If they cannot be taken they stay in the stash of { $branch }.
}
foot-continue-files-list-more = { $names } and { NUMBER($count) } more
foot-continue-close-pr = Close the open PR #{ $number }
foot-continue-close-pr-note = { $title } · closed without a comment (Meninx)
foot-continue-run = Create new branch
foot-continue-running = Creating…
foot-continue-failed = Could not move to a new branch: { $error }
foot-continue-result-branch = Work continues on { $branch }
foot-continue-result-moved = { $count ->
    [one] Moved 1 commit
   *[other] Moved { $count } commits
}
foot-continue-result-skipped = { $count ->
    [one] Skipped 1 commit that changes nothing (already in)
   *[other] Skipped { $count } commits that change nothing (already in)
}
foot-continue-result-left = { $count ->
    [one] 1 commit not picked stays on { $previous }
   *[other] { $count } commits not picked stay on { $previous }
}
foot-continue-result-closed = Closed PR #{ $number }. Open the PR again from the new branch
foot-continue-result-not-closed = The old PR was not closed: { $error }
foot-continue-result-files-stash = { $count ->
    [one] 1 change conflicted on the new branch and stays in the stash of { $previous }
   *[other] { $count } changes conflicted on the new branch and stay in the stash of { $previous }
}
foot-continue-result-files-moved = { $count ->
    [one] Moved 1 change
   *[other] Moved { $count } changes
}
foot-continue-result-files-stashed = { $count ->
    [one] Stashed 1 change on { $previous }
   *[other] Stashed { $count } changes on { $previous }
}
err-gh-missing = The GitHub CLI (gh) was not found: { $program }
err-github-no-credentials = No GitHub login for { $host }: git has no credential for it and the GitHub CLI (gh) is not installed
err-github-auth = GitHub rejected git's credential for { $host } (401) and there is no GitHub CLI (gh) to retry
err-github-failed = No answer from GitHub: { $detail }
err-gh-auth = gh is not logged in to { $host } (run gh auth login)
err-gh-failed = gh failed: { $detail }
err-pr-no-origin = The repository has no origin remote
err-pr-origin-unparsable = Cannot tell the GitHub repository from origin ({ $url })
err-pr-gitlab = GitLab merge requests are not supported here
err-pr-gitlab-page = GitLab: open the merge request page
err-pr-detached = HEAD is detached (no branch)
err-pr-same-branch = The PR's branch and target are the same ({ $branch })
err-pr-no-remote-branch = origin has no { $branch } branch
err-pr-bad-branch = Not a valid branch name: { $branch }
err-pr-bad-number = Not a valid PR number
err-pr-bad-sha = Not a valid commit id: { $sha }
err-pr-not-on-branch = Commit { $sha } is not on this branch
err-pr-changed = The branch changed after the preview; open the dialog again
err-pr-no-text = The PR file was not written
err-pr-empty-title = The PR title is empty
err-pr-bad-title = The PR title is not valid
err-pr-no-commits = No commits that { $base } does not have
err-pr-needs-workspace = PR requests work in workspace sessions
err-pr-api = GitHub refused the request ({ $status }): { $detail }
err-pr-merge-refused = GitHub refused the merge ({ $status }): { $detail }
err-pr-close-failed = GitHub did not close the PR ({ $status }): { $detail }
err-pr-update-refused = GitHub refused to update the branch ({ $status }): { $detail }
err-pr-already-merged = PR #{ $number } is already merged
err-pr-not-open = PR #{ $number } is not open
err-pr-head-moved = PR #{ $number } moved on ({ $expected } → { $actual }); check it again before merging
err-pr-push-failed = Push failed: { $detail }
err-pr-create-unconfirmed = Not sure whether the PR was created: { $detail }
err-prompt-empty = The request is empty
err-prompt-not-ready = The agent is not at its input right now (session { $id }); try again when it waits for input

# Notification centre (notice_view.rs)
notice-bell = Notifications
notice-bell-running = Notifications · { $count ->
    [one] 1 task running
   *[other] { $count } tasks running
}
notice-title = Notifications
notice-running = { NUMBER($count) } running
notice-read-all = Mark all as read
notice-clear = Clear finished notifications
notice-empty = No notifications.
merge-notice-title = Merge result
notice-restart = Restart
notice-attach-failed = Could not attach to the session's terminal
notice-pr-status-failed = Could not check the PR status
notice-conn-back = Connected to the server again
notice-needs-input = Waiting for you
notice-answered = The answer is done
notice-bell-rang = The terminal rang its bell
notice-load-failed = A page could not be loaded
notice-sync-status-failed = Could not check the branch against its remote
notice-session-deleting = { $count ->
    [one] Deleting a session…
   *[other] Deleting { $count } sessions…
}
notice-session-deleted = { $count ->
    [one] Session deleted
   *[other] { $count } sessions deleted
}
notice-session-delete-failed = Could not delete the session

## Widgets page, launcher and registration (widgets_page.rs, widgets_ui.rs)
widgets-hide = Hide the widget list
widgets-show = Show the widget list
widgets-none = No widgets yet.
widgets-note = Small apps that agents make. Registered once, every session can open them as a tab next to the terminal.
widgets-hint = Ask an agent, for example: “make a to-do list widget”.
widgets-pick = Pick a widget in the list.
widget-gone = There is no widget “{ $widget }” any more.
widget-group-family = Per session family
widget-group-session = Per session
widget-group-global = Shared data
widget-scope-global = Shared: every session sees the same data, in one shared tab
widget-scope-family = Per session family: a parent session and its children share the data
widget-scope-session = Per session: each session keeps its own data
widget-version = v{ $version }
widget-label-description = Description
widget-label-data = Data
widget-label-tools = Meninx features
widget-label-created-by = Registered by
widget-label-version = Version
widget-label-updated = Updated
widget-label-open-in = Open in
widget-tools-none = None
widget-feature-all = Every Meninx tool and feature
widget-feature-exec = Run programs
widget-feature-fs = Read and write files
widget-feature-terminal = Open and control terminals
widget-feature-sessions = Read sessions and their repositories
widget-feature-blocked = Blocked
widget-block = Block
widget-unblock = Allow
widget-block-note = A blocked tool or feature fails for this widget even though it declares it. Useful for widgets others shared with you.
widget-session-gone = Deleted session
widget-open-none = Not open anywhere
widget-open-common = The shared tab of every session
widget-open-here = Open in this session
widget-close-here = Close here
widget-delete = Delete widget
widget-delete-note = Its tabs close and its shared data is removed. Agents can register it again.
widget-launcher-no-session = Pick a session to open widgets in.
widget-register-title = Register widget
widget-register-new = The agent of “{ $session }” wants to register the widget “{ $name }”. Every session can then open it.
widget-register-other = The agent of “{ $session }” wants to update the widget “{ $name }”, registered by “{ $by }”.
widget-register-tools = The agent of “{ $session }” wants to change the Meninx features the widget “{ $name }” uses.
widget-register-uses = It uses these Meninx features:
widget-register-no-tools = It uses no Meninx features.
widget-register-allow = Allow
widget-register-refuse = Refuse

## Approvals (approvals_ui.rs)
approval-title = Approval
approval-steer = The agent of “{ $who }” wants to type a message into “{ $whom }” now, while its agent is working.
approval-interrupt = The agent of “{ $who }” wants to stop the current work of “{ $whom }” and send it a message.
approval-other = The agent of “{ $who }” asks for “{ $what }” on “{ $whom }”.
approval-folder-write = The agent of “{ $who }” wants to write outside its session, in the folder { $folder } (another checkout, another branch or another folder). Allowing it covers the same kind of write (file writes, git push, git worktree, ...) in this folder and everything below it; other kinds are asked again.
approval-note = Meninx carries this out only after you allow it. Allowed for this session, it lasts until the Meninx server restarts.
approval-refuse = Refuse
approval-once = Allow once
approval-session = Allow for this session
approval-always = Always allow
approval-cap-steer = message during work
approval-cap-interrupt = interrupt and message
approval-cap-folder-write = write in the folder
approvals-label = PERMISSIONS
approvals-note = What you allowed agents to do beyond their own session.
approvals-none = Nothing allowed yet.
approvals-row = { $who } → { $whom }: { $what }
approvals-always = Always
approvals-until-restart = Until the Meninx server restarts
approvals-revoke = Revoke
approvals-wait-label = APPROVAL WAIT
approvals-wait-note = A question not answered within this time is refused and its dialog closes. The agent waits meanwhile. Without a limit, it is still refused when every Meninx window closes or after a day.
approvals-wait-1m = 1 minute
approvals-wait-5m = 5 minutes
approvals-wait-15m = 15 minutes
approvals-wait-1h = 1 hour
approvals-wait-none = No limit
approval-timed-out = An approval question was not answered in time and was refused. Change the wait in Settings → Permissions.

## Auto answers (auto_answers_ui.rs)
auto-answers-label = AUTO ANSWERS
auto-answers-note = Dialogs of an agent that Meninx answers by itself. Folder questions are answered only for the folders Meninx set up for the session.
auto-answer-trust-workspace = Trust the session's folder
auto-answer-trust-workspace-note = The agent asks whether to trust the folder when a session starts in a new one.
auto-answer-trust-added-dir = Trust the session's added folders
auto-answer-trust-added-dir-note = The agent asks before it uses a folder added to the session, e.g. a repository's git folder.

## Canvases (docs/canvas.md)
canvas-tip = A canvas from the session's agent
canvas-events-on-tip = Events on: what you do in this page goes to the agent. Click to stop it.
canvas-events-off-tip = Events off: the page's events do not reach the agent. Click to send them again.
err-canvas = Canvas: { $detail }
err-renderer = Renderer: { $detail }

## Terminals (agent terminal tools: approvals_ui.rs)
approval-terminal-input = The agent of “{ $who }” wants to type into the terminal “{ $whom }”.
approval-cap-terminal-input = type into a terminal

## Browser control (browser_agent.rs, approvals_ui.rs)
approval-browser-act = The agent of “{ $who }” wants to use the site { $whom } in the Meninx browser (open, click, type, run scripts).
approval-browser-read = The agent of “{ $who }” wants to read the site { $whom } in the Meninx browser (its text, console or a screenshot).
approval-cap-browser-act = use the site in the browser
approval-cap-browser-read = read the site in the browser
approval-group = The agent of “{ $who }” wants to put “{ $whom }” under a new parent session.
approval-cap-group = group under a new parent
approval-targets = The agent of “{ $who }” wants to add work targets to its session: original repositories or folders, worked on in place.
approval-cap-targets = add original repositories or folders
approval-renderer-tools = A canvas of “{ $who }” is drawn by the renderer { $whom }, which wants to call the Meninx tools it lists (below). Allow this version of its files? (A changed renderer asks again.)
approval-cap-renderer-tools = renderer calls the tools it lists
approval-remote-via = The agent of “{ $who }” wants to change files or run commands through a command prefix: { $whom }. They run with the permissions of the prefix's user. Allowing it covers every change and command through this prefix in this session.
approval-cap-remote-via = change files through a command prefix

## SSH questions (askpass: docs/ssh-askpass.md)
askpass-title-secret = SSH sign-in
askpass-title-host-key = Unknown host
askpass-title-notice = SSH
askpass-server = Server: { $server }
askpass-remember = Remember until Meninx closes
askpass-remember-hint = Kept in memory only, never written to disk.
askpass-save = Save on this PC
askpass-save-hint = Sealed in this PC's SSH passwords (Settings → Server); Meninx answers with it next time. Never given to sessions.
askpass-host-key-body = This host's key is not known yet. Connect only if the fingerprint is the server's own (ask its owner if unsure). It is then remembered in known_hosts.
askpass-fingerprint = Fingerprint
askpass-more = { $count ->
    [one] One more question is waiting.
   *[other] { $count } more questions are waiting.
}
askpass-ok = OK
askpass-connect = Connect

# Folder sessions (no repository: a folder or this whole PC)
session-kind-path = Folder
work-path-note = No repository: the agent works under the chosen folder like Claude Code or Codex started on their own, and reads and writes there freely. The session still gets its own folder (instructions, output).
work-path-label = Work folder
work-path-pc = This PC
work-path-pc-badge = This PC · every drive
work-path-home = ~ Home
work-path-placeholder = A folder on the server
work-path-browse = Browse…
work-path-reset = Back to this PC
work-path-type-tip = Click to type a folder
work-path-warning-pc = Files anywhere on this PC are changed without Meninx asking for approval. The Changes and History tabs and scripts are not shown.
work-path-warning-dir = Files under { $path } are changed without Meninx asking for approval. The Changes and History tabs and scripts are shown only when the folder is the root of a git repository.
pick-work-path-title = Choose the work folder
configuration-default-work = Default work mode
configuration-default-work-note = The work mode, repositories or folder the new-session dialog starts with. Each session can change them.
configuration-default-path = Default work folder
configuration-default-path-note = "This PC" is every drive of the server the session is created on. A folder the server does not have makes the dialog start with "This PC".

## 원격(SSH) work mode (docs/ssh-workspace.md)
session-kind-ssh = Remote (SSH)
session-kind-none = None
session-folder-note = No repository and no work folder: the session works in its own session folder only. It can have child sessions, so it suits a parent that coordinates other sessions.
ssh-mode-note = No repository and nothing installed on the host: the agent runs on this server and its work target is a folder on an SSH host. The explorer and editor open and save the remote files directly over SSH; a new terminal connects with ssh.
ssh-host-label = Host
ssh-work-host-placeholder = A Host of ~/.ssh/config, or user@host
ssh-hosts-none = No hosts in ~/.ssh/config: type user@host.
ssh-path-label = Remote folder
ssh-mode-warning = Login uses ~/.ssh/config, your keys and ssh-agent. A host Meninx has never connected to: open a terminal of the session once to confirm its host key. A password login is answered from the password above or the SSH passwords in Settings → Server.
configuration-default-ssh-note = The host and folder a Remote (SSH) session starts with in the new-session dialog.
pick-ssh-title = Choose a folder on { $host }
pick-ssh-note = Folders on the SSH host, listed over SSH (SFTP).
err-ssh-choose-target = Enter the SSH host and an absolute remote folder (starting with /).
err-ssh-failed = SSH connection to { $host } failed: { $detail }
err-via-invalid = Invalid command prefix “{ $via }”: { $detail }
err-via-no-shell = There is no shell behind “{ $via }”, so files cannot be opened through it.
err-via-failed = The command prefix “{ $via }” failed: { $detail }
err-ssh-auth = Could not log in to { $host }. Type the password in the new-session dialog, use a key (ssh-agent), or save it in Settings → Server, SSH passwords.
err-ssh-host-key = The host key of { $host } is not trusted yet. Open a terminal of the session (or run ssh { $host } in a terminal) and confirm it once.
err-ssh-target-invalid = Not a valid SSH target: host "{ $host }", folder "{ $path }" (the folder must be absolute).
err-ssh-missing = The ssh program was not found on the server.
delete-remote-body = On an SSH host there is no recycle bin: this deletes for good.
# 들어가기: folders opened through a command prefix (docs/via.md)
via-enter-tip = Enter a folder through a command prefix (a container, another user, WSL)
via-open-inside = Open inside a container
via-root-tip = { $runner } · { $prefix } · { $path }
via-root-close = Close this entered folder
via-unsupported = Not available in a folder entered through a command prefix.
via-dialog-title = Enter a folder
via-dialog-note-local = Runs a command prefix on this server's machine and opens a folder behind it in the explorer: a container (docker exec -i NAME), another user, a WSL distribution (wsl -d NAME -e). Files are listed, opened and saved through that command.
via-dialog-note-ssh = Runs a command prefix on { $host } and opens a folder behind it in the explorer: a container (docker exec -i NAME), another user (sudo -n -u USER). Files are listed, opened and saved through that command.
via-dialog-blocked = Not readable here
via-detected-label = Found
via-detecting = Looking…
via-detected-none = Nothing running was found. Type a command prefix below.
via-detected-none-path = No running container holds this folder. Type a command prefix below.
via-runtime-error = { $name }: { $message }
via-mount-ro = read-only
via-saved-label = Saved
via-prefix-label = Command prefix
via-prefix-placeholder = docker exec -i NAME
via-path-label = Folder inside
via-save-check = Save to this server's “Entries”
via-enter = Enter
via-entering = Entering…
via-settings-title = Entries
via-settings-note = Command prefixes to enter folders with: a container, another user or a WSL distribution, on this server's machine or on an SSH host. They are offered in the explorer's enter dialog and in a new remote (SSH) session. Saved in this server's data folder.
via-settings-none = No saved entries.
via-name-placeholder = Name
via-host-placeholder = SSH host (empty: this PC)
via-default-path-placeholder = Default folder
via-add = Add
via-detect = Find containers
via-detect-where = on { $where }
via-detected-added = Added
via-new-label = Enter (optional)
via-new-none = None (SFTP)
via-new-type = + Type a prefix
via-new-note = The remote folder above is then a folder behind this prefix: the explorer and the agent's remote tools work inside it.
delete-via-body = There is no recycle bin behind a command prefix: this deletes permanently.
tree-error-details = Details
fs-error-short-denied = No permission.
fs-error-short = Could not be listed.
via-detail-path = Path
via-detail-owner = Owner
via-detail-mode = Mode
via-detail-account = Signed in as
via-detail-mounted = { $count ->
    [one] A running container mounts this folder: it can be opened inside it.
   *[other] { $count } running containers mount this folder: it can be opened inside one of them.
}
via-pick-title = Where should “{ $name }” be opened?
via-pick-mounted = Containers that mount this path
via-pick-prefix = Or type a command prefix
via-open = Open
via-opening = Opening…
via-ask-agent = Ask the session
via-ask-sent = Asked the session's agent.
via-ask-blocked-ssh = The explorer cannot open the folder `{ $path }` on the SSH host { $host }.
via-ask-blocked-local = The explorer cannot open the folder `{ $path }` on this PC.
via-ask-inside = That path is as seen behind the command prefix `{ $prefix }`.
via-ask-owner = Owner: { $owner }.
via-ask-mode = Mode: { $mode }.
via-ask-account = Signed in as: { $me }.
via-ask-error = Error: { $error }
via-ask-found = Running containers that mount it: { $names }.
via-ask-do = Please find out where it can be opened and open it in the explorer with the meninx_explorer_open_via tool through a command prefix that works. If it cannot be opened, tell me why.
approval-explorer-via = The agent of “{ $who }” wants to open a folder in the explorer through a command prefix: { $whom }. Its files can then be read and changed in the explorer with the permissions of the prefix's user.
approval-cap-explorer-via = open a folder in the explorer through a command prefix
err-fs-copy-too-many = Too many entries to copy at once (at most { $max }).
err-fs-copy-too-large = A file is too large to copy: { $path } (at most { $max } MB).
err-fs-copy-too-much = Too much to copy at once (at most { $max } MB in all).
explore-pasted-done = { $count ->
    [one] Pasted 1 entry
   *[other] Pasted { $count } entries
}
explore-cut-kept = { $count ->
    [one] Copied, but the original could not be removed: { $error }
   *[other] Copied, but { $count } originals could not be removed: { $error }
}

# Explore's 다운로드… (download.rs): entries that are not on this PC's disk.
tree-download = Download…
tree-download-many = Download { NUMBER($count) } items…
download-pick-title = Download into
download-running = Downloading…
download-progress = { NUMBER($files) } of { NUMBER($total) } files · { $bytes } of { $size }
download-done = { $count ->
    [one] Downloaded 1 file ({ $size })
   *[other] Downloaded { $count } files ({ $size })
}
download-done-failed = Downloaded { NUMBER($count) } files, { NUMBER($failed) } failed
download-cancelled = Download cancelled after { NUMBER($count) } files
download-failed-more = … and { NUMBER($count) } more
download-open-folder = Open folder
