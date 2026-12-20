//! [`Backend`] on `matyan-engine`: one open project per server process, the session's state in
//! a [`SessionState`], the actor of mcp.md section 2 ([`actor::mcp_actor`]).
//!
//! The requests are built the way the CLI twins build them (cli.md section 7), so a tool and
//! its twin run the same engine call with the same rules and errors.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use matyan_core::Actor;
use matyan_engine::dto::{TicketFull, WriteDto};
use matyan_engine::ops::{
    AskRequest, AskResult, ClaimRequest, ClaimResult, CreateRequest, CreateResult, DescriptionEdit,
    Guards, HandoffRequest, HandoffResult, NextClaimRequest, ReleaseRequest, ReleaseResult,
    SetEdit, TextEdit, UpdateRequest, UpdateResult,
};
use matyan_engine::read::{
    GetResult, HeldFilter, ListFilter, NextQuery, ResumeQuery, ResumeResult, SearchQuery,
    SearchResult,
};
use matyan_engine::{
    ActorEnv, Engine, Error, OpenOptions, Resolve, SessionState, SyncOptions, actor, compact,
};

use crate::backend::*;
use crate::params::*;

/// Builds the options of each attempt to open the project.
pub type OpenFn = Box<dyn Fn() -> Result<OpenOptions, Error> + Send>;

/// The engine behind the server.
pub struct EngineBackend {
    open: OpenFn,
    actor_env: ActorEnv,
    engine: Option<Engine>,
    /// Fixed at the first open after [`Backend::start`], so the random session never changes.
    actor: Option<Actor>,
    client_name: Option<String>,
    started: bool,
    session: SessionState,
    /// The modification times of the trust store and the manifest when the engine was opened.
    stamp: (Option<SystemTime>, Option<SystemTime>),
}

/// The trust store of a Matyan home (runtime.md section 13).
const TRUST_FILE: &str = "trusted.toml";

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn stamp(e: &Engine) -> (Option<SystemTime>, Option<SystemTime>) {
    (mtime(&e.home().join(TRUST_FILE)), mtime(e.manifest_path()))
}

impl EngineBackend {
    /// The backend of `matyan mcp`: the project found from `cwd` as the CLI finds it (cli.md
    /// section 2: `project`, a project ID known on this machine, else `MATYAN_MANIFEST`, else a
    /// walk up), the process environment, a long-lived engine.
    pub fn from_process(cwd: PathBuf, project: Option<String>) -> EngineBackend {
        EngineBackend::new(
            Box::new(move || {
                let mut o = OpenOptions::from_process(cwd.clone());
                if let Some(p) = &project {
                    o.manifest = Some(matyan_engine::machine::manifest_for_project(&o.env, p)?);
                }
                o.long_lived = true;
                Ok(o)
            }),
            ActorEnv::from_process(),
        )
    }

    /// A backend whose project is opened with `open` and whose actor follows `actor_env`.
    pub fn new(open: OpenFn, actor_env: ActorEnv) -> EngineBackend {
        EngineBackend {
            open,
            actor_env,
            engine: None,
            actor: None,
            client_name: None,
            started: false,
            session: SessionState::default(),
            stamp: (None, None),
        }
    }

    /// The open engine, for tests and for clients that need more than the tools.
    pub fn engine(&mut self) -> Option<&mut Engine> {
        self.engine.as_mut()
    }

    /// This session's state.
    pub fn session(&self) -> &SessionState {
        &self.session
    }

