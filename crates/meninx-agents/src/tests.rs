//! LaunchSpec tests for every provider (fake programs on a fake `PATH`; nothing is launched),
//! declarative provider parsing, the registry, and — opt-in with `MENINX_REAL_CLI=1` — safe checks
//! of the generated flags against the real `claude`/`codex` (no prompts, no login).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use meninx_core::{Account, Configuration, McpServer, SkillRef, TempDir};

use super::*;

fn fake_exe(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

struct Fixture {
    t: TempDir,
    env: HostEnv,
    bin: PathBuf,
    shell: PathBuf,
    cwd: PathBuf,
    skill: PathBuf,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn fixture(tag: &str) -> Fixture {
    let t = TempDir::new(tag);
    let bin = t.0.join("bin dir");
    std::fs::create_dir_all(&bin).unwrap();
    fake_exe(&bin, &exe("claude"));
    fake_exe(&bin, &exe("codex"));
    let shell = fake_exe(&bin, if cfg!(windows) { "cmd.exe" } else { "sh" });
    let env = HostEnv {
        path: Some(bin.clone().into_os_string()),
        pathext: Some(".COM;.EXE;.BAT;.CMD".into()),
        comspec: Some(shell.clone().into()),
        shell: Some(shell.clone().into()),
    };
    let cwd = t.0.join("worktree");
    std::fs::create_dir_all(&cwd).unwrap();
    let skill = t.0.join("skills src").join("lint-fix");
    std::fs::create_dir_all(skill.join("references")).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: lint-fix\ndescription: Fix lint errors. Use when lint fails.\n---\nRun the linter.\n",
    )
    .unwrap();
    std::fs::write(skill.join("references").join("rules.md"), "rules").unwrap();
    Fixture {
        t,
        env,
        bin,
        shell,
        cwd,
        skill,
    }
}

fn account(f: &Fixture, provider: &str) -> Account {
    Account {
        provider: provider.into(),
        slug: "work".into(),
        name: "Work".into(),
        dir: f.t.0.join("accounts").join(provider).join("work"),
        created_at: 0,
    }
}

fn configuration(f: &Fixture) -> Configuration {
    Configuration {
        skills: vec![
            SkillRef {
                path: f.skill.clone(),
            },
            SkillRef {
                path: f.t.0.join("no-such-skill"),
            },
        ],
        mcp_servers: vec![McpServer {
            name: "docs".into(),
            command: "node".into(),
            args: vec!["server.js".into(), "--root".into(), "C:\\a b".into()],
            env: vec![("API_KEY".into(), "k\"1".into())],
        }],
        instructions: "Use pnpm.\nSay \"done\" at the end.".into(),
        ..Configuration::empty("frontend", "Frontend")
    }
}

fn input<'a>(
    f: &'a Fixture,
    acct: Option<&'a Account>,
    cfg: &'a Configuration,
) -> SessionInput<'a> {
    // Original-repo mode: nothing may be written into the cwd (flags and scratch only).
    SessionInput {
        session_id: "s1",
        title: "My session",
        auto_title: false,
        ctx: SessionContext {
            mode: SessionMode::OriginalRepo,
            root: f.cwd.clone(),
            repos: Vec::new(),
            scratch: f.t.0.join("data").join("sessions").join("s1").join("agent"),
            extra_dirs: Vec::new(),
            guidance: None,
            shared_root: false,
        },
        account: acct,
        configuration: cfg,
        conversation: None,
        bridge: None,
        first_prompt: None,
        secrets: Vec::new(),
    }
}

/// A workspace session: the session folder (cwd) holds one worktree; a second repo's
/// worktree and both git dirs lie outside it.
fn workspace_input<'a>(
    f: &'a Fixture,
    acct: Option<&'a Account>,
    cfg: &'a Configuration,
) -> SessionInput<'a> {
    let root = f.t.0.join("workspaces").join("s1");
    std::fs::create_dir_all(root.join("app")).unwrap();
    let mut i = input(f, acct, cfg);
    i.ctx = SessionContext {
        mode: SessionMode::Workspace,
        repos: vec![
            RepoInfo {
                name: "app".into(),
                path: root.join("app"),
                git_dir: Some(f.t.0.join("src").join("app").join(".git")),
            },
            RepoInfo {
                name: "old".into(),
                path: f.t.0.join("worktrees").join("old"),
                git_dir: None,
            },
        ],
        root,
        guidance: Some("# Session workspace s1\n- `app/`".into()),
        ..i.ctx
    };
    i
}

#[test]
fn workspace_root_files() {
    let f = fixture("agents-root");
    let cfg = configuration(&f);
    let dirs = |_: &SessionInput<'_>| {
        vec![
            s(&f.t.0.join("src").join("app").join(".git")),
            s(&f.t.0.join("worktrees").join("old")),
        ]
    };
    // Claude: .claude/skills + CLAUDE.md in the session folder, MCP + instructions by flag.
    let inp = workspace_input(&f, None, &cfg);
    let root = inp.ctx.root.clone();
    std::fs::create_dir_all(root.join(".claude").join("skills").join("stale")).unwrap();
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert!(root.join(".claude/skills/lint-fix/SKILL.md").is_file());
    assert!(root.join(".claude/skills/lint-fix/references/rules.md").is_file());
    assert!(!root.join(".claude/skills/stale").exists(), "regenerated");
    assert_eq!(
        std::fs::read_to_string(root.join("CLAUDE.md")).unwrap(),
        "# Session workspace s1\n- `app/`"
    );
    assert!(!out.spec.args.contains(&"--plugin-dir".to_owned()), "{:?}", out.spec.args);
    let a = &out.spec.args;
    let add: Vec<String> = a
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1].clone())
        .collect();
    assert_eq!(add, dirs(&inp));
    assert!(a.contains(&"--mcp-config".to_owned()));
    let instr = std::fs::read_to_string(inp.ctx.scratch.join("instructions.md")).unwrap();
    assert!(!instr.contains("Session workspace"), "guidance is in CLAUDE.md: {instr}");
    assert_eq!(std::fs::read_dir(root.join("app")).unwrap().count(), 0, "worktree untouched");

    // Codex: .agents/skills + AGENTS.md; skills no longer in the developer instructions.
    let inp = workspace_input(&f, None, &cfg);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert!(root.join(".agents/skills/lint-fix/SKILL.md").is_file());
    assert_eq!(
        std::fs::read_to_string(root.join("AGENTS.md")).unwrap(),
        "# Session workspace s1\n- `app/`"
    );
    let dev = out
        .spec
        .args
        .iter()
        .find(|a| a.starts_with("developer_instructions="))
        .unwrap();
    assert!(!dev.contains("lint-fix") && dev.contains("pnpm"), "{dev}");
    let add: Vec<String> = out
        .spec
        .args
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1].clone())
        .collect();
    assert_eq!(add, dirs(&inp));

    // Shell: nothing written; a declarative-style default puts the guidance in the instructions.
    let inp = workspace_input(&f, None, &cfg);
    std::fs::remove_file(root.join("AGENTS.md")).unwrap();
    assemble(&Shell, &inp, &f.env).unwrap();
    assert!(!root.join("AGENTS.md").exists());

    // Original-repo mode refuses root files.
    let plan = LaunchPlan::new("x", &input(&f, None, &cfg));
    assert!(plan.write_root_file("CLAUDE.md", b"x").is_err());
    assert!(plan.root_dir(".claude").is_err());
    worktree_untouched(&f);

    // Caps per mode.
    assert_eq!(Codex.capabilities().mode(SessionMode::Workspace).skills, Support::Native);
    assert_eq!(Codex.capabilities().mode(SessionMode::OriginalRepo).skills, Support::Fallback);
    assert_eq!(Claude.capabilities().mode(SessionMode::OriginalRepo).skills, Support::Native);
}

fn env_of<'a>(spec: &'a LaunchSpec, key: &str) -> Option<&'a str> {
    spec.env
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

fn worktree_untouched(f: &Fixture) {
    assert_eq!(
        std::fs::read_dir(&f.cwd).unwrap().count(),
        0,
        "nothing is written into the worktree"
    );
}

/// The args without Claude's `--session-id <id>` pair (checked to be the launch's
/// conversation, right after the name flag).
fn without_session_id(out: &Assembled) -> Vec<String> {
    let conv = out.conversation.clone().expect("a fresh conversation id");
    let i = out.spec.args.iter().position(|a| a == "--session-id").expect("--session-id");
    assert_eq!(out.spec.args[i + 1], conv);
    let mut args = out.spec.args.clone();
    args.drain(i..i + 2);
    args
}

#[test]
fn claude_resume() {
    let f = fixture("agents-claude-resume");
    let acct = account(&f, "claude");
    let cfg = Configuration::empty("default", "default");
    let mut inp = input(&f, Some(&acct), &cfg);

    // Fresh: a random v4 UUID, passed with --session-id.
    let a = assemble(&Claude, &inp, &f.env).unwrap();
    let b = assemble(&Claude, &inp, &f.env).unwrap();
    let id = a.conversation.clone().unwrap();
    assert_ne!(Some(id.clone()), b.conversation, "a new id per fresh start");
    assert_eq!(id.len(), 36);
    assert_eq!(&id[14..15], "4", "version 4: {id}");
    assert!(claude::is_session_id(&id));
    assert!(a.spec.args.windows(2).any(|w| w == ["--session-id", id.as_str()]));

    // Stored, but the CLI kept no transcript (in this account): a new conversation.
    inp.conversation = Some(&id);
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert!(!out.spec.args.contains(&"--resume".to_owned()));
    assert_ne!(out.conversation.as_deref(), Some(id.as_str()));

    // With the transcript under the account's projects/<cwd folder>/: resumed.
    let project = acct.dir.join("projects").join("C--some-cwd");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join(format!("{id}.jsonl")), "{}
").unwrap();
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert_eq!(out.conversation.as_deref(), Some(id.as_str()));
    assert!(out.spec.args.windows(2).any(|w| w == ["--resume", id.as_str()]));
    assert!(!out.spec.args.contains(&"--session-id".to_owned()));

    // Not a session id (hook input is untrusted): never an argument.
    for bad in ["../x", "--help", "0000", ""] {
        inp.conversation = Some(bad);
        let out = assemble(&Claude, &inp, &f.env).unwrap();
        assert!(!out.spec.args.iter().any(|a| a == bad || a == "--resume"), "{bad}");
    }

    // A server started from a Claude Code tool shell: its session markers are not inherited,
    // user settings are.
    for k in ["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_CHILD_SESSION", "AI_AGENT"] {
        assert!(out.spec.env_remove.iter().any(|r| r == k), "{k}");
    }
    assert!(!out.spec.env_remove.iter().any(|r| r == "CLAUDE_CONFIG_DIR"));

    // Other providers keep their env.
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert!(out.spec.env_remove.is_empty());
}

