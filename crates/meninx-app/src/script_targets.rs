//! App script steps for mixed work targets (`docs/work-targets.md`, `target_pick.rs`,
//! `target_bar.rs`): the new-session dialog's target list, the 작업 대상 선택 picker (a
//! repository opened with its radios, an original repository, a folder typed and chosen, its
//! sub-folders locked), a session made of all three, the side panel's 작업 대상 dropdown (a
//! folder shows only 탐색기), the session settings' add mode and a profile's 기본 작업 대상
//! (picked, saved, then the new-session dialog's first targets). Screenshots `targets_*`
//! (Korean `ko_targets_*`).
//! `MENINX_APP_SCRIPT_ONLY=targets` runs startup, these steps and the server stop.
//! A child module of `script.rs`: it uses the script's helpers.

use super::new_repos_steps::NStep;
use super::*;
use crate::pc::Pc;
use crate::target_pick::{Containers, HostStage, Node, Place, RepoUse, TpFor, TpMsg};

const TITLE: &str = "mixed targets";

#[derive(Debug, Clone)]
pub(super) enum TStep {
    /// A scratch folder (not a repository) with sub-folders, to pick.
    MakeFolder,
    /// Open the picker from the new-session dialog.
    OpenPicker,
    /// Open a scratch repo's row (its radios).
    OpenRepo(u8),
    /// Use a scratch repo in its own checkout.
    Original(u8),
    /// Type the scratch folder's path and press Enter: the tree opens down to it.
    GoFolder,
    /// Check the scratch folder.
    PickFolder,
    /// Double-click a scratch repo's row: highlighted and opened (원본 레포, its branches).
    Activate(u8),
    /// 고른 것만 on: only the way down to each chosen target is listed.
    Only(bool),
    /// 선택: the dialog lists a worktree, an original repository and the folder.
    Confirm,
    /// The session made has these target kinds.
    ExpectKinds,
    /// Show the scratch folder in the side panel: only 탐색기.
    ShowFolder,
    /// Open the session settings, then the picker in add mode.
    OpenAdd,
    /// ＋ 새 호스트 추가…: the box with a host and a password typed.
    NewHostBox,
    /// A host met for the first time: its keys shown (an answer made up for the picture).
    FakeKey,
    /// Close the box.
    CloseBox,
    /// `MENINX_APP_TEST_SSH_HOST` (with `MENINX_SSH_CONFIG` naming a scratch
    /// `UserKnownHostsFile`; `MENINX_APP_TEST_SSH_PASS` when it takes no key): type it and
    /// 연결. Skipped without it.
    RealConnect,
    /// The real host's keys are shown (first connection), or it was known already.
    WaitKey(u64),
    /// 신뢰하고 연결 (when asked).
    Trust,
    /// The real host is listed and opened, its containers asked.
    WaitHost(u64),
    /// Open its 컨테이너 row and the first container; choose the container's `/`.
    Containers(u64),
    /// The first profile in the profile editor, then the picker for its 기본 작업 대상.
    OpenProfile,
    /// 선택: the profile page lists the picked targets.
    ProfileConfirm,
    /// The saved profile has an original repository and a folder among its default targets.
    WaitProfile(u64),
    /// The new-session dialog with that profile starts with them.
    NewWithProfile,
}

/// The profile the script edits: the first ordinary one.
fn profile(app: &ServerApp) -> String {
    app.configs.iter().find(|c| c.bot.is_none()).map(|c| c.slug.clone()).unwrap_or_default()
}

/// The real SSH host of the run, if any.
fn real_host() -> Option<String> {
    std::env::var("MENINX_APP_TEST_SSH_HOST").ok().filter(|h| !h.trim().is_empty())
}

fn t(x: TStep) -> Step {
    Step::Targets(x)
}