    fn open(&mut self) -> Result<&mut Engine, Error> {
        // The project is opened again when the trust store or the manifest changed, so a
        // `matyan trust` (or a revocation) by the human takes effect without a restart, and
        // discovery runs again (runtime.md section 1).
        if self.engine.as_ref().is_some_and(|e| stamp(e) != self.stamp) {
            self.engine = None;
        }
        if self.engine.is_none() {
            let mut opts = (self.open)()?;
            opts.long_lived = true;
            opts.actor = self.actor.clone();
            let mut e = Engine::open(opts)?;
            let actor = match &self.actor {
                Some(a) => a.clone(),
                None => {
                    let a = actor::mcp_actor(
                        &self.actor_env,
                        e.machine_settings(),
                        self.client_name.as_deref(),
                    );
                    if self.started {
                        self.actor = Some(a.clone());
                    }
                    a
                }
            };
            e.set_actor(actor);
            if self.session.actor.is_empty() || self.session.actor != e.actor_id() {
                self.session = SessionState::new(e.actor_id());
            }
            self.stamp = stamp(&e);
            self.engine = Some(e);
        }
        Ok(self.engine.as_mut().expect("opened above"))
    }

    /// Records what a write tells about this session (as the CLI's session file does).
    ///
    /// A claim this session no longer holds (another actor took it over or released it, or its
    /// lease ran out) stays in the session: [`Engine::collect_notices`], which runs after the
    /// call, reports it (`claim_lost`, `lease_expired`) and then forgets it. Forgetting it here
    /// would drop that notice whenever the first call after the loss is a write to the ticket.
    fn record_write(&mut self, w: &WriteDto, ticket: &matyan_engine::dto::Ticket) {
        let me = self.session.actor.clone();
        if w.change.is_some() {
            self.session.record_write(&ticket.id);
        }
        if let Some(c) = &ticket.claim
            && c.actor == me
            && c.active
        {
            let lease = self.session.claims.get(&ticket.id).map_or(0, |s| s.lease_s);
            self.session.record_claim(&ticket.id, &c.since, lease);
        }
    }

    fn record_full(&mut self, t: &TicketFull) {
        self.session
            .record_desc_base(&t.ticket.id, t.desc_head.as_deref());
    }

    fn record_claim(&mut self, r: &ClaimResult) {
        self.session.record_write(&r.ticket.id);
        let since = r
            .ticket
            .claim
            .as_ref()
            .map(|c| c.since.clone())
            .unwrap_or_default();
        self.session.record_claim(&r.ticket.id, &since, r.lease_s);
    }
}

fn guards(if_rev: &Option<String>, if_status: &Option<String>) -> Guards {
    Guards {
        if_rev: if_rev.clone(),
        if_status: if_status.clone(),
    }
}

fn lease(l: Option<i64>) -> Option<u32> {
    l.and_then(|v| u32::try_from(v).ok())
}

fn set_edits(v: &Option<Vec<String>>) -> Vec<SetEdit> {
    v.iter().flatten().map(|s| SetEdit::parse(s)).collect()
}

/// A warning as a notice line: `! <kind> <subject>: <message>`. A message that already starts
/// with `<kind> <subject>:` (`view_rejected <id>: <field> <value> not applied (<reason>)`,
/// mcp.md 4.5) is the whole notice and is sent as it is, so its kind isn't written twice.
fn warning_line(w: &matyan_engine::Warning) -> String {
    if let Some(s) = &w.subject
        && w.message.starts_with(&format!("{} {s}:", w.kind))
    {
        return format!("! {}", w.message);
    }
    match &w.subject {
        Some(s) if !w.message.contains(s.as_str()) => format!("! {} {s}: {}", w.kind, w.message),
        _ => format!("! {}: {}", w.kind, w.message),
    }
}

impl Backend for EngineBackend {
    fn start(&mut self, client_name: Option<&str>) {
        if self.started {
            return;
        }
        self.started = true;
        self.client_name = client_name.map(str::to_string);
        // A project opened before the client was known: fix its actor now.
        if let Some(e) = self.engine.as_mut() {
            let a = actor::mcp_actor(&self.actor_env, e.machine_settings(), client_name);
            e.set_actor(a.clone());
            self.session = SessionState::new(a.id());
            self.actor = Some(a);
        }
    }