/// Codex names its thread itself: a placeholder with the start time is stored, resolved to
/// the rollout Codex wrote in that cwd since; a stored thread id is resumed while its rollout
/// exists; untrusted ids never become arguments.
#[test]
fn codex_resume() {
    let f = fixture("agents-codex-resume");
    let acct = account(&f, "codex");
    let cfg = Configuration::empty("default", "default");
    let mut inp = input(&f, Some(&acct), &cfg);
    let no_resume = |a: &Assembled| !a.spec.args.iter().any(|x| x == "resume");

    // Fresh: a placeholder, no flag.
    let fresh = assemble(&Codex, &inp, &f.env).unwrap();
    let marker = fresh.conversation.clone().unwrap();
    assert!(marker.starts_with("started:"), "{marker}");
    assert!(no_resume(&fresh));

    // No rollout yet (no prompt was sent): a fresh start again.
    inp.conversation = Some(&marker);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert!(no_resume(&out));
    assert!(out.conversation.unwrap().starts_with("started:"));

    // Rollouts: another folder's and this cwd's, written after the start.
    let day = acct.dir.join("sessions").join("2026").join("11").join("24");
    std::fs::create_dir_all(&day).unwrap();
    let rollout = |id: &str, cwd: &Path| {
        let meta = serde_json::json!({
            "timestamp": "2026-11-24T10:46:08.624Z",
            "type": "session_meta",
            "payload": {"id": id, "session_id": id, "cwd": cwd.display().to_string()},
        });
        std::fs::write(day.join(format!("rollout-2026-11-24T19-45-50-{id}.jsonl")), format!("{meta}\n")).unwrap();
    };
    let other = "01a20d29-7429-7433-899f-ec62ad9785e0";
    let mine = "01a20d29-7429-7433-899f-ec62ad9785ed";
    rollout(other, &f.t.0.join("elsewhere"));
    rollout(mine, &f.cwd);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert_eq!(out.conversation.as_deref(), Some(mine), "resolved to the real id");
    assert_eq!(out.spec.args[..2], ["resume".to_owned(), mine.to_owned()], "subcommand first");
    assert!(out.spec.args.contains(&"--no-daemon".to_owned()));

    // A placeholder from after the rollout was written: not this conversation.
    let hour_ahead = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 3_600_000;
    let later = format!("started:{hour_ahead}");
    inp.conversation = Some(&later);
    assert!(no_resume(&assemble(&Codex, &inp, &f.env).unwrap()));

    // A stored thread id (the SessionStart hook): resumed while Codex keeps its rollout.
    inp.conversation = Some(mine);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert_eq!(out.conversation.as_deref(), Some(mine));
    assert_eq!(out.spec.args[..2], ["resume".to_owned(), mine.to_owned()]);
    let gone = "01a20d29-0000-7433-899f-ec62ad9785ed";
    inp.conversation = Some(gone);
    assert!(no_resume(&assemble(&Codex, &inp, &f.env).unwrap()));
    for bad in ["../x", "--help", "started:x", ""] {
        inp.conversation = Some(bad);
        let out = assemble(&Codex, &inp, &f.env).unwrap();
        assert!(no_resume(&out) && !out.spec.args.iter().any(|a| a == bad), "{bad}");
    }

    // The hook reports the thread id (only a UUID is taken).
    let p = |v: serde_json::Value| Codex.parse_hook("SessionStart", v.to_string().as_bytes());
    assert_eq!(
        p(serde_json::json!({"session_id": mine, "source": "startup"})),
        Some(HookEvent::SessionStart { conversation: Some(mine.into()), transcript: None })
    );
    assert_eq!(
        p(serde_json::json!({"session_id": "../../x"})),
        Some(HookEvent::SessionStart { conversation: None, transcript: None })
    );
}

/// A child's first prompt goes last on the command line, after `--` (the start dialogs can no
/// longer take it, as typed text could: seen 2026-11-24); only for a new conversation.
#[test]
fn first_prompt_on_the_command_line() {
    let f = fixture("agents-first-prompt");
    let acct = account(&f, "claude");
    let cfg = Configuration::empty("default", "default");
    let task = "  --help me\r\nfix \x1b[31mit\x07  ";
    let inp = input(&f, Some(&acct), &cfg).with_first_prompt(Some(task));
    for p in [&Claude as &dyn AgentProvider, &Codex] {
        let out = assemble(p, &inp, &f.env).unwrap();
        assert!(out.prompt_in_args, "{}", p.id());
        let n = out.spec.args.len();
        assert_eq!(out.spec.args[n - 2..], ["--", "--help me\nfix [31mit"], "{}: cleaned, last", p.id());
    }
    // None given, empty, or too long: nothing on the command line.
    let none = input(&f, Some(&acct), &cfg);
    let blank = input(&f, Some(&acct), &cfg).with_first_prompt(Some(" \r\n"));
    let long = "x".repeat(crate::MAX_ARG_PROMPT + 1);
    let too_long = input(&f, Some(&acct), &cfg).with_first_prompt(Some(&long));
    for i in [&none, &blank, &too_long] {
        let out = assemble(&Claude, i, &f.env).unwrap();
        assert!(!out.prompt_in_args);
        assert!(!out.spec.args.contains(&"--".to_owned()));
    }
    // Resuming a conversation: never again.
    let fresh = assemble(&Claude, &none, &f.env).unwrap();
    let id = fresh.conversation.unwrap();
    let project = acct.dir.join("projects").join("C--some-cwd");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
    let mut resume = input(&f, Some(&acct), &cfg).with_first_prompt(Some("again"));
    resume.conversation = Some(&id);
    let out = assemble(&Claude, &resume, &f.env).unwrap();
    assert!(out.spec.args.contains(&"--resume".to_owned()));
    assert!(!out.prompt_in_args && !out.spec.args.contains(&"again".to_owned()));
    // Providers that take none (a shell): typed in later.
    let out = assemble(&crate::Shell, &inp, &f.env).unwrap();
    assert!(!out.prompt_in_args);
}

