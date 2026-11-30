//! "Cho AI điều khiển iAi": the window lets an AI agent on this machine run
//! commands on the documents it shows. When the person turns it on, the
//! app listens on 127.0.0.1 with a fresh 256-bit token and writes where it
//! can be reached to `%APPDATA%\IAI\control.json`; `iai.exe mcp --bridge`
//! (what the agent starts) reads it and links up. Each request is answered
//! here, a frame at a time, as an agent's call: printing and the network
//! stay off, and it goes to the flight recorder as `agent`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iai_automation::bridge::{self, BridgeServer, Control};
use iai_engine::{
    BatchReply, CmdError, CommandCall, CommandInfo, Effect, ErrorCode, JobId, JobState, Policy,
    Reply, Source,
};

use super::state::App;

/// The link while it is on.
pub struct AgentLink {
    server: BridgeServer,
    file: PathBuf,
    /// What this window wrote to the file.
    control: Control,
    /// When the file was last looked at.
    checked: Instant,
    /// Agents' calls running as jobs, answered when they end.
    waits: Vec<AgentWait>,
}

/// An agent's call that asked for its answer at once, run as a job so the
/// window keeps drawing (placing a large photo, say, took the frame a
/// second): the agent's request is held and answered when the job ends,
/// as the call would have been run at once.
struct AgentWait {
    request: bridge::Request,
    call: CommandCall,
    job: JobId,
}

impl AgentLink {
    /// The file says where this window is: written again when it is gone
    /// (another window that went away, or another program, took it out). A
    /// file another window wrote since is left to it.
    fn keep_file(&mut self) {
        if self.checked.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.checked = Instant::now();
        if !self.file.exists() {
            let _ = self.control.write(&self.file);
        }
    }
}

impl AgentLink {
    /// Say this window is the one to reach, even over another window's
    /// file: an errand is sent from here, Antigravity's relay must come.
    pub(crate) fn claim(&self) {
        if Control::read(&self.file).ok().as_ref() != Some(&self.control) {
            let _ = self.control.write(&self.file);
        }
    }
}

impl Drop for AgentLink {
    fn drop(&mut self) {
        // Stale, it would send agents to a port nobody listens on; another
        // window's file is not this one's to take out.
        if Control::read(&self.file).is_ok_and(|c| c == self.control) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// The agent's view of the window: commands run on the documents shown,
/// as an agent's.
struct WindowHost<'a> {
    app: &'a mut App,
}

impl WindowHost<'_> {
    /// Run `f` with the engine set for an agent, then back for the person.
    fn as_agent<T>(&mut self, f: impl FnOnce(&mut App) -> T) -> T {
        let engine = &mut self.app.engine;
        let (source, policy) = (engine.source(), engine.policy().clone());
        engine.set_source(Source::Agent);
        engine.set_policy(Policy::agent());
        let out = f(self.app);
        self.app.engine.set_source(source);
        self.app.engine.set_policy(policy);
        out
    }
}

fn to_value<T: serde::Serialize>(v: T) -> Result<serde_json::Value, CmdError> {
    serde_json::to_value(v).map_err(|e| CmdError::internal(e.to_string()))
}

/// A line in the journal for each call the window turns away: what an agent
/// tried is told, not only what ran.
pub(in crate::app) fn note_refused(id: &str, e: &CmdError) {
    crate::diag::note(
        "cmd",
        &format!(
            "agent refused {id}: {}",
            iai_engine::session::refusal_code(e)
        ),
    );
}

/// Whether the command `id` only looks.
fn reads_only(app: &App, id: &str) -> bool {
    app.engine
        .registry()
        .get(id)
        .is_some_and(|c| c.meta().effects.iter().all(|e| *e == Effect::Query))
}

/// Whether a command `id` of an agent's finds the canvas held by a retouch
/// on show and nothing else: it then gives way to the command, applied as
/// it stands, as it does to a tool picked in the window (05/11: the "Ảnh
/// thẻ" window left open had "Thay áo AI" wait on it for good).
pub(in crate::app) fn retouch_gives_way(app: &App, id: &str) -> bool {
    !reads_only(app, id) && app.portrait_on_show()
}

/// While the person is in the middle of an edit, an agent may look but not
/// change anything.
pub(in crate::app) fn wait_for_person(app: &App, id: &str) -> Option<CmdError> {
    let busy = app.person_mid_edit() && !retouch_gives_way(app, id);
    (!reads_only(app, id) && busy).then(|| {
        CmdError::new(
            ErrorCode::Busy,
            "the person at the window is in the middle of an edit (a transform, a text, \
             a preview); ask again in a while",
        )
        .vi("Bạn đang làm dở một thao tác trong iAi; AI chờ bạn làm xong")
    })
}