    fn actor_id(&self) -> Option<String> {
        self.engine.as_ref().map(Engine::actor_id)
    }

    fn now_ms(&self) -> u64 {
        self.engine
            .as_ref()
            .map_or_else(matyan_engine::clock::system_now_ms, Engine::now_ms)
    }

    fn status(&mut self) -> Result<ProjectStatus, Error> {
        let e = self.open()?;
        // The sync state is cheap (no refresh, no lock; git is asked only when the refs moved);
        // if git can't answer, the sync notices wait for the next call.
        let sync = e.sync_state().ok();
        Ok(ProjectStatus {
            project: e.project().to_string(),
            manifest_dir: e.locations().manifest_dir.display().to_string(),
            trusted: e.is_trusted(),
            sync_refused: sync
                .as_ref()
                .and_then(|s| s.refused.as_ref())
                .map(|r| r.files.len()),
            sync_stale: sync.as_ref().filter(|s| s.stale).map(|s| SyncStale {
                last_fetch_age_s: s.last_fetch_age_ms.map(|ms| ms / 1000),
                unpushed: (s.pending + s.unpushed) as usize,
            }),
        })
    }

    fn next(&mut self, p: &NextParams) -> Result<NextReply, Error> {
        let query = NextQuery {
            limit: p.limit(),
            labels: p.labels.clone().unwrap_or_default(),
            ticket_type: p.ticket_type.clone(),
        };
        let e = self.open()?;
        if p.claim() {
            let r = e.next_claim(&NextClaimRequest {
                query,
                lease_s: lease(p.lease_s),
                no_start: !p.start(),
            })?;
            if let Some(c) = &r.claim {
                self.record_claim(c);
            }
            if let Some(t) = &r.ticket {
                self.record_full(t);
            }
            Ok(NextReply::Claimed(Box::new(r)))
        } else {
            Ok(NextReply::List(e.next(&query)?))
        }
    }

    fn get(&mut self, p: &GetParams) -> Result<GetResult, Error> {
        let r = self.open()?.get(&p.id)?;
        if let GetResult::Ticket(t) = &r {
            self.record_full(t);
        }
        Ok(r)
    }

    fn search(&mut self, p: &SearchParams) -> Result<SearchResult, Error> {
        let has = |h: Has| p.has.iter().flatten().any(|x| *x == h);
        let filter = ListFilter {
            statuses: p.status.clone().unwrap_or_default(),
            categories: if p.status.is_some() && p.category.is_none() {
                Vec::new()
            } else {
                p.categories()
            },
            labels: p.labels.clone().unwrap_or_default(),
            ticket_type: p.ticket_type.clone(),
            held: p.held.map(|h| match h {
                Held::Me => HeldFilter::Me,
                Held::Agent => HeldFilter::Agent,
                Held::Any => HeldFilter::Any,
                Held::None => HeldFilter::None,
            }),
            conflicts: has(Has::Conflict),
            asks: has(Has::Ask),
            deleted: p.include_deleted(),
            limit: Some(p.limit()),
            offset: p.offset(),
            ..ListFilter::default()
        };
        self.open()?.search(&SearchQuery {
            text: p.query.clone(),
            filter,
        })
    }

    fn claim(&mut self, p: &ClaimParams) -> Result<ClaimResult, Error> {
        let r = self.open()?.claim(&ClaimRequest {
            id: p.id.clone(),
            lease_s: lease(p.lease_s),
            takeover: p.takeover(),
            no_start: !p.start(),
            guards: guards(&p.if_rev, &p.if_status),
        })?;
        self.record_claim(&r);
        Ok(r)
    }

    fn release(&mut self, p: &ReleaseParams) -> Result<ReleaseResult, Error> {
        let r = self.open()?.release(&ReleaseRequest {
            id: p.id.clone(),
            force: p.force(),
            status: p.status.clone(),
            guards: guards(&p.if_rev, &p.if_status),
        })?;
        self.session.record_write(&r.ticket.id);
        self.session.record_release(&r.ticket.id);
        Ok(r)
    }

