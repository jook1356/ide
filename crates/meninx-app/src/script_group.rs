//! App script steps for the 부모 세션으로 묶기 dialog's session list (`group_pick.rs`): eight
//! shell sessions over two scratch repos, one of them on another base branch. The dialog lists
//! them in a card with their base branches, gets a search box and chips, and refuses the session
//! whose base differs from the checked ones. Screenshots `group_*` (Korean `ko_group_*`).
//! `MENINX_APP_SCRIPT_ONLY=group` runs startup, these steps and the server stop.
//! A child module of `script.rs`: it uses the script's helpers.

use super::new_repos_steps::NStep;
use super::*;
use crate::family_ui::FamilyMsg;
use crate::group_pick::{self, SEARCH_MIN_SESSIONS};
use crate::pc::Pc;

/// Titles of the sessions on the first scratch repo's `main`.
const MAIN: [&str; 6] = [
    "fix terminal scroll",
    "group dialog redesign",
    "canvas renderer guide",
    "missing i18n strings",
    "build cache paths",
    "login a11y check",
];
/// The session on the second scratch repo.
const OTHER: &str = "payment webhook retry";
/// The session on the first scratch repo's other base branch.
const CLASH: &str = "release 1.4 hotfix";
const BRANCH: &str = "release";

#[derive(Debug, Clone)]
pub(super) enum GStep {
    /// Give the first scratch repo a local bare origin with `main` and `BRANCH`.
    Branch,
    /// New-session dialog: the first scratch repo starts at `BRANCH`.
    Base,
    /// Every session of the script has its worktree, with a base branch.
    WaitRepos(u64),
    /// Open the dialog with the first two `MAIN` sessions checked.
    Open,
    /// The `CLASH` session cannot join the checked ones, the others can.
    ExpectClash,
    /// The search box lists this many sessions.
    Filter(&'static str, usize),
}

fn g(x: GStep) -> Step {
    Step::Group(x)
}

/// `MENINX_APP_SCRIPT_ONLY=group`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (group dialog with many sessions)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        Step::NewRepos(NStep::MakeRepos),
        GoPage(Page::Repos),
    ];
    for i in 0..2 {
        s.push(RegisterTyped(Repo::Many(i)));
        s.push(WaitRepoRegistered(Repo::Many(i), 90_000));
    }
    s.extend([g(GStep::Branch), GoPage(Page::Work)]);
    let on = |repo: u8, title: &'static str| FillNew {
        repo: Repo::Many(repo),
        provider: "shell",
        title,
    };
    for title in MAIN {
        s.extend([on(0, title), Submit, WaitCreated(90_000)]);
    }
    s.extend([on(1, OTHER), Submit, WaitCreated(90_000)]);
    s.extend([on(0, CLASH), g(GStep::Base), Submit, WaitCreated(90_000)]);
    s.extend([
        g(GStep::WaitRepos(120_000)),
        Log("--- group dialog: many sessions"),
        g(GStep::Open),
        Wait(300),
        g(GStep::ExpectClash),
        Shot("group_many"),
        Pause("group_many"),
        g(GStep::Filter("web-app", MAIN.len() + 1)),
        g(GStep::Filter("retry api", 1)),
        Wait(300),
        Shot("group_filter"),
        g(GStep::Filter("zzz", 0)),
        Wait(300),
        Shot("group_filter_none"),
        g(GStep::Filter("", MAIN.len() + 2)),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_group_many"),
        Pause("ko_group_many"),
        SetLang(LanguagePref::Fixed(Lang::En)),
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

fn by_title<'a>(app: &'a ServerApp, title: &str) -> Option<&'a meninx_client::SessionInfo> {
    app.sessions.iter().map(|l| &l.info).find(|s| s.title == title)
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: GStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let next = match st {
        GStep::Branch => {
            // A base picked for a new session is one of origin's branches: a local bare origin.
            let repo = sc.repo_path(Repo::Many(0));
            let bare = sc.data.join("group-origin.git");
            let r = (|| -> Result<(), String> {
                if !bare.exists() {
                    git(&sc.data, &["init", "-q", "--bare", "-b", "main", "group-origin.git"])?;
                    git(&repo, &["remote", "add", "origin", &bare.display().to_string()])?;
                }
                let branch = format!("HEAD:refs/heads/{BRANCH}");
                git(&repo, &["push", "-q", "origin", "HEAD:refs/heads/main", &branch])?;
                git(&repo, &["fetch", "-q", "origin"])?;
                Ok(())
            })();
            sc.check(r.is_ok(), &format!("origin with {BRANCH} for the first scratch repo {r:?}"));
            true
        }
        GStep::Base => {
            let id = registered(sc, app, Repo::Many(0));
            sc.check(id.is_some(), "the first scratch repo is registered");
            if let Some(id) = id {
                task = app.update(pc, Message::NewBase(id, BRANCH.into()));
            }
            true
        }
        GStep::WaitRepos(ms) => {
            let all = MAIN.iter().chain([&OTHER, &CLASH]);
            let bases: Vec<Option<String>> = all
                .map(|t| {
                    by_title(app, t)
                        .filter(|s| !s.preparing)
                        .and_then(|s| s.repos.first())
                        .map(|r| r.base.clone())
                })
                .collect();
            if bases.iter().all(|b| b.as_deref().is_some_and(|b| !b.is_empty())) {
                let clash = bases.last().cloned().flatten();
                sc.check(
                    clash.as_deref() == Some(BRANCH) && bases[0].as_deref() == Some("main"),
                    &format!("{} sessions have their worktrees (bases {bases:?})", bases.len()),
                );
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("sessions without a worktree (bases {bases:?})"));
                true
            } else {
                false
            }
        }
        GStep::Open => {
            let ids: Vec<String> = MAIN[..2].iter().filter_map(|t| by_title(app, t)).map(|s| s.id.clone()).collect();
            task = app.update(pc, Message::Family(FamilyMsg::GroupOpen(ids.clone())));
            let (checked, offered) = match &app.modal {
                Some(Modal::Group(f)) => (f.ids.clone(), app.group_choices(f).len()),
                _ => (Vec::new(), 0),
            };
            sc.check(
                ids.len() == 2 && checked == ids && offered >= SEARCH_MIN_SESSIONS,
                &format!("group dialog open, {checked:?} checked of {offered} sessions (search from {SEARCH_MIN_SESSIONS})"),
            );
            true
        }
        GStep::ExpectClash => {
            let picked: Vec<&meninx_client::SessionInfo> = match &app.modal {
                Some(Modal::Group(f)) => f.ids.iter().filter_map(|id| app.live(id)).map(|l| &l.info).collect(),
                _ => Vec::new(),
            };
            let clash = |t: &str| {
                by_title(app, t).map(|s| {
                    group_pick::base_clash(picked.iter().copied(), s).map(|x| (x.base.to_owned(), x.picked.to_owned()))
                })
            };
            let (hotfix, other, main) = (clash(CLASH), clash(OTHER), clash(MAIN[2]));
            sc.check(
                hotfix == Some(Some((BRANCH.into(), "main".into()))) && other == Some(None) && main == Some(None),
                &format!("only the {BRANCH} session clashes: {hotfix:?}, other repo {other:?}, same base {main:?}"),
            );
            true
        }
        GStep::Filter(q, want) => {
            task = app.update(pc, Message::Family(FamilyMsg::GroupFilter(q.into())));
            let (filter, shown) = match &app.modal {
                Some(Modal::Group(f)) => (
                    f.filter.clone(),
                    app.group_choices(f).iter().filter(|l| group_pick::matches(&f.filter, &l.info)).count(),
                ),
                _ => (String::new(), 0),
            };
            sc.check(filter == q && shown == want, &format!("search {q:?} lists {shown} sessions (expected {want})"));
            true
        }
    };
    (next, task)
}