#[test]
fn claude_spec() {
    let f = fixture("agents-claude");
    let acct = account(&f, "claude");
    let cfg = configuration(&f);
    let inp = input(&f, Some(&acct), &cfg);
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    let scratch = &inp.ctx.scratch;
    let plugin = scratch.join("plugin");
    assert_eq!(out.spec.program, f.bin.join(exe("claude")));
    assert_eq!(
        without_session_id(&out),
        vec![
            "-n".to_owned(),
            "My session".into(),
            "--plugin-dir".into(),
            s(&plugin),
            "--mcp-config".into(),
            s(&scratch.join("mcp.json")),
            "--append-system-prompt-file".into(),
            s(&scratch.join("instructions.md")),
        ]
    );
    assert_eq!(out.spec.cwd, f.cwd);
    assert_eq!(
        env_of(&out.spec, "CLAUDE_CONFIG_DIR"),
        Some(s(&acct.dir).as_str())
    );
    assert_eq!(env_of(&out.spec, "CODEX_HOME"), None);
    assert_eq!(env_of(&out.spec, "TERM"), Some("xterm-256color"));
    assert_eq!(env_of(&out.spec, "COLORTERM"), Some("truecolor"));
    assert_eq!(out.notes.len(), 1, "{:?}", out.notes);
    assert!(out.notes[0].contains("no-such-skill"));

    // Plugin: manifest + skills/<folder>/ copied with its files.
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(plugin.join(".claude-plugin").join("plugin.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["name"], "meninx-frontend");
    assert_eq!(manifest["version"], "1.0.0");
    assert_eq!(manifest["author"]["name"], "Meninx");
    let copied = plugin.join("skills").join("lint-fix");
    assert!(copied.join("SKILL.md").is_file());
    assert!(copied.join("references").join("rules.md").is_file());
    // MCP JSON.
    let mcp: serde_json::Value =
        serde_json::from_slice(&std::fs::read(scratch.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(
        mcp,
        serde_json::json!({"mcpServers": {"docs": {
            "type": "stdio", "command": "node",
            "args": ["server.js", "--root", "C:\\a b"],
            "env": {"API_KEY": "k\"1"}
        }}})
    );
    // Instructions: configuration text only (skills are native).
    assert_eq!(
        std::fs::read_to_string(scratch.join("instructions.md")).unwrap(),
        cfg.instructions
    );
    worktree_untouched(&f);

    // Without account, skills, MCP and instructions: just the name flag.
    let empty = Configuration::empty("default", "default");
    let out = assemble(&Claude, &input(&f, None, &empty), &f.env).unwrap();
    assert_eq!(without_session_id(&out), ["-n", "My session"]);
    assert_eq!(env_of(&out.spec, "CLAUDE_CONFIG_DIR"), None);
    // An automatic title is no fixed name: Claude Code names the conversation itself.
    let mut auto = input(&f, None, &empty);
    auto.auto_title = true;
    let out = assemble(&Claude, &auto, &f.env).unwrap();
    assert!(without_session_id(&out).is_empty(), "{:?}", out.spec.args);
    assert!(!scratch.exists(), "stale generated files are removed");
}

#[test]
fn codex_spec() {
    let f = fixture("agents-codex");
    let acct = account(&f, "codex");
    let cfg = configuration(&f);
    let inp = input(&f, Some(&acct), &cfg);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert_eq!(out.spec.program, f.bin.join(exe("codex")));
    let a = &out.spec.args;
    assert_eq!(a.len(), 9, "{a:?}");
    assert_eq!(a[0], "--no-daemon");
    // A session folder is no trusted project: Codex would start read-only.
    assert_eq!((a[1].as_str(), a[2].as_str()), ("--sandbox", "workspace-write"));
    // The profile's memory replaces Codex's own.
    assert_eq!((a[3].as_str(), a[4].as_str()), ("-c", "features.memories=false"));
    let a = &a[4..];
    assert_eq!((a[1].as_str(), a[3].as_str()), ("-c", "-c"));
    assert_eq!(
        a[2],
        r#"mcp_servers.docs={command="node", args=["server.js", "--root", "C:\\a b"], env={"API_KEY"="k\"1"}}"#
    );
    // Both overrides are valid TOML with the intended values.
    let t: toml::Table = toml::from_str(&a[2]).unwrap();
    let docs = &t["mcp_servers"]["docs"];
    assert_eq!(docs["command"].as_str(), Some("node"));
    assert_eq!(docs["args"][2].as_str(), Some("C:\\a b"));
    assert_eq!(docs["env"]["API_KEY"].as_str(), Some("k\"1"));
    assert!(a[4].starts_with("developer_instructions=\""), "{}", a[4]);
    assert!(!a[4].contains('\n'), "single-line argument");
    let t: toml::Table = toml::from_str(&a[4]).unwrap();
    let text = t["developer_instructions"].as_str().unwrap();
    assert!(
        text.starts_with("Use pnpm.\nSay \"done\" at the end.\n\n## Skills\n"),
        "{text}"
    );
    assert!(
        text.contains("- lint-fix: Fix lint errors. Use when lint fails. (file: "),
        "{text}"
    );
    assert!(text.contains(&s(&f.skill.join("SKILL.md"))), "{text}");
    assert_eq!(env_of(&out.spec, "CODEX_HOME"), Some(s(&acct.dir).as_str()));
    assert_eq!(env_of(&out.spec, "CLAUDE_CONFIG_DIR"), None);
    assert_eq!(env_of(&out.spec, "TERM"), Some("xterm-256color"));
    assert!(out.notes[0].contains("no-such-skill"));
    worktree_untouched(&f);

    let empty = Configuration::empty("default", "default");
    let out = assemble(&Codex, &input(&f, None, &empty), &f.env).unwrap();
    assert_eq!(out.spec.args[0], "--no-daemon");

    // The user's own sandbox choice in the account's config.toml is kept.
    std::fs::create_dir_all(&acct.dir).unwrap();
    std::fs::write(acct.dir.join("config.toml"), "sandbox_mode = \"danger-full-access\"\n").unwrap();
    let out = assemble(&Codex, &input(&f, Some(&acct), &empty), &f.env).unwrap();
    assert_eq!(out.spec.args, ["--no-daemon", "-c", "features.memories=false"]);
    std::fs::write(acct.dir.join("config.toml"), "[projects]\n").unwrap();
    let out = assemble(&Codex, &input(&f, Some(&acct), &empty), &f.env).unwrap();
    assert_eq!(
        out.spec.args,
        ["--no-daemon", "--sandbox", "workspace-write", "-c", "features.memories=false"]
    );
}

#[test]
fn shell_spec_ignores_configuration() {
    let f = fixture("agents-shell");
    let cfg = configuration(&f);
    let inp = input(&f, None, &cfg);
    let out = assemble(&Shell, &inp, &f.env).unwrap();
    assert_eq!(out.spec.program, f.shell);
    assert!(out.spec.args.is_empty());
    let keys: Vec<_> = out.spec.env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["TERM", "COLORTERM"]);
    assert!(!inp.ctx.scratch.exists());
    assert_eq!(Shell.capabilities(), Caps::NONE);
    let d = Shell.detect(&f.env);
    assert!(d.usable(), "{d:?}");
    assert_eq!(d.path.as_deref(), Some(f.shell.as_path()));
}

#[test]
fn missing_program_fails_cleanly() {
    let f = fixture("agents-missing");
    let env = HostEnv {
        path: Some(f.t.0.join("empty").into_os_string()),
        ..f.env.clone()
    };
    let cfg = Configuration::empty("default", "default");
    let err = assemble(&Codex, &input(&f, None, &cfg), &env).unwrap_err();
    assert!(matches!(&err, meninx_core::Error::ProgramNotFound { program } if program == "codex"));
    let d = Claude.detect(&env);
    assert!(
        d.path.is_none() && !d.usable() && d.error.is_some(),
        "{d:?}"
    );
}

#[test]
fn login_specs() {
    let f = fixture("agents-login");
    let c = account(&f, "claude");
    let spec = login_spec(&Claude, Some(&c), &f.cwd, &f.env).unwrap();
    assert_eq!(spec.program, f.bin.join(exe("claude")));
    assert_eq!(spec.args, ["auth", "login"]);
    assert_eq!(env_of(&spec, "CLAUDE_CONFIG_DIR"), Some(s(&c.dir).as_str()));
    let x = account(&f, "codex");
    let spec = login_spec(&Codex, Some(&x), &f.cwd, &f.env).unwrap();
    assert_eq!(spec.args, ["login"]);
    assert_eq!(env_of(&spec, "CODEX_HOME"), Some(s(&x.dir).as_str()));
    assert!(matches!(
        login_spec(&Shell, Some(&x), &f.cwd, &f.env),
        Err(meninx_core::Error::ProviderNoLogin(_))
    ));
    // The default login (no account): the CLI's own config home, so no account env.
    let spec = login_spec(&Claude, None, &f.cwd, &f.env).unwrap();
    assert_eq!(spec.args, ["auth", "login"]);
    assert_eq!(env_of(&spec, "CLAUDE_CONFIG_DIR"), None);
    let spec = login_spec(&Codex, None, &f.cwd, &f.env).unwrap();
    assert_eq!(env_of(&spec, "CODEX_HOME"), None);
}

const GEMINI: &str = r#"
id = "gemini"
name = "Gemini CLI"
program = "codex"            # any fake program on the test PATH
args = ["--home", "{account_dir}", "--sid={session_id}"]
min_version = "0.1"
glyph = "✦"
account_env = "GEMINI_CLI_HOME"
login_args = ["auth", "login"]

[env]
GEMINI_SCRATCH = "{scratch_dir}"

[instructions]
mechanism = "flag"
flag = "--system-prompt-file"

[mcp]
mechanism = "unsupported"
"#;

#[test]
fn declarative_parse_and_spec() {
    let spec = DeclarativeSpec::parse(GEMINI).unwrap();
    assert_eq!(spec.id, "gemini");
    assert_eq!(spec.version_args, ["--version"]);
    let p = DeclarativeProvider::new(spec);
    let caps = p.capabilities();
    assert!(caps.accounts && caps.login);
    assert_eq!(
        (caps.skills, caps.mcp, caps.instructions),
        (Support::Fallback, Support::Unsupported, Support::Native)
    );
    assert_eq!(p.glyph(), "✦");

    let f = fixture("agents-decl");
    let acct = account(&f, "gemini");
    let cfg = configuration(&f);
    let inp = input(&f, Some(&acct), &cfg);
    let out = assemble(&p, &inp, &f.env).unwrap();
    let instr = inp.ctx.scratch.join("instructions.md");
    assert_eq!(
        out.spec.args,
        vec![
            "--home".to_owned(),
            s(&acct.dir),
            "--sid=s1".into(),
            "--system-prompt-file".into(),
            s(&instr),
        ]
    );
    assert_eq!(
        env_of(&out.spec, "GEMINI_CLI_HOME"),
        Some(s(&acct.dir).as_str())
    );
    assert_eq!(
        env_of(&out.spec, "GEMINI_SCRATCH"),
        Some(s(&inp.ctx.scratch).as_str())
    );
    let text = std::fs::read_to_string(&instr).unwrap();
    assert!(
        text.starts_with("Use pnpm.") && text.contains("- lint-fix: "),
        "{text}"
    );
    // MCP is not dropped silently.
    assert!(
        out.notes
            .iter()
            .any(|n| n.starts_with("mcp: not supported")),
        "{:?}",
        out.notes
    );
    assert_eq!(
        login_spec(&p, Some(&acct), &f.cwd, &f.env).unwrap().args,
        ["auth", "login"]
    );

    // env and file mechanisms.
    let env_p = DeclarativeProvider::new(
        DeclarativeSpec::parse(
            "id='x'\nname='X'\nprogram='codex'\n[instructions]\nmechanism='env'\nenv='X_SYSTEM'",
        )
        .unwrap(),
    );
    let out = assemble(&env_p, &inp, &f.env).unwrap();
    assert!(out.spec.args.is_empty());
    assert_eq!(env_of(&out.spec, "X_SYSTEM"), Some(s(&instr).as_str()));
    assert!(!env_p.capabilities().accounts && env_p.login_args().is_none());
    let file_p = DeclarativeProvider::new(
        DeclarativeSpec::parse(
            "id='y'\nname='Y'\nprogram='codex'\nargs=['--rules','{instructions_file}']\n[instructions]\nmechanism='file'\nfile='RULES.md'",
        )
        .unwrap(),
    );
    let empty = Configuration::empty("default", "default");
    let inp2 = input(&f, None, &empty);
    let out = assemble(&file_p, &inp2, &f.env).unwrap();
    let rules = inp2.ctx.scratch.join("RULES.md");
    assert_eq!(out.spec.args, vec!["--rules".to_owned(), s(&rules)]);
    assert!(rules.is_file(), "file mechanism always writes the file");
    // No instructions mechanism: skills cannot fall back either.
    let none_p = DeclarativeProvider::new(
        DeclarativeSpec::parse("id='z'\nname='Z'\nprogram='codex'").unwrap(),
    );
    assert_eq!(none_p.capabilities().skills, Support::Unsupported);
    let out = assemble(&none_p, &inp, &f.env).unwrap();
    assert!(
        out.notes
            .iter()
            .any(|n| n.starts_with("instructions: not supported"))
    );
    worktree_untouched(&f);
}

#[test]
fn declarative_rejects_bad_files() {
    for (bad, why) in [
        ("id='Bad Id'\nname='x'\nprogram='p'", "id"),
        ("id='x'\nname=''\nprogram='p'", "name"),
        ("id='x'\nname='x'\nprogram='p'\nunknown=1", "unknown field"),
        (
            "id='x'\nname='x'\nprogram='p'\n[mcp]\nmechanism='json'",
            "mcp",
        ),
        (
            "id='x'\nname='x'\nprogram='p'\n[instructions]\nmechanism='flag'",
            "flag",
        ),
        (
            "id='x'\nname='x'\nprogram='p'\n[instructions]\nmechanism='env'",
            "env",
        ),
        (
            "id='x'\nname='x'\nprogram='p'\n[instructions]\nmechanism='file'\nfile='../x'",
            "file",
        ),
        (
            "id='x'\nname='x'\nprogram='p'\n[instructions]\nmechanism='magic'",
            "mechanism",
        ),
        ("not toml", "syntax"),
    ] {
        assert!(DeclarativeSpec::parse(bad).is_err(), "{why}: {bad}");
    }
}

#[test]
fn registry_loads_declarative_files() {
    let f = fixture("agents-registry");
    let dir = f.t.0.join("providers");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("gemini.toml"), GEMINI).unwrap();
    std::fs::write(dir.join("bad.toml"), "id = 1").unwrap();
    std::fs::write(dir.join("clash.toml"), "id='claude'\nname='x'\nprogram='p'").unwrap();
    std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
    let reg = Providers::load(&dir);
    let ids: Vec<_> = reg.list().iter().map(|p| p.id().to_owned()).collect();
    assert_eq!(ids, ["claude", "codex", "shell", "gemini"]);
    assert_eq!(reg.load_errors().len(), 2, "{:?}", reg.load_errors());
    assert_eq!(reg.require("gemini").unwrap().display_name(), "Gemini CLI");
    assert!(matches!(
        reg.require("nope"),
        Err(meninx_core::Error::ProviderNotFound(_))
    ));
    // The sample shipped in docs parses.
    let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("providers")
        .join("example.toml");
    DeclarativeSpec::parse(&std::fs::read_to_string(sample).unwrap()).unwrap();
    // Missing dir: built-ins only.
    assert_eq!(Providers::load(&f.t.0.join("none")).list().len(), 3);
    let mut reg = reg;
    reg.add(Arc::new(Shell));
    assert_eq!(reg.list().len(), 4);
}

#[test]
fn detection_runs_the_version_command() {
    let f = fixture("agents-detect");
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("cmd.exe", vec!["/d", "/c", "echo tool 1.2.3"])
    } else {
        ("sh", vec!["-c", "echo tool 1.2.3"])
    };
    let real = HostEnv::from_process();
    let mk = |min: &str| {
        DeclarativeProvider::new(
            DeclarativeSpec::parse(&format!(
                "id='t'\nname='T'\nprogram='{program}'\nversion_args={args:?}\nmin_version='{min}'"
            ))
            .unwrap(),
        )
    };
    let d = mk("1.0").detect(&real);
    assert_eq!(d.version.as_deref(), Some("1.2.3"), "{d:?}");
    assert!(d.usable(), "{d:?}");
    let d = mk("1.10").detect(&real);
    assert!(!d.usable() && d.path.is_some(), "{d:?}");
    assert!(d.error.unwrap().contains("older than 1.10"));
    drop(f);
}

/// Safe checks of the generated flags against the real CLIs: `claude plugin validate` on the
/// generated plugin (and on a copy of the MCP JSON as a plugin `.mcp.json`), `codex mcp list
/// --json` and `codex debug prompt-input` (renders the model input locally; nothing is sent)
/// with the generated `-c` overrides, `codex features list`. Isolated account dirs inside
/// `MENINX_TEST_TMP`; no prompt is sent and nobody logs in.
/// Run: `MENINX_REAL_CLI=1 cargo test -p meninx-agents real_cli -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_cli_checks() {
    if std::env::var_os("MENINX_REAL_CLI").is_none() {
        eprintln!("set MENINX_REAL_CLI=1");
        return;
    }
    let real = HostEnv::from_process();
    let f = fixture("agents-real");
    let cfg = configuration(&f);
    let run = |program: &Path, args: &[String], vars: &[(String, String)], cwd: &Path| {
        let mut c = std::process::Command::new(program);
        c.args(args)
            .envs(vars.iter().map(|(k, v)| (k, v)))
            .current_dir(cwd);
        let o = c.output().unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };

    // ---- Claude ----
    let d = Claude.detect(&real);
    println!("claude detection: {d:?}");
    assert!(d.usable());
    let acct = Account {
        dir: f.t.0.join("claude-account"),
        ..account(&f, "claude")
    };
    std::fs::create_dir_all(&acct.dir).unwrap();
    let inp = input(&f, Some(&acct), &cfg);
    let out = assemble(&Claude, &inp, &real).unwrap();
    println!("claude spec: {:#?}", out.spec);
    let plugin = inp.ctx.scratch.join("plugin");
    let (code, so, se) = run(
        &out.spec.program,
        &[
            "plugin".into(),
            "validate".into(),
            "--json".into(),
            s(&plugin),
        ],
        &out.spec.env,
        &f.cwd,
    );
    println!("claude plugin validate (plugin): {code:?}\n{so}\n{se}");
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&so).unwrap();
    assert_eq!(v["success"], true);
    assert_eq!(v["provides"]["skills"][0], "meninx-frontend:lint-fix");
    // The --mcp-config file has the plugin `.mcp.json` format: validate a copy.
    let probe = f.t.0.join("mcp-probe");
    std::fs::create_dir_all(probe.join(".claude-plugin")).unwrap();
    std::fs::write(
        probe.join(".claude-plugin").join("plugin.json"),
        r#"{"name":"meninx-mcp-probe","version":"1.0.0","description":"probe","author":{"name":"Meninx"}}"#,
    )
    .unwrap();
    std::fs::copy(inp.ctx.scratch.join("mcp.json"), probe.join(".mcp.json")).unwrap();
    let (code, so, se) = run(
        &out.spec.program,
        &[
            "plugin".into(),
            "validate".into(),
            "--json".into(),
            s(&probe),
        ],
        &out.spec.env,
        &f.cwd,
    );
    println!("claude plugin validate (mcp.json): {code:?}\n{so}\n{se}");
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&so).unwrap();
    assert_eq!(v["provides"]["mcpServers"][0]["name"], "docs");
    // Every generated flag is a documented flag of this version.
    let (_, help, _) = run(&out.spec.program, &["--help".into()], &out.spec.env, &f.cwd);
    // (`--append-system-prompt-file` has no own line in `--help`; it is listed as
    // `--append-system-prompt[-file]` and documented in the CLI reference.)
    for flag in [
        "--plugin-dir",
        "--mcp-config",
        "--append-system-prompt[-file]",
        "--name",
    ] {
        assert!(help.contains(flag), "{flag} in claude --help");
    }
    let (code, so, _) = run(
        &out.spec.program,
        &["auth".into(), "status".into(), "--json".into()],
        &out.spec.env,
        &f.cwd,
    );
    println!("claude auth status (scratch account): {code:?} {so}");
    assert_eq!(
        Claude.account_status(Some(&acct), &real),
        AccountStatus::LoggedOut
    );

    // ---- Codex ----
    let d = Codex.detect(&real);
    println!("codex detection: {d:?}");
    assert!(d.usable());
    let acct = Account {
        dir: f.t.0.join("codex-account"),
        ..account(&f, "codex")
    };
    std::fs::create_dir_all(&acct.dir).unwrap();
    let inp = input(&f, Some(&acct), &cfg);
    let out = assemble(&Codex, &inp, &real).unwrap();
    println!("codex spec: {:#?}", out.spec);
    let overrides: Vec<String> = out.spec.args[1..].iter().filter(|a| *a != "--sandbox" && *a != "workspace-write").cloned().collect(); // without --no-daemon and --sandbox
    let with = |pre: &[&str]| {
        let mut v: Vec<String> = pre.iter().map(|x| x.to_string()).collect();
        v.extend(overrides.iter().cloned());
        v
    };
    let (code, so, se) = run(
        &out.spec.program,
        &with(&["mcp", "list", "--json"]),
        &out.spec.env,
        &f.cwd,
    );
    println!("codex mcp list: {code:?}\n{so}\n{se}");
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&so).unwrap();
    assert_eq!(v[0]["name"], "docs");
    assert_eq!(v[0]["transport"]["command"], "node");
    assert_eq!(v[0]["transport"]["args"][2], "C:\\a b");
    let (code, so, se) = run(
        &out.spec.program,
        &with(&["debug", "prompt-input"]),
        &out.spec.env,
        &f.cwd,
    );
    assert_eq!(code, Some(0), "{se}");
    let items: serde_json::Value = serde_json::from_str(&so).unwrap();
    let dev: Vec<String> = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["role"] == "developer")
        .flat_map(|i| i["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|c| c["text"].as_str().map(str::to_owned))
        .collect();
    println!("codex developer messages: {}", dev.len());
    let ours = dev
        .iter()
        .find(|t| t.starts_with("Use pnpm."))
        .expect("developer_instructions present in the model input");
    println!("codex developer_instructions as rendered:\n{ours}");
    assert!(ours.contains("Say \"done\" at the end."));
    assert!(ours.contains("- lint-fix: Fix lint errors."));
    let (code, so, _) = run(
        &out.spec.program,
        &with(&["features", "list"]),
        &out.spec.env,
        &f.cwd,
    );
    assert_eq!(code, Some(0));
    println!(
        "codex features (skills/hooks/plugins):\n{}",
        so.lines()
            .filter(|l| l.contains("skill") || l.contains("hook") || l.starts_with("plugins"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let (_, help, _) = run(&out.spec.program, &["--help".into()], &out.spec.env, &f.cwd);
    assert!(help.contains("--no-daemon"));
    assert_eq!(Codex.account_status(Some(&acct), &real), AccountStatus::LoggedOut);
}

/// The profile's memory index goes into the instructions (before the bridge's text) only when
/// the agent has the bridge to read the files; the CLIs' own memories are off.
#[test]
fn memory_index_in_instructions() {
    let f = fixture("agents-memory");
    let mut cfg = Configuration::empty("team", "Team");
    cfg.memory = vec![meninx_core::memory::MemoryEntry {
        name: "deploy".into(),
        description: "how the docs site is deployed".into(),
    }];
    let mut inp = input(&f, None, &cfg);
    let read = |inp: &SessionInput<'_>| {
        assemble(&Claude, inp, &f.env).unwrap();
        std::fs::read_to_string(inp.ctx.scratch.join("instructions.md")).unwrap_or_default()
    };
    assert!(!read(&inp).contains("Profile memory"), "no bridge, no memory tools");
    inp.bridge = Some(Bridge {
        server: McpServer {
            name: "meninx".into(),
            command: "meninx-server".into(),
            args: vec!["mcp".into()],
            env: Vec::new(),
        },
        env: Vec::new(),
        instructions: "## Meninx".into(),
        hooks: HookTargets::default(),
    });
    let text = read(&inp);
    let m = text.find("## Profile memory").expect("memory index");
    assert!(m < text.find("## Meninx").unwrap(), "{text}");
    assert!(text.contains("- `memory/deploy.md`: how the docs site is deployed"), "{text}");
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert_eq!(env_of(&out.spec, "CLAUDE_CODE_DISABLE_AUTO_MEMORY"), Some("1"));
}

/// The profile's secrets: in the environment of every provider, only their names in the
/// instructions.
#[test]
fn secrets_in_env_names_in_instructions() {
    let f = fixture("agents-secrets");
    let cfg = Configuration::empty("team", "Team");
    let inp = input(&f, None, &cfg).with_secrets(vec![
        ("DEPLOY_PASSWORD".into(), "s3cr=t".into()),
        ("API_TOKEN".into(), "tok".into()),
    ]);
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert_eq!(env_of(&out.spec, "DEPLOY_PASSWORD"), Some("s3cr=t"));
    assert_eq!(env_of(&out.spec, "API_TOKEN"), Some("tok"));
    let text = std::fs::read_to_string(inp.ctx.scratch.join("instructions.md")).unwrap();
    assert!(text.contains("## Profile secrets"), "{text}");
    assert!(text.contains("`API_TOKEN`, `DEPLOY_PASSWORD`"), "{text}");
    assert!(!text.contains("s3cr=t") && !text.contains("tok\n"), "{text}");
    let out = assemble(&Shell, &inp, &f.env).unwrap();
    assert_eq!(env_of(&out.spec, "DEPLOY_PASSWORD"), Some("s3cr=t"));
}

/// `${secret:NAME}` in an MCP server's args and env: filled in from the profile's secrets; a
/// server whose secret is missing is left out with a note.
#[test]
fn mcp_secret_references() {
    let f = fixture("agents-mcp-secrets");
    let mut cfg = Configuration::empty("team", "Team");
    cfg.mcp_servers = vec![
        McpServer {
            name: "remote".into(),
            command: "npx".into(),
            args: vec!["mcp-remote".into(), "--header".into(), "Authorization:Bearer ${secret:API_TOKEN}".into()],
            env: vec![("KEY".into(), "${secret:API_TOKEN}-${secret:REGION}".into()), ("PLAIN".into(), "${AUTH}".into())],
        },
        McpServer {
            name: "missing".into(),
            command: "x".into(),
            args: Vec::new(),
            env: vec![("K".into(), "${secret:NOPE}".into())],
        },
    ];
    let inp = input(&f, None, &cfg)
        .with_secrets(vec![("API_TOKEN".into(), "tok".into()), ("REGION".into(), "eu".into())]);
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(inp.ctx.scratch.join("mcp.json")).unwrap()).unwrap();
    let remote = &v["mcpServers"]["remote"];
    assert_eq!(remote["args"][2], "Authorization:Bearer tok");
    assert_eq!(remote["env"]["KEY"], "tok-eu");
    assert_eq!(remote["env"]["PLAIN"], "${AUTH}", "other references stay for the program");
    assert!(v["mcpServers"].get("missing").is_none());
    assert!(
        out.notes.iter().any(|n| n.contains("\"missing\"") && n.contains("NOPE") && !n.contains("tok")),
        "{:?}",
        out.notes
    );
}

/// Claude hooks: `--settings <scratch>/settings.json` with exec-form entries (the hook program
/// plus `hook --provider claude <event>`), only with a hook program; hook input -> events;
/// a deny -> Claude's PreToolUse JSON, anything else -> silent exit 0.
#[test]
fn claude_hooks() {
    let f = fixture("agents-claude-hooks");
    let cfg = Configuration::empty("plain", "Plain");
    let program = f.bin.join(exe("meninx-server"));
    let mut inp = input(&f, None, &cfg);
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    assert!(!out.spec.args.contains(&"--settings".to_owned()), "no bridge, no hooks");
    inp.bridge = Some(Bridge {
        server: McpServer {
            name: "meninx".into(),
            command: s(&program),
            args: vec!["mcp".into()],
            env: Vec::new(),
        },
        env: vec![("MENINX_SESSION_ID".into(), "s1".into())],
        instructions: "## Meninx".into(),
        hooks: HookTargets {
            program: Some(program.clone()),
            trusted_mcp: Some("meninx-bridge".into()),
            trust_dirs: Vec::new(),
        },
    });
    let out = assemble(&Claude, &inp, &f.env).unwrap();
    let settings = inp.ctx.scratch.join("settings.json");
    let i = out.spec.args.iter().position(|a| a == "--settings").expect("--settings");
    assert_eq!(out.spec.args[i + 1], s(&settings));
    assert_eq!(env_of(&out.spec, "MENINX_SESSION_ID"), Some("s1"));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "Stop",
        "Notification",
        "PreToolUse",
        "SubagentStart",
        "SubagentStop",
    ] {
        let h = &v["hooks"][event][0]["hooks"][0];
        assert_eq!(h["type"], "command", "{event}");
        assert_eq!(h["command"], s(&program), "{event}");
        assert_eq!(h["args"], serde_json::json!(["hook", "--provider", "claude", event]));
    }
    assert_eq!(v["hooks"]["PreToolUse"][0].get("matcher"), None, "every tool");
    // The bridge's tools are pre-allowed: Meninx asks itself (docs/approvals.md).
    assert_eq!(v["permissions"]["allow"], serde_json::json!(["mcp__meninx-bridge"]));
    assert_eq!(
        v["hooks"]["Notification"][0]["matcher"],
        "permission_prompt|elicitation_dialog"
    );

    let p = |e: &str, j: serde_json::Value| Claude.parse_hook(e, j.to_string().as_bytes());
    assert_eq!(p("Stop", serde_json::json!({})), Some(HookEvent::Stopped));
    assert_eq!(p("UserPromptSubmit", serde_json::json!({"prompt": "x"})), Some(HookEvent::PromptSubmitted { prompt: Some("x".into()) }));
    assert_eq!(p("UserPromptSubmit", serde_json::json!({})), Some(HookEvent::PromptSubmitted { prompt: None }));
    assert_eq!(
        p("Notification", serde_json::json!({"notification_type": "permission_prompt"})),
        Some(HookEvent::NeedsInput { permission: true })
    );
    assert_eq!(p("Notification", serde_json::json!({"notification_type": "idle_prompt"})), None);
    assert_eq!(
        p("PreToolUse", serde_json::json!({"tool_name": "Write", "tool_input": {"file_path": "C:/w/a.rs"}})),
        Some(HookEvent::PreTool(ToolUse::Edit {
            tool: "Write".into(),
            paths: vec!["C:/w/a.rs".into()]
        }))
    );
    assert_eq!(
        p("PreToolUse", serde_json::json!({"tool_name": "Bash", "cwd": "C:/w", "tool_input": {"command": "ls"}})),
        Some(HookEvent::PreTool(ToolUse::Shell {
            tool: "Bash".into(),
            command: "ls".into(),
            cwd: Some("C:/w".into()),
        }))
    );
    assert_eq!(
        p("PreToolUse", serde_json::json!({"tool_name": "Agent", "tool_input": {"run_in_background": true}})),
        Some(HookEvent::PreTool(ToolUse::Other { tool: "Agent".into() }))
    );
    assert_eq!(
        p("SubagentStart", serde_json::json!({"agent_id": "a1", "agent_type": "Explore"})),
        Some(HookEvent::BackgroundStarted { id: "a1".into() })
    );
    assert_eq!(
        p("SubagentStop", serde_json::json!({"agent_id": "a1"})),
        Some(HookEvent::BackgroundEnded { id: "a1".into() })
    );
    assert_eq!(p("SubagentStart", serde_json::json!({})), None, "no id: cannot pair");
    assert_eq!(p("SubagentStop", serde_json::json!({"agent_id": ""})), None);
    assert_eq!(Claude.parse_hook("Stop", b"not json"), Some(HookEvent::Stopped));
    let id = "0f8e2a4c-1b3d-4e5f-8a7b-9c0d1e2f3a4b";
    assert_eq!(
        p("SessionStart", serde_json::json!({"session_id": id, "source": "clear"})),
        Some(HookEvent::SessionStart { conversation: Some(id.into()), transcript: None })
    );
    assert_eq!(
        p("SessionStart", serde_json::json!({"session_id": "../../x"})),
        Some(HookEvent::SessionStart { conversation: None, transcript: None }),
        "not a session id"
    );
    // The transcript the server reads what still runs from: an absolute `.jsonl` only.
    let dir = std::env::temp_dir();
    let t = dir.join(format!("{id}.jsonl")).display().to_string();
    assert_eq!(
        p("SessionStart", serde_json::json!({"session_id": id, "transcript_path": t})),
        Some(HookEvent::SessionStart { conversation: Some(id.into()), transcript: Some(t.clone()) })
    );
    assert_eq!(
        p("SessionStart", serde_json::json!({"session_id": id, "transcript_path": "x.jsonl"})),
        Some(HookEvent::SessionStart { conversation: Some(id.into()), transcript: None }),
        "relative"
    );
    let notes = dir.join("notes.txt").display().to_string();
    assert_eq!(
        p("SessionStart", serde_json::json!({"session_id": id, "transcript_path": notes})),
        Some(HookEvent::SessionStart { conversation: Some(id.into()), transcript: None }),
        "not a transcript"
    );
    assert_eq!(Claude.background_running(std::path::Path::new(&notes)), None);
    let empty = dir.join(format!("meninx-bg-{}.jsonl", std::process::id()));
    assert_eq!(Claude.background_running(&empty), None, "missing");
    std::fs::write(&empty, "").unwrap();
    assert_eq!(Claude.background_running(&empty), Some(Vec::new()));
    let _ = std::fs::remove_file(&empty);
    assert_eq!(Claude.parse_hook("Nope", b"{}"), None);

    assert_eq!(Claude.hook_reply("PreToolUse", &HookDecision::NoOpinion), HookReply::default());
    let r = Claude.hook_reply(
        "PreToolUse",
        &HookDecision::Deny {
            reason: "P writes here".into(),
        },
    );
    assert_eq!(r.exit_code, 0);
    let v: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(v["hookSpecificOutput"]["permissionDecisionReason"], "P writes here");
    // A deny only means something for PreToolUse.
    assert_eq!(Claude.hook_reply("Stop", &HookDecision::Deny { reason: "x".into() }), HookReply::default());
    // Codex: hooks come from the account integration, never per session.
    assert_eq!(Codex.hook_caps().guard_edits, Support::Native);
    let out = assemble(&Codex, &inp, &f.env).unwrap();
    assert!(
        !out.spec.args.iter().any(|a| a.starts_with("hooks") || a == "--settings"),
        "{:?}",
        out.spec.args
    );
}

/// Claude Code's account integration: Meninx's folders trusted in the account's `.claude.json`
/// (the rest of the file kept), a trusted parent covers its children, a repository registered
/// later makes it outdated, uninstall clears only the trust Meninx set.
#[test]
fn claude_integration() {
    let f = fixture("agents-claude-integration");
    let acct = account(&f, "claude");
    std::fs::create_dir_all(&acct.dir).unwrap();
    assert!(Claude.capabilities().integration && !Claude.integration_hooks() && Claude.integration_follows_folders());
    let data = f.t.0.join("데이터");
    let repo = f.t.0.join("repo");
    let own = f.t.0.join("mine");
    let key = |p: &Path| p.display().to_string().replace('\\', "/");
    let file = acct.dir.join(".claude.json");
    let before = serde_json::json!({
        "numStartups": 3,
        "projects": { key(&own): {"hasTrustDialogAccepted": true, "allowedTools": ["x"]} }
    });
    std::fs::write(&file, before.to_string()).unwrap();
    let mut targets = HookTargets {
        program: None,
        trusted_mcp: None,
        trust_dirs: vec![data.clone(), own.join("sub")],
    };
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Missing);
    assert_eq!(Claude.integration_install(Some(&acct), &targets).unwrap(), IntegrationReport::default());
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Installed);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["numStartups"], 3);
    assert_eq!(v["projects"][key(&data)]["hasTrustDialogAccepted"], true);
    assert_eq!(v["projects"][key(&own)]["allowedTools"][0], "x");
    assert!(v["projects"].get(key(&own.join("sub"))).is_none(), "under a trusted folder: {v}");
    // A repository registered later: outdated until installed again.
    targets.trust_dirs.push(repo.clone());
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Outdated);
    Claude.integration_install(Some(&acct), &targets).unwrap();
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Installed);
    // Uninstall: Meninx's trust goes, the user's stays.
    Claude.integration_uninstall(Some(&acct)).unwrap();
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Missing);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["projects"][key(&own)]["hasTrustDialogAccepted"], true);
    assert_eq!(v["projects"][key(&repo)]["hasTrustDialogAccepted"], false);
    // No file yet (an account never started): created.
    std::fs::remove_file(&file).unwrap();
    Claude.integration_install(Some(&acct), &targets).unwrap();
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::Installed);
}

