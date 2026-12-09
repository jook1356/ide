# ssh's questions in the app (askpass)

Status: implemented (2026-11-30; checked on Windows 11 with OpenSSH_for_Windows 9.5 against
sshd in WSL Ubuntu). Code: `meninx-client/src/askpass.rs` (the broker), `meninx-proto/src/askpass.rs`
(the wire format and the helper), `meninx-server/src/main.rs` (helper mode),
`meninx-app/src/askpass_ui.rs` (the dialog, owned by `shell.rs`).

Before, every `ssh` ran with `BatchMode=yes`: a key with a passphrase, a password-only server or
an unknown host simply failed. Now ssh asks, and the app shows the question (like VS Code
Remote-SSH), through ssh's standard `SSH_ASKPASS`.

## How

- The app starts a **broker** at boot (`askpass::start`): a listener on `127.0.0.1:<random port>`
  and a random secret. Without the helper (no `meninx-server` beside the app) there is no broker
  and ssh keeps `BatchMode=yes`.
- Every `ssh` the app starts (the SSH connection `Ssh::connect`, and the install steps of
  `remote_install` through `RemoteExec::prepare`) gets, while the broker runs:
  no `BatchMode`, `ConnectTimeout=20`, and the environment
  `SSH_ASKPASS=<meninx-server>`, `SSH_ASKPASS_REQUIRE=force`, `MENINX_ASKPASS=<address>`,
  `MENINX_ASKPASS_TOKEN=<secret>-<spawn id>` (and `DISPLAY=:0` when unset, on Linux / macOS, for
  OpenSSH before 8.4). Other connections (Tailscale, WSL, Docker, files) do not ask.
- **The helper**: `meninx-server` with `MENINX_ASKPASS` set (`SSH_ASKPASS` takes no
  subcommand). ssh runs it with the prompt as `argv[1]`; it sends
  `<token>\n<SSH_ASKPASS_PROMPT>\n<prompt, \ and line breaks escaped>\n` to the broker, waits,
  prints the answer (`ok <answer>`) and exits 0, or exits 1 on `cancel`.
- **The dialog**: the shell holds one queue for every server and shows the first question over
  the app window (whatever server is shown; the title names the server, or the connection
  `ssh <host>` while adding one): masked input for a passphrase / password / code, yes / no for a
  host key (the fingerprint large, ssh's whole text below), a notice for "touch your key". One at
  a time; the rest wait ("2 more questions are waiting"). No click-outside to close.

| ssh asks | Kind | OK | Cancel |
|---|---|---|---|
| `Enter passphrase for key '…':`, `…'s password:` | secret (may be remembered) | the text | exit 1 |
| other keyboard-interactive (`Verification code:`) | secret | the text | exit 1 |
| `… fingerprint is SHA256:…` / `(yes/no/[fingerprint])?` | host key | `yes` | `no` (ssh asks again for anything else, forever) |
| `SSH_ASKPASS_PROMPT=none` (security key touch) | notice | — | closes it; ssh kills the helper when done |

## Failing cleanly

- Time spent on a question does not count against the handshake timeout (`connect_timeout`,
  30 s) or an install step's limit (`askpass::limit`), up to 15 min (`MAX_USER_WAIT`).
- A question unanswered for 5 min (`PROMPT_TIMEOUT`) is cancelled.
- When ssh ends or is killed while asking (the check is dropped, a connect gives up), its
  questions close (`Spawn` dropped) and the helper gets `cancel`.
- After a cancel, that ssh's next questions are cancelled without asking (ssh asks for a password
  up to three times), and so are the connection's next ssh processes (**muted**): a background
  server's reconnect loop does not ask again and again. The user's next try unmutes it: 연결 테스트 /
  설치 in the dialog, the server menu's retry, connecting a server (picking it, auto-connect).
- A wrong token is not answered.

## Secrets

Not kept by default. "Remember until Meninx closes" (passphrases and passwords) keeps the answer
in the broker's memory, keyed by connection and prompt key (`*password` for every password
question, else the prompt text), for the app's lifetime. "Save on this PC" (이 PC에 저장) also
keeps it sealed in Local's SSH passwords (설정 → 서버, `docs/profile-editing.md` "SSH passwords"); the
broker gets the saved answers on every Local list refresh (`askpass::set_saved`). The server
dialog has an optional password (remembered for that connection's password questions, saved
when asked). When ssh asks the same question again in the same process, the remembered or saved
answer was wrong: it is forgotten (a saved one is deleted: `AskEvent::SavedWrong`) and the user
is asked.

## Tests

- `cargo test -p meninx-client --lib askpass` (broker: answer, remember, a wrong remembered
  answer, cancel + mute, host key cancel = `no`, a dropped spawn, a wrong token, the time limit).
- Real ssh, opt-in: `MENINX_ASKPASS_SSH=<host> MENINX_ASKPASS_SSH_CONFIG=<config>
  MENINX_ASKPASS_SSH_PASS=<passphrase> MENINX_ASKPASS_HELPER=<target>/debug/meninx-server.exe
  cargo test -p meninx-client --test askpass_ssh -- --ignored` (the config's `UserKnownHostsFile`
  is emptied first).
- App script: `MENINX_APP_SCRIPT_ONLY=servers` with `MENINX_APP_TEST_ASKPASS=<host>` and
  `MENINX_APP_TEST_ASKPASS_PASS=<passphrase>` (+ `MENINX_APP_TEST_REMOTE` on the same account, which
  cleans up; `MENINX_SSH_CONFIG` with both hosts): host key no / yes, passphrase cancel / wrong /
  right + remembered, install and a background connection without questions, then a background
  reconnect that asks over Local (`40_askpass_host_key`, `41_askpass_passphrase`,
  `42_askpass_background`).

## Not done

- Password-only servers were not checked against a real sshd (the test sshd's password setting
  was left alone); the path is the same as a passphrase (`…'s password:`).
- A "forget remembered secrets" button (in-memory ones go when the app exits; saved ones are
  deleted in 설정 → 서버, SSH 비밀번호).
- ssh's other questions through `SSH_ASKPASS_PROMPT=confirm` (agent confirmations) are shown as
  a secret prompt (they come from `ssh-agent`, not from the app's ssh).
