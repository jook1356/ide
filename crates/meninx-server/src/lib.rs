//! `meninx-server`: the per-user backend daemon (see `docs/server-architecture.md`).
//!
//! - [`Server`] holds the services (providers, accounts, configurations, sessions, terminals) and serves connections
//!   over any `AsyncRead + AsyncWrite` ([`Server::serve`]).
//! - [`daemon`]: local socket listener, `--stdio` relay, detached daemon start.
//! - Multi-user foundation: [`UserInfo`](meninx_proto::UserInfo) from the transport,
//!   [`Server::authorize`] / [`UserCtx`] resolve every resource for the connection's user,
//!   all spawns go through [`Runner`], [`Audit`] records actions, [`RootJail`] confines every
//!   client path to one repo worktree of one session (`fs.*`, `search.*`, `git.*`, `def.lookup`).

pub mod audit;
pub mod bridge;
mod conn;
pub mod daemon;
pub mod def;
pub mod desktop;
pub mod fsops;
pub mod git;
pub mod git_actions;
pub mod install;
pub mod jail;
pub mod outlog;
#[cfg(windows)]
mod pipe_acl;
pub mod pr;
pub mod ports;
pub mod pty;
pub mod refs;
pub mod remote;
pub mod ring;
pub mod runner;
pub mod scripts;
pub mod search;
pub mod snapshot;
pub mod service;
pub mod user;
pub mod via;
pub mod watch;

pub use audit::{Audit, FileAudit, NoAudit};
pub use jail::RootJail;
pub use pty::TermHost;
pub use runner::{PtyChild, Runner, SameUserRunner, SpawnSpec};
pub use service::{GH_ENV, Server, ServerConfig, UserCtx, core_error};
pub use user::{SOCKET_ENV, current_user, socket_name};

/// This build (`--version`, the `Welcome`, which build a host runs: [`install`]).
pub fn build() -> meninx_proto::BuildId {
    meninx_proto::BuildId::new(meninx_proto::VERSION, env!("MENINX_BUILD"))
}