impl iai_automation::Host for WindowHost<'_> {
    fn commands(&mut self) -> Result<Vec<CommandInfo>, CmdError> {
        let app = &*self.app;
        Ok(app.engine.registry().list().into_iter().collect())
    }

    fn execute(&mut self, call: CommandCall) -> Result<Reply, CmdError> {
        let app = &*self.app;
        if let Some(e) = wait_for_person(app, &call.command) {
            note_refused(&call.command, &e);
            return Err(e);
        }
        if retouch_gives_way(app, &call.command) {
            self.app.yield_portrait();
        }
        self.as_agent(|app| app.execute_command(call))
    }

    fn batch(&mut self, calls: Vec<CommandCall>, atomic: bool) -> Result<BatchReply, CmdError> {
        let app = &*self.app;
        if let Some((id, e)) = calls
            .iter()
            .find_map(|c| wait_for_person(app, &c.command).map(|e| (c.command.as_str(), e)))
        {
            note_refused(id, &e);
            return Err(e);
        }
        if calls.iter().any(|c| retouch_gives_way(app, &c.command)) {
            self.app.yield_portrait();
        }
        Ok(self.as_agent(|app| app.execute_batch(calls, atomic)))
    }

    fn job(&mut self, job: JobId, _wait: Duration) -> Result<Option<JobState>, CmdError> {
        // Answered at once: the client asks again while it waits.
        self.app.poll_engine();
        Ok(self.app.engine.job_state(job))
    }

    fn cancel(&mut self, job: JobId) -> Result<bool, CmdError> {
        Ok(self.app.engine.cancel(job))
    }
}

impl App {
    /// Turn the link for AI agents on or off.
    pub(crate) fn set_agent_control(&mut self, on: bool) {
        if !on {
            if self.shell.agent_link.take().is_some() {
                crate::diag::note("agent", "control off");
                self.shell.status_msg = "Đã tắt: AI không còn điều khiển iAi".to_string();
            }
            return;
        }
        if self.shell.agent_link.is_some() {
            return;
        }
        match self.start_agent_link(crate::agent::control_file()) {
            Ok(link) => {
                crate::diag::note("agent", &format!("control on, port {}", link.server.port()));
                self.shell.agent_link = Some(link);
                self.shell.agent_link_error = None;
                self.shell.status_msg = "Đã bật: AI trên máy này điều khiển được iAi".to_string();
            }
            Err(e) => {
                let line = format!("Không bật được: {e}");
                self.shell.status_msg = line.clone();
                self.shell.agent_link_error = Some(line);
            }
        }
    }