/// `MENINX_APP_SCRIPT_ONLY=targets`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (mixed work targets)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        Step::NewRepos(NStep::MakeRepos),
        t(TStep::MakeFolder),
        GoPage(Page::Repos),
    ];
    for i in 0..2 {
        s.push(RegisterTyped(Repo::Many(i)));
        s.push(WaitRepoRegistered(Repo::Many(i), 90_000));
    }
    s.extend([
        GoPage(Page::Work),
        Log("--- new-session dialog: the targets list"),
        FillNew { repo: Repo::Many(0), provider: "shell", title: TITLE },
        Wait(400),
        Shot("targets_new_dialog"),
        Log("--- 작업 대상 선택"),
        t(TStep::OpenPicker),
        Wait(1500),
        Shot("targets_picker"),
        t(TStep::OpenRepo(1)),
        t(TStep::Original(1)),
        Wait(300),
        Shot("targets_picker_repo"),
        t(TStep::GoFolder),
        Wait(2000),
        t(TStep::PickFolder),
        Wait(300),
        Shot("targets_picker_folder"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_picker_folder"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        App(Message::Target(TpMsg::Jump(0))),
        t(TStep::Activate(0)),
        Wait(300),
        Shot("targets_repo_branches"),
        t(TStep::Only(true)),
        Wait(300),
        Shot("targets_only"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_only"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        t(TStep::Only(false)),
        Log("--- 새 호스트 추가"),
        t(TStep::NewHostBox),
        Wait(300),
        Shot("targets_new_host"),
        t(TStep::FakeKey),
        Wait(300),
        Shot("targets_new_host_key"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_new_host_key"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        t(TStep::CloseBox),
        t(TStep::RealConnect),
        t(TStep::WaitKey(30_000)),
        Wait(300),
        Shot("targets_real_key"),
        t(TStep::Trust),
        t(TStep::WaitHost(60_000)),
        t(TStep::Containers(60_000)),
        Wait(300),
        Shot("targets_containers"),
        t(TStep::Confirm),
        Wait(300),
        Shot("targets_new_list"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_new_list"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Submit,
        WaitCreated(90_000),
        t(TStep::ExpectKinds),
        Wait(2000),
        Shot("targets_side"),
        App(Message::Via(crate::via_ui::ViaMsg::RootsMenu(true))),
        Wait(300),
        Shot("targets_side_menu"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_side_menu"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        App(Message::Via(crate::via_ui::ViaMsg::RootsMenu(false))),
        t(TStep::ShowFolder),
        Wait(1500),
        Shot("targets_side_folder"),
        Log("--- session settings: add mode"),
        t(TStep::OpenAdd),
        Wait(1500),
        Shot("targets_add_picker"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_add_picker"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        App(Message::CloseModal),
        Wait(200),
        App(Message::CloseModal),
        Log("--- profile: 기본 작업 대상"),
        GoPage(Page::Configurations),
        t(TStep::OpenProfile),
        Wait(1500),
        t(TStep::OpenRepo(1)),
        t(TStep::Original(1)),
        t(TStep::GoFolder),
        Wait(2000),
        t(TStep::PickFolder),
        t(TStep::ProfileConfirm),
        Wait(300),
        Shot("targets_profile"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_targets_profile"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        CfgSave,
        t(TStep::WaitProfile(10_000)),
        GoPage(Page::Work),
        t(TStep::NewWithProfile),
        Wait(500),
        Shot("targets_profile_new"),
        App(Message::CloseModal),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]);
    s
}

/// The scratch folder (`<data>/work-folder`, with `notes` and `scripts` inside).
fn folder(sc: &Script) -> std::path::PathBuf {
    sc.data.join("work-folder")
}

/// A path as the server lists it (`/` on Windows becomes `\`).
fn shown(p: &std::path::Path) -> String {
    p.display().to_string()
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: TStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let id = |sc: &mut Script, app: &ServerApp, i: u8| {
        registered(sc, app, Repo::Many(i)).unwrap_or_default()
    };
    let next = match st {
        TStep::MakeFolder => {
            let root = folder(sc);
            let r = ["notes", "scripts"].iter().try_for_each(|d| std::fs::create_dir_all(root.join(d)));
            sc.check(r.is_ok(), &format!("scratch folder {} {r:?}", root.display()));
            true
        }
        TStep::OpenPicker => {
            // The new-session dialog shows the tree itself.
            sc.check(
                matches!(app.modal, Some(Modal::NewSession(_))) && app.tp_view().is_some(),
                "the dialog shows the targets' tree",
            );
            true
        }
        TStep::OpenRepo(i) => {
            let r = id(sc, app, i);
            task = app.update(pc, Message::Target(TpMsg::Toggle(Node::Repo(r))));
            true
        }
        TStep::Original(i) => {
            let r = id(sc, app, i);
            task = app.update(pc, Message::Target(TpMsg::Repo(r.clone(), Some(RepoUse::Original))));
            let ok = app
                .tp_view()
                .is_some_and(|f| f.picked.repo(&r) == Some(&RepoUse::Original));
            sc.check(ok, "the second scratch repo is an original repository");
            true
        }
        TStep::GoFolder => {
            let p = shown(&folder(sc));
            let mut tasks = vec![app.update(pc, Message::Target(TpMsg::Query(p.clone())))];
            tasks.push(app.update(pc, Message::Target(TpMsg::QuerySubmit)));
            task = Task::batch(tasks);
            let want = p.replace('/', "\\");
            let open = app.tp_view().is_some_and(|f| {
                f.open
                    .iter()
                    .any(|n| matches!(n, Node::Dir(pl) if pl.path == want))
            });
            sc.check(open, &format!("the tree opened down to {p}"));
            true
        }
        TStep::PickFolder => {
            // As its row in the tree has it.
            let p = shown(&folder(sc)).replace('/', "\\");
            task = app.update(pc, Message::Target(TpMsg::Dir(p.clone(), true)));
            let ok = app.tp_view().is_some_and(|f| f.picked.dirs == [p.clone()]);
            sc.check(ok, &format!("{p} chosen"));
            true
        }
        TStep::Activate(i) => {
            let r = id(sc, app, i);
            task = app.update(pc, Message::Target(TpMsg::Activate(Node::Repo(r.clone()))));
            let ok = app.tp_view().is_some_and(|f| {
                f.sel == Some(Node::Repo(r.clone())) && f.open.contains(&Node::Repo(r.clone()))
            });
            sc.check(ok, "a double click highlights and opens the repository");
            true
        }
        TStep::Only(on) => {
            task = app.update(pc, Message::Target(TpMsg::Only(on)));
            sc.check(
                app.tp_view().is_some_and(|f| f.only == on),
                &format!("고른 것만 {on}"),
            );
            true
        }
        TStep::Confirm => {
            task = app.update(pc, Message::Target(TpMsg::Confirm));
            let ok = match &app.modal {
                Some(Modal::NewSession(f)) => {
                    f.pick.picked.worktrees().len() == 1
                        && f.pick.picked.originals().len() == 1
                        && f.pick.picked.dirs.len() == 1
                        && f.pick.picked.ssh.len() <= usize::from(real_host().is_some())
                }
                _ => false,
            };
            sc.check(ok, "the dialog lists a worktree, an original repository and a folder");
            true
        }
        TStep::ExpectKinds => {
            use meninx_client::TargetKind as K;
            let s = app.sessions.iter().map(|l| &l.info).find(|s| s.title == TITLE);
            let kinds: Vec<K> = s.map(|s| s.repos.iter().map(|r| r.kind).collect()).unwrap_or_default();
            // The worktree is made in the background: it may not be listed yet.
            let ok = kinds.contains(&K::Original) && kinds.contains(&K::Dir);
            sc.check(ok, &format!("session targets {kinds:?}"));
            true
        }
        TStep::ShowFolder => {
            let s = app.selected_live().map(|l| {
                (
                    l.info.id.clone(),
                    l.info
                        .repos
                        .iter()
                        .find(|r| r.kind == meninx_client::TargetKind::Dir)
                        .map(|r| r.repo.clone()),
                )
            });
            if let Some((sid, Some(key))) = s {
                task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::PickRepo(key)));
            } else {
                sc.check(false, "the selected session has a folder");
            }
            true
        }
        TStep::NewHostBox => {
            let mut tasks = vec![app.update(pc, Message::Target(TpMsg::NewHost(true)))];
            tasks.push(app.update(pc, Message::Target(TpMsg::HostText("dev@10.0.0.7".into()))));
            tasks.push(app.update(pc, Message::Target(TpMsg::PassText("not-a-real-password".into()))));
            task = Task::batch(tasks);
            let ok = app.tp_view().is_some_and(|f| {
                f.new_host
                    .as_ref()
                    .is_some_and(|n| n.host == "dev@10.0.0.7")
            });
            sc.check(ok, "the new-host box is open with a host typed");
            true
        }
        TStep::FakeKey => {
            let k = meninx_proto::rpc::SshHostKey {
                address: "10.0.0.7".into(),
                known: false,
                keys: vec![
                    ("ssh-ed25519".into(), "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU".into()),
                    ("ecdsa-sha2-nistp256".into(), "SHA256:0q8tV3m7Xh2c1yFv9uYb6e4kJ5nPqRsTuVwXyZaBcDe".into()),
                ],
            };
            task = app.update(pc, Message::Target(TpMsg::HostKey("dev@10.0.0.7".into(), Ok(k))));
            let ok = app.tp_view().is_some_and(|f| {
                f.new_host
                    .as_ref()
                    .is_some_and(|n| matches!(n.stage, HostStage::Confirm(_)))
            });
            sc.check(ok, "a host met for the first time shows its keys");
            true
        }
        TStep::CloseBox => {
            task = app.update(pc, Message::Target(TpMsg::NewHost(false)));
            true
        }
        TStep::RealConnect => {
            let Some(h) = real_host() else {
                log("no MENINX_APP_TEST_SSH_HOST: the real host steps are skipped");
                return (true, task);
            };
            let mut tasks = vec![app.update(pc, Message::Target(TpMsg::NewHost(true)))];
            tasks.push(app.update(pc, Message::Target(TpMsg::HostText(h))));
            // Its password, when it takes no key (never logged).
            if let Ok(p) = std::env::var("MENINX_APP_TEST_SSH_PASS") {
                tasks.push(app.update(pc, Message::Target(TpMsg::PassText(p))));
            }
            tasks.push(app.update(pc, Message::Target(TpMsg::Connect)));
            task = Task::batch(tasks);
            true
        }
        TStep::WaitKey(ms) => {
            if real_host().is_none() {
                return (true, task);
            }
            let stage = match app.tp_view() {
                Some(f) => f
                    .new_host
                    .as_ref()
                    .map(|n| (matches!(n.stage, HostStage::Confirm(_)), n.error.clone())),
                _ => None,
            };
            match stage {
                // Known already: it went on to list the host.
                None => true,
                Some((true, _)) => {
                    sc.check(true, "the real host's keys are shown");
                    true
                }
                Some((false, Some(e))) => {
                    sc.check(false, &format!("connecting failed: {e}"));
                    true
                }
                Some(_) if el > Duration::from_millis(ms) => {
                    sc.check(false, "no answer about the host's keys");
                    true
                }
                Some(_) => false,
            }
        }
        TStep::Trust => {
            if real_host().is_some() {
                task = app.update(pc, Message::Target(TpMsg::Connect));
            }
            true
        }
        TStep::WaitHost(ms) => {
            let Some(h) = real_host() else {
                return (true, task);
            };
            let listed = match app.tp_view() {
                Some(f) => {
                    let root = f.lists.get(&Place { host: Some(h.clone()), path: "/".into(), via: None });
                    match root {
                        Some(crate::target_pick::Listing::Ready(..)) => Some(Ok(())),
                        Some(crate::target_pick::Listing::Failed(e)) => Some(Err(e.clone())),
                        _ => f.new_host.as_ref().and_then(|n| n.error.clone()).map(Err),
                    }
                }
                _ => None,
            };
            match listed {
                Some(r) => {
                    sc.check(r.is_ok(), &format!("{h} listed after 연결 {r:?}"));
                    true
                }
                None if el > Duration::from_millis(ms) => {
                    sc.check(false, &format!("{h} not listed"));
                    true
                }
                None => false,
            }
        }
        TStep::OpenProfile => {
            let slug = profile(app);
            let mut ts = vec![app.update(pc, Message::CfgEdit(slug.clone()))];
            ts.push(app.update(pc, Message::Target(TpMsg::Open(TpFor::Profile))));
            task = Task::batch(ts);
            sc.check(matches!(app.modal, Some(Modal::TargetPick(_))), &format!("the picker is open for profile {slug}"));
            true
        }
        TStep::ProfileConfirm => {
            task = app.update(pc, Message::Target(TpMsg::Confirm));
            let t = app.profile_targets().unwrap_or_default();
            let ok = app.modal.is_none() && t.originals().len() == 1 && t.dirs.len() == 1;
            sc.check(ok, &format!("the profile page lists {t:?}"));
            true
        }
        TStep::WaitProfile(ms) => {
            let slug = profile(app);
            let c = app.configs.iter().find(|c| c.slug == slug);
            let done = c.is_some_and(|c| c.default_originals.len() == 1 && c.default_work_paths.len() == 1);
            if done || el > Duration::from_millis(ms) {
                let got = c.map(|c| {
                    (
                        &c.default_repos,
                        &c.default_originals,
                        &c.default_work_paths,
                    )
                });
                sc.check(
                    done,
                    &format!("profile {slug} saved with default targets {got:?}"),
                );
                true
            } else {
                false
            }
        }
        TStep::NewWithProfile => {
            let slug = profile(app);
            let mut ts = vec![app.update(pc, Message::OpenNew)];
            ts.push(app.update(pc, Message::NewConfiguration(slug)));
            task = Task::batch(ts);
            let ok = matches!(&app.modal, Some(Modal::NewSession(f)) if f.pick.picked.originals().len() == 1 && f.pick.picked.dirs.len() == 1);
            sc.check(ok, "the new-session dialog starts with the profile's targets");
            true
        }
        TStep::Containers(ms) => {
            let Some(h) = real_host() else {
                return (true, task);
            };
            let found = match app.tp_view() {
                Some(f) => match f.containers.get(&h) {
                    Some(Containers::Ready(t)) => Some(Ok(t.first().map(|t| t.via.clone()))),
                    Some(Containers::Failed(e)) => Some(Err(e.clone())),
                    _ => None,
                },
                _ => None,
            };
            match found {
                Some(Ok(first)) => {
                    let mut tasks = vec![app.update(pc, Message::Target(TpMsg::Toggle(Node::Containers(h.clone()))))];
                    match first {
                        Some(v) => {
                            tasks.push(app.update(pc, Message::Target(TpMsg::Toggle(Node::Container(h.clone(), v.clone())))));
                            tasks.push(app.update(pc, Message::Target(TpMsg::InVia(h.clone(), v.clone(), "/".into(), true))));
                            sc.check(true, &format!("{h}: a container to choose ({v})"));
                        }
                        None => {
                            // No container: the host's home folder instead.
                            tasks.push(app.update(pc, Message::Target(TpMsg::Ssh(h.clone(), String::new(), true))));
                            log(&format!("{h} has no running container"));
                        }
                    }
                    task = Task::batch(tasks);
                    true
                }
                Some(Err(e)) => {
                    sc.check(false, &format!("{h}: containers not listed: {e}"));
                    true
                }
                None if el > Duration::from_millis(ms) => {
                    sc.check(false, &format!("{h}: no answer about containers"));
                    true
                }
                None => false,
            }
        }
        TStep::OpenAdd => {
            let sid = app.selected_live().map(|l| l.info.id.clone()).unwrap_or_default();
            let mut tasks = vec![app.update(pc, Message::SessionRepos(sid.clone()))];
            tasks.push(app.update(pc, Message::Target(TpMsg::Open(TpFor::Add(sid)))));
            task = Task::batch(tasks);
            let locked = app.tp_view().is_some_and(|f| f.locked.count() >= 2);
            sc.check(locked, "the add picker locks what the session has");
            true
        }
    };
    (next, task)
}