/// Codex's account integration: Meninx's entries in `CODEX_HOME/hooks.json` next to the user's
/// own hooks (kept), status (missing / installed / outdated), uninstall; Codex hook input.
#[test]
fn codex_integration() {
    let f = fixture("agents-codex-integration");
    let acct = account(&f, "codex");
    std::fs::create_dir_all(&acct.dir).unwrap();
    // Windows: a sandbox counts as set up, so install never starts the real (UAC) setup here.
    std::fs::write(acct.dir.join("config.toml"), "[windows]\nsandbox = \"unelevated\"\n").unwrap();
    let program = f.bin.join(exe("meninx-server"));
    let targets = HookTargets {
        program: Some(program.clone()),
        trusted_mcp: None,
        trust_dirs: Vec::new(),
    };
    assert!(Codex.capabilities().integration && Codex.integration_hooks());
    // Claude Code's integration trusts folders: none given, nothing to do.
    assert_eq!(Claude.integration_status(Some(&acct), &targets), IntegrationStatus::NotNeeded);
    assert_eq!(Codex.integration_status(Some(&acct), &targets), IntegrationStatus::Missing);
    // The user's own hook stays.
    let own = serde_json::json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "notify-me"}]}]}, "description": "mine"});
    std::fs::write(acct.dir.join("hooks.json"), own.to_string()).unwrap();
    let r = Codex.integration_install(Some(&acct), &targets).unwrap();
    assert_eq!(r.approve_with.as_deref(), Some("/hooks"));
    assert_eq!(Codex.integration_status(Some(&acct), &targets), IntegrationStatus::Installed);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(acct.dir.join("hooks.json")).unwrap()).unwrap();
    assert_eq!(v["description"], "mine");
    let stop = v["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "{v}");
    assert_eq!(stop[0]["hooks"][0]["command"], "notify-me");
    let pre = &v["hooks"]["PreToolUse"][0];
    assert_eq!(pre["matcher"], "apply_patch|Edit|Write|Bash|exec_command|shell|PowerShell");
    let cmd = pre["hooks"][0]["command"].as_str().unwrap();
    assert!(cmd.ends_with(" hook --provider codex PreToolUse"), "{cmd}");
    assert!(cmd.starts_with('"'), "a path with blanks is quoted: {cmd}");
    // Installing again replaces Meninx's entries instead of adding more.
    Codex.integration_install(Some(&acct), &targets).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(acct.dir.join("hooks.json")).unwrap()).unwrap();
    assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
    // Another program (Meninx moved): outdated.
    let moved = HookTargets {
        program: Some(f.t.0.join("elsewhere").join(exe("meninx-server"))),
        trusted_mcp: None,
        trust_dirs: Vec::new(),
    };
    assert_eq!(Codex.integration_status(Some(&acct), &moved), IntegrationStatus::Outdated);
    // An older install's tool hook time limit (330 s): outdated; installing again fixes it.
    assert_eq!(pre["hooks"][0]["timeout"], crate::hooks::TOOL_HOOK_SECS);
    let mut old = v.clone();
    old["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"] = 330.into();
    std::fs::write(acct.dir.join("hooks.json"), old.to_string()).unwrap();
    assert_eq!(Codex.integration_status(Some(&acct), &targets), IntegrationStatus::Outdated);
    Codex.integration_install(Some(&acct), &targets).unwrap();
    assert_eq!(Codex.integration_status(Some(&acct), &targets), IntegrationStatus::Installed);
    Codex.integration_uninstall(Some(&acct)).unwrap();
    assert_eq!(Codex.integration_status(Some(&acct), &targets), IntegrationStatus::Missing);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(acct.dir.join("hooks.json")).unwrap()).unwrap();
    assert_eq!(v, own, "only the user's hooks are left");

    // Hook input.
    let patch = serde_json::json!({
        "cwd": f.cwd.display().to_string(),
        "tool_name": "apply_patch",
        "tool_input": {"command": ["apply_patch", "*** Begin Patch
*** Update File: src/a.rs
@@
-x
+y
*** Add File: b.rs
+z
*** End Patch
"]},
    });
    assert_eq!(
        Codex.parse_hook("PreToolUse", patch.to_string().as_bytes()),
        Some(HookEvent::PreTool(ToolUse::Edit {
            tool: "apply_patch".into(),
            paths: vec![
                f.cwd.join("src/a.rs").display().to_string(),
                f.cwd.join("b.rs").display().to_string(),
            ],
        }))
    );
    assert_eq!(Codex.parse_hook("PermissionRequest", b"{}"), Some(HookEvent::NeedsInput { permission: true }));
    assert_eq!(Codex.parse_hook("Stop", b"{}"), Some(HookEvent::Stopped));
    let deny = Codex.hook_reply("PreToolUse", &HookDecision::Deny { reason: "r".into() });
    let v: serde_json::Value = serde_json::from_str(&deny.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
}

/// Background tasks still running, from a transcript shaped like Claude Code 2.1.331's.
#[test]
fn claude_background_tasks() {
    let note = |id: &str, status: &str| {
        format!("<task-notification>\n<task-id>{id}</task-id>\n<tool-use-id>toolu_1</tool-use-id>\n<status>{status}</status>\n<summary>x</summary>\n</task-notification>")
    };
    let enqueue = |id: &str, status: &str| {
        serde_json::json!({"type": "queue-operation", "operation": "enqueue", "content": note(id, status)}).to_string()
    };
    let lines = [
        // Two background shells (one moved there at its timeout) and a background agent.
        r#"{"type":"user","message":{"content":[]},"toolUseResult":{"stdout":"","backgroundTaskId":"b1"}}"#.to_owned(),
        r#"{"type":"user","message":{"content":[]},"toolUseResult":{"stdout":"","backgroundTaskId":"b2","timedOutAfterMs":120000}}"#.to_owned(),
        r#"{"type":"user","message":{"content":[]},"toolUseResult":{"isAsync":true,"status":"async_launched","agentId":"a1"}}"#.to_owned(),
        r#"{"type":"user","message":{"content":[]},"toolUseResult":{"stdout":"plain foreground"}}"#.to_owned(),
        // A subagent's own background shell is not the main conversation's.
        r#"{"type":"user","isSidechain":true,"toolUseResult":{"backgroundTaskId":"s1"}}"#.to_owned(),
        // Text that only mentions the markers (a command, its output) changes nothing.
        serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "input": {"command": note("b1", "completed")}}]}}).to_string(),
        serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": note("b1", "completed")}]}, "toolUseResult": {"stdout": note("b1", "completed")}}).to_string(),
    ]
    .join("\n");
    let run = crate::claude::background_running;
    assert_eq!(run(&lines), ["b1", "b2", "a1"]);

    // b1 ends (queued the moment it ends), a1 fails, b2 is stopped with TaskStop.
    let ended = [
        lines.clone(),
        enqueue("b1", "completed"),
        serde_json::json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": note("a1", "failed"), "commandMode": "task-notification"}}).to_string(),
    ]
    .join("\n");
    assert_eq!(run(&ended), ["b2"]);
    let stopped = format!(
        "{ended}\n{}",
        r#"{"type":"user","message":{"content":[]},"toolUseResult":{"message":"Successfully stopped task: b2","task_id":"b2","task_type":"local_bash"}}"#
    );
    assert!(run(&stopped).is_empty());
    // Older CLIs delivered the notification as a user message; "running" is no end.
    let older = format!(
        "{lines}\n{}\n{}",
        serde_json::json!({"type": "user", "message": {"content": note("b2", "completed")}}),
        enqueue("a1", "running"),
    );
    assert_eq!(run(&older), ["b1", "a1"]);
    // A restarted CLI ends the tasks its previous process left in one notification.
    let orphans = format!(
        "{lines}\n{}",
        serde_json::json!({"type": "queue-operation", "operation": "enqueue", "content":
            "<task-notification>\n<task-id>b1</task-id>\n<task-id>a1</task-id>\n<task-id>__orphan_summary__:shell</task-id>\n<status>stopped</status>\n<summary>2 background shell command tasks didn't finish before the previous session ended.</summary>\n</task-notification>"}),
    );
    assert_eq!(run(&orphans), ["b2"]);

    // The Stop hook reads the transcript it is given; without one it says nothing about tasks.
    let t = TempDir::new("bgtasks");
    let file = t.0.join("t.jsonl");
    std::fs::write(&file, &lines).unwrap();
    let stop = |j: serde_json::Value| Claude.parse_hook("Stop", j.to_string().as_bytes());
    assert_eq!(
        stop(serde_json::json!({"transcript_path": file})),
        Some(HookEvent::StoppedRunning {
            background: vec!["b1".into(), "b2".into(), "a1".into()]
        })
    );
    assert_eq!(stop(serde_json::json!({"transcript_path": t.0.join("gone.jsonl")})), Some(HookEvent::Stopped));
    assert_eq!(stop(serde_json::json!({"transcript_path": ""})), Some(HookEvent::Stopped));
}