    /// Listen, and say where in `file`.
    pub(super) fn start_agent_link(&self, file: PathBuf) -> std::io::Result<AgentLink> {
        let token = bridge::new_token()?;
        let window = self.win.window.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(w) = &window {
                w.request_redraw();
            }
        });
        let server = BridgeServer::start(token.clone(), wake)?;
        let control = Control {
            port: server.port(),
            token,
            pid: std::process::id(),
        };
        control.write(&file)?;
        Ok(AgentLink {
            server,
            file,
            control,
            checked: Instant::now(),
            waits: Vec::new(),
        })
    }

    pub(crate) fn agent_control_on(&self) -> bool {
        self.shell.agent_link.is_some()
    }

    /// The dialog's view; the program's path only while it is open.
    pub(crate) fn agent_view(&self) -> crate::ui::AgentView {
        let open = self.shell.ui.support_dialog == Some(crate::ui::SupportDialog::Agent);
        crate::ui::AgentView {
            on: self.agent_control_on(),
            error: self.shell.agent_link_error.clone(),
            exe: if open {
                std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "iai.exe".to_string())
            } else {
                String::new()
            },
            skills_dir: if open {
                iai_automation::skills::default_root().display().to_string()
            } else {
                String::new()
            },
            skills: if open {
                self.shell.agent_skills.get().cloned().unwrap_or_default()
            } else {
                Vec::new()
            },
        }
    }

    /// The library as the dialog lists it: last used first.
    fn read_skills() -> Vec<crate::ui::SkillRow> {
        let store = iai_automation::skills::Store::new(iai_automation::skills::default_root());
        let mut skills = store.list();
        skills.sort_by_key(|(_, r)| std::cmp::Reverse(r.meta.last_used_at.max(r.meta.created_at)));
        skills
            .into_iter()
            .map(|(name, r)| {
                let at = r.meta.last_used_at.max(r.meta.created_at);
                crate::ui::SkillRow {
                    title: if r.meta.title.trim().is_empty() {
                        name.clone()
                    } else {
                        r.meta.title.clone()
                    },
                    name,
                    status: r.meta.status.vi(r.meta.uses),
                    when: if at == 0 {
                        String::new()
                    } else {
                        crate::diag::local_minute(
                            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(at),
                        )
                    },
                }
            })
            .collect()
    }

    /// Show the library's folder (made if it is not there yet).
    pub(crate) fn open_skills_folder(&mut self) {
        let dir = iai_automation::skills::default_root();
        let _ = std::fs::create_dir_all(&dir);
        iai_platform::file_manager::open_folder(&dir);
    }

    /// Take a skill out of the library, into its `.da_xoa` folder.
    pub(crate) fn remove_skill(&mut self, name: &str) {
        let store = iai_automation::skills::Store::new(iai_automation::skills::default_root());
        let title = store
            .load(name)
            .map(|r| r.meta.title)
            .unwrap_or_else(|_| name.to_string());
        self.shell.status_msg = match store.remove(name) {
            Ok(_) => format!(
                "Đã xóa kỹ năng «{title}» (cất trong thư mục {} của kho kỹ năng)",
                iai_automation::skills::REMOVED
            ),
            Err(e) => format!("Không xóa được kỹ năng «{title}»: {}", e.message),
        };
        self.shell.agent_skills.stale();
    }

    /// Answer the agents' calls whose jobs have ended.
    fn settle_agent_waits(&mut self) {
        let Some(link) = self.shell.agent_link.as_mut() else {
            return;
        };
        if link.waits.is_empty() {
            return;
        }
        let waits = std::mem::take(&mut link.waits);
        self.poll_engine();
        let mut still = Vec::new();
        for w in waits {
            let state = self.engine.job_state(w.job);
            if matches!(state, Some(JobState::Running { .. })) {
                still.push(w);
                continue;
            }
            let reply = WindowHost { app: self }.as_agent(|app| app.reply_for_job(&w.call, state));
            let outcome = reply.and_then(to_value);
            self.errand_done(&w.request.op, &outcome);
            w.request.answer(outcome);
        }
        if let Some(link) = self.shell.agent_link.as_mut() {
            link.waits.extend(still);
        }
    }

    /// Every frame: answer what agents asked; while the dialog is open, keep
    /// its list of skills fresh (an agent may be saving one meanwhile).
    pub(crate) fn poll_agent_link(&mut self) {
        let open = self.shell.ui.support_dialog == Some(crate::ui::SupportDialog::Agent);
        if !open {
            self.shell.agent_skills.clear();
        } else if self.shell.agent_skills.tick(
            "agent-skills",
            std::time::Duration::from_secs(3),
            Self::read_skills,
        ) && let Some(w) = &self.win.window
        {
            w.request_redraw();
        }
        if let Some(link) = self.shell.agent_link.as_mut() {
            link.keep_file();
        }
        self.settle_agent_waits();
        // A few at most a frame: the window keeps drawing.
        for _ in 0..8 {
            let Some(request) = self.shell.agent_link.as_ref().and_then(|l| l.server.next()) else {
                return;
            };
            if !request.op.is_command() {
                self.answer_errand_word(request);
                continue;
            }
            if let Some(refused) = self.errand_step(&request.op) {
                if let bridge::Op::Execute { call } = &request.op {
                    note_refused(&call.command, &refused);
                }
                request.answer(Err(refused));
                continue;
            }
            let mut host = WindowHost { app: self };
            // A call that wants its answer at once runs as a job all the
            // same; its answer waits for the job, not the window.
            if let bridge::Op::Execute { call } = &request.op
                && !call.background
                && !call.dry_run
            {
                let call = call.clone();
                let mut job_call = call.clone();
                job_call.background = true;
                let outcome = match iai_automation::Host::execute(&mut host, job_call) {
                    Ok(Reply::Started { job }) => {
                        if let Some(link) = self.shell.agent_link.as_mut() {
                            link.waits.push(AgentWait { request, call, job });
                        }
                        continue;
                    }
                    other => other.and_then(to_value),
                };
                self.errand_done(&request.op, &outcome);
                request.answer(outcome);
                continue;
            }
            let outcome = bridge::outcome_with(&mut host, &request.op);
            // The errand's plan is ticked by what was made, after it was.
            self.errand_done(&request.op, &outcome);
            request.answer(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iai_automation::Host;
    use iai_automation::bridge::BridgeHost;
    use iai_engine::ErrorCode;
    use serde_json::json;

    /// A call that is a job (resizing the image) is answered when the job
    /// ends, as if it ran at once; the window's frames go on meanwhile.
    #[test]
    fn an_agents_job_is_answered_when_it_ends() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let file = std::env::temp_dir().join(format!("iai-agent-wait-{}.json", std::process::id()));
        app.shell.agent_link = Some(app.start_agent_link(file.clone()).unwrap());
        let control = Control::read(&file).unwrap();
        let agent = std::thread::spawn(move || {
            let mut host = BridgeHost::connect(&control).unwrap();
            host.execute(CommandCall::new("image.resize", json!({"widthPx": 40})))
        });
        let start = std::time::Instant::now();
        let mut held = false;
        while !agent.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(60));
            app.poll_agent_link();
            held |= app
                .shell
                .agent_link
                .as_ref()
                .is_some_and(|l| !l.waits.is_empty());
            std::thread::sleep(Duration::from_millis(2));
        }
        let reply = agent.join().unwrap().unwrap();
        assert!(held, "the call was run at once, in the frame");
        let Reply::Done { result, .. } = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(result["widthPx"], 40);
        assert_eq!(app.docs.active().canvas.width, 40);
        assert_eq!(app.docs.active().canvas.undo_count(), 1);
        assert_eq!(app.engine.source(), Source::Gui);
        app.set_agent_control(false);
        let _ = std::fs::remove_file(&file);
    }

    /// An agent's process on one side, the window's frames on the other.
    #[test]
    fn an_agent_works_in_the_window_and_the_person_comes_first() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let file = std::env::temp_dir().join(format!("iai-agent-link-{}.json", std::process::id()));
        app.shell.agent_link = Some(app.start_agent_link(file.clone()).unwrap());
        let control = Control::read(&file).unwrap();

        let agent = std::thread::spawn(move || {
            let mut host = BridgeHost::connect(&control).unwrap();
            let ids: Vec<String> = host.commands().unwrap().into_iter().map(|c| c.id).collect();
            let flip = host.execute(CommandCall::new(
                "image.flip",
                json!({"axis": "horizontal"}),
            ));
            // Paper and the network stay the person's.
            let download = host.execute(CommandCall::new("ai.model_download", json!({})));
            let batch = host
                .batch(
                    vec![
                        CommandCall::new("layer.new", json!({})),
                        CommandCall::new("layer.delete", json!({"layer": 999})),
                    ],
                    true,
                )
                .unwrap();
            (ids, flip, download, batch)
        });
        let start = std::time::Instant::now();
        while !agent.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(60));
            app.poll_agent_link();
            std::thread::sleep(Duration::from_millis(2));
        }
        let (ids, flip, download, batch) = agent.join().unwrap();
        assert!(ids.iter().any(|id| id == "image.flip"));
        assert!(flip.is_ok(), "{flip:?}");
        assert_eq!(download.unwrap_err().code, ErrorCode::PermissionDenied);
        assert!(batch.rolled_back && batch.failed.is_some());
        // One undo step, the flip; the batch was taken back.
        let canvas = &app.docs.active().canvas;
        assert_eq!(canvas.undo_count(), 1);
        assert_eq!(canvas.layer_count(), 1);
        // The window is the person's again.
        assert_eq!(app.engine.source(), Source::Gui);
        assert!(
            app.engine
                .policy()
                .grants(&[Effect::Print, Effect::Network])
        );

        // In the middle of an edit: the agent may look, not change.
        app.shell.ui.show_adjustment_dialog = true;
        assert!(app.person_mid_edit());
        let mut host = WindowHost { app: &mut app };
        let e = host
            .execute(CommandCall::new("image.flip", json!({"axis": "vertical"})))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Busy);
        assert!(
            host.execute(CommandCall::new("doc.inspect", json!({})))
                .is_ok()
        );
        app.shell.ui.show_adjustment_dialog = false;

        // The file taken out from under it: written again, as it was.
        let ours = Control::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let past = |app: &mut App| {
            if let Some(link) = app.shell.agent_link.as_mut() {
                link.checked = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
            }
        };
        past(&mut app);
        app.poll_agent_link();
        assert_eq!(Control::read(&file).unwrap(), ours);

        // Off: the file that pointed agents here is gone.
        app.set_agent_control(false);
        assert!(!file.exists());
        assert!(!app.agent_control_on());

        // Another window's file is not this one's to take out.
        app.shell.agent_link = Some(app.start_agent_link(file.clone()).unwrap());
        let other = Control { port: 1, ..ours };
        other.write(&file).unwrap();
        past(&mut app);
        app.poll_agent_link();
        app.set_agent_control(false);
        assert_eq!(Control::read(&file).unwrap(), other);
        let _ = std::fs::remove_file(&file);
    }
}