    fn create(&mut self, p: &CreateParams) -> Result<CreateResult, Error> {
        let r = self.open()?.create(&CreateRequest {
            title: p.title.clone(),
            description: p.description.clone(),
            ticket_type: p.ticket_type.clone(),
            priority: p.priority,
            status: p.status.clone(),
            labels: p.labels.clone().unwrap_or_default(),
            deps: p.deps.clone().unwrap_or_default(),
            blocks: p.blocks.clone().unwrap_or_default(),
            links: p.links.clone().unwrap_or_default(),
            discovered_from: p.discovered_from.clone(),
            assignee: p.assignee.clone(),
            claim: p.claim(),
            lease_s: None,
            no_start: false,
        })?;
        self.record_write(&r.write, &r.ticket);
        if let Some(l) = r.claimed_lease_s
            && let Some(c) = &r.ticket.claim
        {
            self.session.record_claim(&r.ticket.id, &c.since, l);
        }
        if p.description.is_some()
            && let Some(e) = self.engine.as_mut()
            && let Ok(t) = e.ticket(&r.ticket.id)
        {
            self.record_full(&t);
        }
        Ok(r)
    }

    fn update(&mut self, p: &UpdateParams) -> Result<UpdateResult, Error> {
        let description = if let Some(text) = &p.description {
            // The base is the head this session last saw (mcp.md section 3.6).
            let base = match self.open()?.resolve_ticket(&p.id) {
                Ok(id) => self.session.desc_base(id.as_str()),
                Err(_) => None,
            };
            Some(DescriptionEdit::Replace {
                text: text.clone(),
                base,
            })
        } else if let Some(t) = &p.description_append {
            Some(DescriptionEdit::Append(t.clone()))
        } else {
            p.description_edits.as_ref().map(|edits| {
                DescriptionEdit::Edits(
                    edits
                        .iter()
                        .map(|x| TextEdit {
                            old: x.old.clone(),
                            new: x.new.clone(),
                        })
                        .collect(),
                )
            })
        };
        let choice = p
            .choice
            .map(|c| matyan_engine::Choice::parse(c.as_str()))
            .transpose()?;
        // Every conflict of `resolve` with the call's choice and pick, as one change.
        let resolutions = p
            .resolve
            .iter()
            .flatten()
            .map(|cf| Resolve {
                conflict: cf.clone(),
                choice,
                pick: p.pick.clone(),
            })
            .collect();
        let req = UpdateRequest {
            id: p.id.clone(),
            title: p.title.clone(),
            status: p.status.clone(),
            priority: p.priority,
            assignee: p.assignee.clone(),
            ticket_type: p.ticket_type.clone(),
            deleted: p.deleted,
            labels: set_edits(&p.labels),
            deps: set_edits(&p.deps),
            links: set_edits(&p.links),
            fields: p.fields.clone().unwrap_or_default(),
            description,
            resolutions,
            guards: guards(&p.if_rev, &p.if_status),
            ..UpdateRequest::default()
        };
        let r = self.open()?.update(&req)?;
        if let Some(t) = &r.ticket {
            self.record_write(&r.write, t);
            // The session's own description write is its new base (mcp.md section 3.6).
            if let Some(head) = &r.desc_head {
                self.session.record_desc_base(&t.id, Some(head));
            }
        } else if let Some(id) = &r.write.ticket
            && r.write.change.is_some()
        {
            self.session.record_write(id);
        }
        Ok(r)
    }

    fn comment(&mut self, p: &CommentParams) -> Result<UpdateResult, Error> {
        let r = self.open()?.comment(&p.id, &p.body, Some(p.kind()))?;
        if let Some(id) = &r.write.ticket {
            self.session.record_write(id);
        }
        Ok(r)
    }

