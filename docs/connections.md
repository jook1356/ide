# Connections (how the app reaches a remote server)

Status: implemented (2026-11-29). Code: `meninx-client/src/transport.rs` (`RemoteExec`, `Exec`,
`Remote`), `meninx-app/src/connections.rs` (built-ins, files, `remote_for`), the server dialog
(`server_menu.rs`). Like agent providers: one common contract, built-ins, more from files.

## The contract

A connection runs a shell command line on the host with its stdin / stdout connected
(`RemoteExec::argv`). That is all the server needs (`DEFAULT_REMOTE_COMMAND`, which starts
the server `~/.meninx/server-path` names with `--stdio`, else an older install or `meninx-server`
on `PATH`) and all the install needs
(`remote_install`: probe, install over stdin, restart). So every connection gets the server list,
the check, 설치 and 업데이트 alike (`docs/remote-install.md`).

- **SSH** (`ServerPref::Ssh`): `meninx_client::Ssh` (`ssh -T -o ConnectTimeout=20 ... -- host cmd`; a key
  passphrase, password or unknown host key is asked in the app through `SSH_ASKPASS`, `docs/ssh-askpass.md`;
  `BatchMode=yes` only without the app's askpass broker;
  `MENINX_SSH_CONFIG` adds `-F`).
- **Templates** (`ServerPref::Exec { via, host, command }`): `meninx_client::Exec`: `run` with
  `{host}` (the target) and `{command}` (the shell command line) replaced. The template must hand
  `{command}` to a shell: a remote login shell (`ssh`-like tools) or `sh -c {command}` with tools
  that exec their arguments as they are.

## Built in

| id | name | run | target |
|---|---|---|---|
| `ssh` | SSH | (`Ssh`) | `user@host` or a `~/.ssh/config` Host |
| `tailscale` | Tailscale SSH | `tailscale ssh {host} {command}` | a machine of `tailscale status` (Tailscale SSH serves Linux / macOS hosts only) |
| `wsl` (Windows) | WSL | `wsl.exe -d {host} --exec sh -c {command}` | a distribution of `wsl -l` on this PC |
| `docker` | Docker | `docker exec -i {host} sh -c {command}` | a running container |

`wsl` uses `--exec`: after `--`, `wsl.exe` joins the arguments and gives them to the login shell
again, which broke the quoting (seen 2026-11-29: the install's `mkdir "$d"` got an empty path).

## Files

`<data>/connections/<id>.toml` (the app's data dir; read at start and when the server dialog
opens; a file with a built-in's id replaces it, except `ssh`):

```toml
name = "Kubernetes"                 # shown in the dialog
run = ["kubectl", "exec", "-i", "{host}", "--", "sh", "-c", "{command}"]
host_label = "Pod"                  # optional: the target field's label
host_hint = "kubectl get pods"      # optional: its hint
# id = "kube"                       # optional: default the file name
```

`run`: the program first, `{command}` in one of the arguments; unknown keys are refused. A file
that cannot be read is listed under 연결 방식 in the dialog with why. A server entry whose
connection is gone shows "No connection …" instead of connecting.

## Not this contract

Connections that dial a port instead of running a command (a server listening on WebSocket /
TCP with a pairing code) would be a second kind (`Connect`), with the authentication Meninx
would then own. Not done.