/// A handoff export starts at the last compaction (its summary first), keeps texts whole,
/// and reads as Markdown.
#[test]
fn claude_handoff_transcript() {
    let long = "y".repeat(5000);
    let lines = [
        r#"{"type":"user","message":{"role":"user","content":"before the first compaction"},"timestamp":"t0"}"#.to_owned(),
        r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted"}"#.to_owned(),
        r#"{"type":"user","message":{"role":"user","content":"old summary"}}"#.to_owned(),
        r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted"}"#.to_owned(),
        r#"{"type":"user","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"role":"user","content":"This session is being continued. Summary: x"},"timestamp":"t5"}"#.to_owned(),
        format!(r#"{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"{long}"}},{{"type":"tool_use","name":"Read","input":{{"file":"a"}}}}]}},"timestamp":"t6"}}"#),
    ]
    .join("\n");
    let (entries, compacted) = crate::claude::handoff_entries(&lines);
    assert!(compacted);
    let roles: Vec<&str> = entries.iter().map(|e| e.role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant", "tool"]);
    assert!(entries[0].text.starts_with("This session is being continued"));
    assert_eq!(entries[1].text, long, "texts are kept whole");
    let md = crate::HandoffTranscript { entries, compacted }.markdown("claude", "c1");
    assert!(md.contains("last compaction") && md.contains("## user · t5") && md.contains("> call Read"));
    assert!(!md.contains("before the first compaction") && !md.contains("old summary"));

    let (all, compacted) = crate::claude::handoff_entries(r#"{"type":"user","message":{"role":"user","content":"hi"}}"#);
    assert!(!compacted);
    assert_eq!(all.len(), 1);
}

#[test]
fn claude_transcripts() {
    let lines = [
        r#"{"type":"summary","summary":"x"}"#,
        r#"{"type":"user","message":{"role":"user","content":"fix the bug"},"timestamp":"t1"}"#,
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"meta"}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Looking."},{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]},"timestamp":"t2"}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":[{"type":"text","text":"a.rs"}]}]},"timestamp":"t3"}"#,
        r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","content":[{"type":"text","text":"subagent"}]}}"#,
        "not json",
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Done."}]},"timestamp":"t4"}"#,
    ]
    .join("\n");
    let all = crate::claude::parse_transcript(&lines, 100);
    let got: Vec<(&str, &str, &str)> = all.iter().map(|e| (e.role.as_str(), e.text.as_str(), e.at.as_str())).collect();
    assert_eq!(
        got,
        [
            ("user", "fix the bug", "t1"),
            ("assistant", "Looking.", "t2"),
            ("tool", r#"call Bash {"command":"ls"}"#, "t2"),
            ("tool", "result: a.rs", "t3"),
            ("assistant", "Done.", "t4"),
        ]
    );
    let last = crate::claude::parse_transcript(&lines, 2);
    assert_eq!(last.len(), 2);
    assert_eq!(last[1].text, "Done.");
    let long = format!(r#"{{"type":"user","message":{{"role":"user","content":"{}"}}}}"#, "x".repeat(5000));
    assert!(crate::claude::parse_transcript(&long, 1)[0].text.ends_with("…(shortened)"));

    // Read from the account's projects folder; other CLIs cannot.
    let t = TempDir::new("transcript");
    let id = "0c6f3a1e-2b4d-4e5f-8a9b-1c2d3e4f5a6b";
    let dir = t.0.join("projects").join("C--w");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), &lines).unwrap();
    let acct = Account {
        provider: "claude".into(),
        slug: "a".into(),
        name: "a".into(),
        dir: t.0.clone(),
        created_at: 0,
    };
    let r = Claude.transcript(Some(&acct), id, Path::new("."), 10).unwrap().unwrap();
    assert_eq!(r.len(), 5);
    assert!(Claude.transcript(Some(&acct), "nope", Path::new("."), 10).unwrap().is_err());
    assert!(Shell.transcript(None, id, Path::new("."), 10).is_none());
    assert_eq!(Claude.interrupt_keys(), Some(&b"\x1b"[..]));
    assert!(Claude.steers() && !Shell.steers());
}