    fn handoff(&mut self, p: &HandoffParams) -> Result<HandoffResult, Error> {
        let r = self.open()?.handoff(&HandoffRequest {
            id: p.id.clone(),
            body: p.body.clone(),
            release: p.release(),
            status: p.status.clone(),
            guards: guards(&p.if_rev, &p.if_status),
        })?;
        self.session.record_write(&r.ticket.id);
        if r.released.is_some() {
            self.session.record_release(&r.ticket.id);
        }
        Ok(r)
    }

    fn resume(&mut self, p: &ResumeParams) -> Result<ResumeResult, Error> {
        let env_model = self.actor_env.model.is_some();
        let e = self.open()?;
        if let Some(m) = &p.model
            && !env_model
        {
            let mut a = e.actor().clone();
            a.model = Some(m.chars().take(64).collect());
            e.set_actor(a.clone());
            self.actor = Some(a);
            self.session.model = Some(m.chars().take(64).collect());
        }
        let e = self.open()?;
        let r = e.resume(&ResumeQuery {
            limit: p.limit(),
            context: p.context(),
            full: p.detail().is_full(),
        })?;
        // Full detail shows the descriptions: their heads become this session's bases.
        for h in &r.held {
            if let Some(t) = &h.full {
                self.record_full(t);
            }
        }
        Ok(r)
    }

    fn ask_human(&mut self, p: &AskParams) -> Result<AskResult, Error> {
        let r = self.open()?.ask_human(&AskRequest {
            question: p.question.clone(),
            options: p.options.clone().unwrap_or_default(),
            ticket: p.ticket.clone(),
            block: p.block(),
        })?;
        self.session.record_ask(&r.ask.id);
        if r.blocked.is_some()
            && let Some(t) = &r.ask.ticket
        {
            self.session.record_write(t);
        }
        Ok(r)
    }

    fn sync(&mut self, p: &SyncParams) -> Result<SyncReport, Error> {
        let e = self.open()?;
        let r = e.sync(&SyncOptions {
            push: p.push(),
            ..SyncOptions::default()
        })?;
        // A claim the sync overturned is reported by the `claim_lost` notice.
        Ok(r)
    }

    fn notices(&mut self, shown: &Shown) -> Vec<NoticeLine> {
        let Some(e) = self.engine.as_mut() else {
            return Vec::new();
        };
        self.session
            .record_delivered(shown.conflicts.iter().map(String::as_str));
        self.session.answered.extend(shown.answered.iter().cloned());
        // `sync_refused` is a state notice (mcp.md section 4.5): the server sends it from the
        // project's state, once, not as the warning of each refused sync.
        let mut out: Vec<NoticeLine> = e
            .take_warnings()
            .iter()
            .filter(|w| w.kind != "sync_refused")
            .map(|w| NoticeLine {
                kind: w.kind.clone(),
                line: warning_line(w),
            })
            .collect();
        // While the data is invalid nothing folded from it is served (mcp.md section 3.1),
        // event notices included: they come once the data is fixed.
        if !e.blocked_files().is_empty() {
            return out;
        }
        let view = compact::View::new(e.actor_id(), e.now_ms());
        if let Ok(ns) = e.collect_notices(&mut self.session) {
            out.extend(ns.iter().map(|n| NoticeLine {
                kind: n.kind.clone(),
                line: compact::notice_line(&view, n),
            }));
        }
        out
    }

    fn reset_after_panic(&mut self) {
        // The engine may have stopped inside an operation: it would keep the project write
        // lock, and skip the refresh, the view ingestion and the validity check of every later
        // one. Open the project again on the next call; the actor and the session stay.
        self.engine = None;
    }

    fn context(&mut self) -> Result<ContextResource, Error> {
        let e = self.open()?;
        if !e.is_trusted() {
            return Ok(ContextResource::Untrusted);
        }
        Ok(match e.project_context()? {
            Some(c) if !c.is_empty() => ContextResource::Available(c),
            _ => ContextResource::None,
        })
    }
}
