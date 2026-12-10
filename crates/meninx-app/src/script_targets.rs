//! App script steps for mixed work targets (`docs/work-targets.md`, `target_pick.rs`,
//! `target_bar.rs`): the new-session dialog's target list, the 작업 대상 선택 picker (a
//! repository opened with its radios, an original repository, a folder typed and chosen, its
//! sub-folders locked), a session made of all three, the side panel's 작업 대상 dropdown (a
//! folder shows only 탐색기) and the session settings' add mode. Screenshots `targets_*`
//! (Korean `ko_targets_*`).
//! `MENINX_APP_SCRIPT_ONLY=targets` runs startup, these steps and the server stop.
//! A child module of `script.rs`: it uses the script's helpers.

use super::new_repos_steps::NStep;
use super::*;
use crate::pc::Pc;
use crate::target_pick::{Node, RepoUse, TpFor, TpMsg};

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
    /// 선택: the dialog lists a worktree, an original repository and the folder.
    Confirm,
    /// The session made has these target kinds.
    ExpectKinds,
    /// Show the scratch folder in the side panel: only 탐색기.
    ShowFolder,
    /// Open the session settings, then the picker in add mode.
    OpenAdd,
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

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: TStep, _el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let id = |sc: &mut Script, app: &ServerApp, i: u8| registered(sc, app, Repo::Many(i)).unwrap_or_default();
    let next = match st {
        TStep::MakeFolder => {
            let root = folder(sc);
            let r = ["notes", "scripts"].iter().try_for_each(|d| std::fs::create_dir_all(root.join(d)));
            sc.check(r.is_ok(), &format!("scratch folder {} {r:?}", root.display()));
            true
        }
        TStep::OpenPicker => {
            task = app.update(pc, Message::Target(TpMsg::Open(TpFor::New)));
            sc.check(matches!(app.modal, Some(Modal::TargetPick(_))), "the picker is open");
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
            let ok = matches!(&app.modal, Some(Modal::TargetPick(f)) if f.picked.repo(&r) == Some(&RepoUse::Original));
            sc.check(ok, "the second scratch repo is an original repository");
            true
        }
        TStep::GoFolder => {
            let p = shown(&folder(sc));
            let mut tasks = vec![app.update(pc, Message::Target(TpMsg::Query(p.clone())))];
            tasks.push(app.update(pc, Message::Target(TpMsg::QuerySubmit)));
            task = Task::batch(tasks);
            let want = p.replace('/', "\\");
            let open = matches!(&app.modal, Some(Modal::TargetPick(f)) if f.open.iter().any(|n| matches!(n, Node::Dir(pl) if pl.path == want)));
            sc.check(open, &format!("the tree opened down to {p}"));
            true
        }
        TStep::PickFolder => {
            // As its row in the tree has it.
            let p = shown(&folder(sc)).replace('/', "\\");
            task = app.update(pc, Message::Target(TpMsg::Dir(p.clone(), true)));
            let ok = matches!(&app.modal, Some(Modal::TargetPick(f)) if f.picked.dirs == [p.clone()]);
            sc.check(ok, &format!("{p} chosen"));
            true
        }
        TStep::Confirm => {
            task = app.update(pc, Message::Target(TpMsg::Confirm));
            let ok = match &app.modal {
                Some(Modal::NewSession(f)) => {
                    f.targets.worktrees().len() == 1 && f.targets.originals().len() == 1 && f.targets.dirs.len() == 1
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
            let s = app.selected_live().map(|l| (l.info.id.clone(), l.info.repos.iter().find(|r| r.kind == meninx_client::TargetKind::Dir).map(|r| r.repo.clone())));
            if let Some((sid, Some(key))) = s {
                task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::PickRepo(key)));
            } else {
                sc.check(false, "the selected session has a folder");
            }
            true
        }
        TStep::OpenAdd => {
            let sid = app.selected_live().map(|l| l.info.id.clone()).unwrap_or_default();
            let mut tasks = vec![app.update(pc, Message::SessionRepos(sid.clone()))];
            tasks.push(app.update(pc, Message::Target(TpMsg::Open(TpFor::Add(sid)))));
            task = Task::batch(tasks);
            let locked = matches!(&app.modal, Some(Modal::TargetPick(f)) if f.locked.count() >= 2);
            sc.check(locked, "the add picker locks what the session has");
            true
        }
    };
    (next, task)
}