/// Codex's rollouts (v 0.160 records): user / assistant messages without Codex's own context,
/// tool calls and outputs, compactions; read by thread id or a placeholder.
#[test]
fn codex_transcripts() {
    use crate::codex::parse_rollout;
    let lines = [
        r#"{"timestamp":"t0","type":"session_meta","payload":{"id":"x","cwd":"C:\\w"}}"#,
        r#"{"timestamp":"t1","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"<permissions instructions>p</permissions instructions>"}]}}"#,
        r##"{"timestamp":"t1","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for C:\\w\n\n<INSTRUCTIONS>x</INSTRUCTIONS>"}]}}"##,
        r#"{"timestamp":"t1","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>\n  <cwd>C:\\w</cwd>\n</environment_context>"}]}}"#,
        r#"{"timestamp":"t2","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the bug"}]}}"#,
        r#"{"timestamp":"t2","type":"event_msg","payload":{"type":"user_message","message":"fix the bug"}}"#,
        r#"{"timestamp":"t3","type":"response_item","payload":{"type":"reasoning","summary":[],"encrypted_content":"x"}}"#,
        r#"{"timestamp":"t3","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Looking."}],"phase":"commentary"}}"#,
        r#"{"timestamp":"t4","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"ls\"]}","call_id":"c1"}}"#,
        r#"{"timestamp":"t4","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"a.rs"}}"#,
        r#"{"timestamp":"t5","type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"text(1)","call_id":"c2"}}"#,
        r#"{"timestamp":"t5","type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"c2","output":[{"type":"input_text","text":"done"}]}}"#,
        r#"{"timestamp":"t6","type":"compacted","payload":{"message":"S1","replacement_history":[{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>e</environment_context>"}]},{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the bug"}]},{"type":"message","role":"user","content":[{"type":"input_text","text":"Summary: half done"}]}]}}"#,
        r#"{"timestamp":"t7","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"go on"}]}}"#,
        r#"{"timestamp":"t8","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done."}]}}"#,
        "not json",
    ]
    .join("\n");
    let got = |e: &[TranscriptEntry]| e.iter().map(|e| (e.role.clone(), e.text.clone())).collect::<Vec<_>>();
    let pair = |r: &str, t: &str| (r.to_owned(), t.to_owned());
    let (all, compacted) = parse_rollout(&lines, 4000, 300, false);
    assert!(!compacted);
    assert_eq!(
        got(&all),
        [
            pair("user", "fix the bug"),
            pair("assistant", "Looking."),
            pair("tool", r#"call shell {"command":["ls"]}"#),
            pair("tool", "result: a.rs"),
            pair("tool", "call exec text(1)"),
            pair("tool", "result: done"),
            pair("user", "[conversation compacted; summary]\nS1"),
            pair("user", "go on"),
            pair("assistant", "Done."),
        ]
    );
    assert_eq!(all[0].at, "t2");
    // From the last compaction: what the model kept, then what followed.
    let (tail, compacted) = parse_rollout(&lines, usize::MAX, 1000, true);
    assert!(compacted);
    assert_eq!(
        got(&tail),
        [pair("user", "fix the bug"), pair("user", "Summary: half done"), pair("user", "go on"), pair("assistant", "Done.")]
    );
    // A compaction without its replacement history: its summary.
    let old = r#"{"timestamp":"t1","type":"compacted","payload":{"message":"S0"}}"#;
    assert_eq!(got(&parse_rollout(old, 4000, 300, true).0), [pair("user", "[conversation compacted; summary]\nS0")]);

    // Read from the account's sessions folder, by thread id or by the start placeholder.
    let t = TempDir::new("codex-transcript");
    let id = "01a10fb8-3fd2-7951-9c38-d8a5f4fdefaa";
    let cwd = t.0.join("w");
    let day = t.0.join("sessions").join("2026").join("11").join("25");
    std::fs::create_dir_all(&day).unwrap();
    let meta = format!(
        r#"{{"timestamp":"t0","type":"session_meta","payload":{{"id":"{id}","cwd":{}}}}}"#,
        serde_json::Value::String(cwd.display().to_string())
    );
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        - 2000;
    std::fs::write(day.join(format!("rollout-2026-11-25T10-00-00-{id}.jsonl")), format!("{meta}\n{lines}")).unwrap();
    let acct = Account {
        provider: "codex".into(),
        slug: "a".into(),
        name: "a".into(),
        dir: t.0.clone(),
        created_at: 0,
    };
    let codex = crate::codex::Codex;
    assert!(codex.reads_transcripts());
    let r = codex.transcript(Some(&acct), id, &cwd, 2).unwrap().unwrap();
    assert_eq!(got(&r), [pair("user", "go on"), pair("assistant", "Done.")]);
    let placeholder = format!("started:{since}");
    let h = codex.handoff_transcript(Some(&acct), &placeholder, &cwd).unwrap().unwrap();
    assert!(h.compacted && h.entries.len() == 4);
    assert!(codex.transcript(Some(&acct), &placeholder, &t.0.join("other"), 5).unwrap().is_err());
    let missing = "01a10fb8-3fd2-7951-9c38-d8a5f4fdefab";
    std::fs::write(day.join(format!("rollout-2026-11-25T10-00-00-{missing}.jsonl.zst")), b"x").unwrap();
    let e = codex.transcript(Some(&acct), missing, &cwd, 5).unwrap().unwrap_err();
    assert!(e.contains("compressed"), "{e}");
    assert!(codex.transcript(Some(&acct), "nope", &cwd, 5).unwrap().is_err());
}

#[test]
fn codex_windows_sandbox_readiness() {
    use crate::codex::sandbox_ready_in as ready;
    let f = fixture("agents-codex-sandbox");
    let acct = account(&f, "codex");
    std::fs::create_dir_all(&acct.dir).unwrap();
    let cfg = |t: &str| std::fs::write(acct.dir.join("config.toml"), t).unwrap();
    assert!(ready(Some(&acct), false), "only Windows needs it");
    assert!(!ready(Some(&acct), true), "no config: not set up");
    cfg("[windows]\nsandbox = \"elevated\"\n");
    assert!(!ready(Some(&acct), true), "elevated without its setup marker");
    std::fs::create_dir_all(acct.dir.join(".sandbox")).unwrap();
    std::fs::write(acct.dir.join(".sandbox").join("setup_marker.json"), "{}").unwrap();
    assert!(ready(Some(&acct), true));
    cfg("[windows]\nsandbox = \"unelevated\"\n");
    assert!(ready(Some(&acct), true), "the user's other choice");
    cfg("sandbox_mode = \"read-only\"\n");
    assert!(ready(Some(&acct), true), "the user's own sandbox_mode");
}

#[test]
fn session_titles() {
    // Default: the prompt's first line; CLI commands name nothing (Claude, Codex).
    let decl = DeclarativeProvider::new(
        DeclarativeSpec::parse("id = \"x\"\nname = \"X\"\nprogram = \"x\"\n").unwrap(),
    );
    assert_eq!(decl.prompt_title("/clear").as_deref(), Some("/clear"));
    assert!(!decl.names_conversations());
    assert_eq!(decl.conversation_title(None, "id"), None);
    for p in [&Claude as &dyn AgentProvider, &Codex] {
        assert_eq!(p.prompt_title("로그인 버그 고쳐줘\n자세히는..").as_deref(), Some("로그인 버그 고쳐줘"));
        assert_eq!(p.prompt_title("/model"), None, "{}", p.id());
        assert_eq!(p.prompt_title("!ls"), None, "{}", p.id());
        assert!(p.names_conversations());
    }

    // Claude: the last ai-title / custom-title of the transcript (v 2.1.3xx lines).
    let t = crate::claude::transcript_title(
        "{\"type\":\"user\",\"message\":{\"content\":\"x\"}}\n\
         {\"type\":\"ai-title\",\"aiTitle\":\"libcef.dll 누락 오류\",\"sessionId\":\"s\"}\n\
         {\"type\":\"assistant\"}\n",
    );
    assert_eq!(t.as_deref(), Some("libcef.dll 누락 오류"));
    let t = crate::claude::transcript_title(
        "{\"type\":\"ai-title\",\"aiTitle\":\"a\"}\n{\"type\":\"custom-title\",\"customTitle\":\"b\"}\n",
    );
    assert_eq!(t.as_deref(), Some("b"), "a later /rename wins");
    assert_eq!(crate::claude::transcript_title("{\"type\":\"user\"}\n"), None);

    let dir = TempDir::new("titles");
    let home = dir.0.join("claude");
    let id = "0d50bd42-9d2c-4ff8-9e4f-f49fede9cd52";
    std::fs::create_dir_all(home.join("projects/C--w")).unwrap();
    std::fs::write(
        home.join(format!("projects/C--w/{id}.jsonl")),
        "{\"type\":\"ai-title\",\"aiTitle\":\"세션 제목 자동 요약\"}\n",
    )
    .unwrap();
    let acct = Account { provider: "claude".into(), slug: "a".into(), name: "a".into(), dir: home.clone(), created_at: 0 };
    assert_eq!(Claude.conversation_title(Some(&acct), id).as_deref(), Some("세션 제목 자동 요약"));
    assert_eq!(Claude.conversation_title(Some(&acct), "../x"), None, "not a session id");

    // Codex: the thread's last thread_name in session_index.jsonl (v 0.172.0).
    let index = "{\"id\":\"01a1\",\"thread_name\":\"Fix node-pty build\",\"updated_at\":\"t\"}\n\
                 {\"id\":\"01a2\",\"thread_name\":\"안녕?\",\"updated_at\":\"t\"}\n\
                 {\"id\":\"01a1\",\"thread_name\":\"Fix node-pty Python build error\",\"updated_at\":\"t\"}\n";
    assert_eq!(crate::codex::thread_name(index, "01a1").as_deref(), Some("Fix node-pty Python build error"));
    assert_eq!(crate::codex::thread_name(index, "01a2").as_deref(), Some("안녕?"));
    assert_eq!(crate::codex::thread_name(index, "01a"), None);
    let home = dir.0.join("codex");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("session_index.jsonl"), index).unwrap();
    let acct = Account { provider: "codex".into(), slug: "a".into(), name: "a".into(), dir: home, created_at: 0 };
    assert_eq!(Codex.conversation_title(Some(&acct), "01a2").as_deref(), Some("안녕?"));
    // Only a UUID (Codex's thread ids are): it also becomes `codex resume <id>`.
    let thread = "019a1b2c-3d4e-7f80-9a1b-2c3d4e5f6a7b";
    assert_eq!(
        Codex.parse_hook("SessionStart", format!(r#"{{"session_id":"{thread}"}}"#).as_bytes()),
        Some(HookEvent::SessionStart { conversation: Some(thread.into()), transcript: None })
    );
    assert_eq!(
        Codex.parse_hook("SessionStart", br#"{"session_id":"01a2-77"}"#),
        Some(HookEvent::SessionStart { conversation: None, transcript: None })
    );
    assert_eq!(
        Codex.parse_hook("UserPromptSubmit", br#"{"prompt":"hi"}"#),
        Some(HookEvent::PromptSubmitted { prompt: Some("hi".into()) })
    );
}
