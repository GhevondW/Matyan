//! The command tree (cli.md sections 2 and 6).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "matyan",
    version,
    about = "Matyan: an agent-first ticket tracker that keeps its data in git."
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Command,
}

/// Global flags (cli.md section 2).
#[derive(Debug, Args, Clone, Default)]
pub struct Global {
    /// Run as if started in <dir>.
    #[arg(short = 'C', global = true, value_name = "dir")]
    pub dir: Option<PathBuf>,
    /// Use a project known on this machine, by ID (for `init`: the new project's ID).
    #[arg(long, global = true, value_name = "id")]
    pub project: Option<String>,
    /// Output format.
    #[arg(long, global = true, value_enum, value_name = "f")]
    pub format: Option<FormatArg>,
    /// Shorthand for --format compact.
    #[arg(long, global = true)]
    pub compact: bool,
    /// Shorthand for --format json.
    #[arg(long, global = true)]
    pub json: bool,
    /// Answer yes to confirmations.
    #[arg(short = 'y', long, global = true)]
    pub yes: bool,
    /// Print only IDs and errors.
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,
    /// No color.
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    Human,
    Compact,
    Json,
}

/// The commands. Parsed once per process, so the size of the largest variant doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Connect this repo or directory to Matyan.
    Init(InitArgs),
    /// Trust this project on this machine.
    Trust(TrustArgs),
    /// Create a ticket.
    Create(CreateArgs),
    /// List tickets.
    List(ListArgs),
    /// Show a ticket, a conflict or an ask.
    #[command(alias = "get")]
    Show(ShowArgs),
    /// Change a ticket.
    Update(UpdateArgs),
    /// Add a comment or a work-log entry.
    Comment(CommentArgs),
    /// Claim a ticket, or renew your claim.
    Claim(ClaimArgs),
    /// Give up a claim.
    Release(ReleaseArgs),
    /// Ready work.
    Next(NextArgs),
    /// Full-text search.
    Search(SearchArgs),
    /// What needs the human: asks, conflicts, review.
    Inbox(InboxArgs),
    /// List conflicts.
    Conflicts(ConflictsArgs),
    /// Resolve conflicts.
    Resolve(ResolveArgs),
    /// Ask the human a question.
    Ask(AskArgs),
    /// Answer a question.
    Answer(AnswerArgs),
    /// Save a handoff note.
    Handoff(HandoffArgs),
    /// Your tickets, questions and conflicts, and the project context.
    Resume(ResumeArgs),
    /// A short session-start snapshot for agents.
    Prime(PrimeArgs),
    /// Project settings (or, with --machine, ~/.matyan/config.toml).
    Config(ConfigArgs),
    /// The generated views.
    Views(ViewsArgs),
    /// Check the project and repair what is local.
    Doctor(DoctorArgs),
    /// Commit, fetch, merge and push.
    Sync(SyncArgs),
    /// The project's state and sync status.
    Status(StatusArgs),
    /// The terminal UI: board, ticket detail, inbox and conflict review.
    Ui(UiArgs),
    /// The MCP server for agents, over stdio (one agent session and project per process).
    Mcp(Rest),
    /// Import tasks/*.md files as tickets.
    Import(crate::import::ImportArgs),
    /// Link code commits to tickets through their `Ticket:` trailers.
    Link(crate::link::LinkArgs),
}

/// `matyan ui [--inbox | --conflicts | --ticket <id>]` (cli.md 6.25).
#[derive(Debug, Args)]
pub struct UiArgs {
    /// Open on the inbox.
    #[arg(long, conflicts_with_all = ["conflicts", "ticket"])]
    pub inbox: bool,
    /// Open on the conflict review.
    #[arg(long, conflicts_with = "ticket")]
    pub conflicts: bool,
    /// Open on one ticket.
    #[arg(long, value_name = "id")]
    pub ticket: Option<String>,
}

/// `matyan mcp` takes no arguments of its own: the project comes from the global flags
/// (`--project`, `-C`) and the environment, as for every command (cli.md 6.26). Anything
/// after it is accepted and ignored, so an MCP client's extra arguments don't stop it.
#[derive(Debug, Args)]
pub struct Rest {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    pub args: Vec<String>,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Ticket ID prefix.
    #[arg(long, value_name = "p")]
    pub prefix: Option<String>,
    /// branch:<name>, repo:<url>#<path> or dir:<path>.
    #[arg(long, value_name = "location")]
    pub data: Option<String>,
    /// Where .matyan.toml goes.
    #[arg(long = "dir", value_name = "manifest dir")]
    pub manifest_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct TrustArgs {
    /// Remove the trust entry.
    #[arg(long)]
    pub revoke: bool,
    /// List the trust entries.
    #[arg(long)]
    pub list: bool,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub title: String,
    /// Description; `-` reads stdin.
    #[arg(
        short = 'd',
        long = "desc",
        value_name = "text",
        allow_hyphen_values = true
    )]
    pub desc: Option<String>,
    #[arg(long = "desc-file", value_name = "path")]
    pub desc_file: Option<PathBuf>,
    /// Write the description in the editor.
    #[arg(short = 'e', long)]
    pub edit: bool,
    #[arg(short = 't', long = "type", value_name = "name")]
    pub ticket_type: Option<String>,
    #[arg(short = 'p', long, value_name = "0-4")]
    pub priority: Option<i64>,
    #[arg(short = 's', long, value_name = "name")]
    pub status: Option<String>,
    #[arg(short = 'l', long = "label", value_name = "label")]
    pub labels: Vec<String>,
    #[arg(long = "dep", value_name = "id")]
    pub deps: Vec<String>,
    #[arg(long = "blocks", value_name = "id")]
    pub blocks: Vec<String>,
    #[arg(long = "link", value_name = "kind:target")]
    pub links: Vec<String>,
    /// Adds the link discovered_from:<id>.
    #[arg(long = "from", value_name = "id")]
    pub from: Option<String>,
    #[arg(long, value_name = "name")]
    pub assignee: Option<String>,
    /// Also claim it.
    #[arg(long)]
    pub claim: bool,
    #[arg(long, value_name = "dur")]
    pub lease: Option<String>,
}

#[derive(Debug, Args, Clone, Default)]
pub struct Filters {
    #[arg(short = 's', long = "status", value_name = "name")]
    pub statuses: Vec<String>,
    #[arg(short = 'c', long = "category", value_name = "cat")]
    pub categories: Vec<String>,
    #[arg(short = 'l', long = "label", value_name = "label")]
    pub labels: Vec<String>,
    #[arg(short = 't', long = "type", value_name = "name")]
    pub ticket_type: Option<String>,
    /// me, agent, any, none, or an actor ID (prefix).
    #[arg(long, value_name = "who")]
    pub held: Option<String>,
    /// Only tickets with unresolved conflicts.
    #[arg(long)]
    pub conflicts: bool,
    /// Only tickets with open asks.
    #[arg(long)]
    pub asks: bool,
    /// Only ready work.
    #[arg(long)]
    pub ready: bool,
    /// Include done and cancelled.
    #[arg(long)]
    pub all: bool,
    /// Include deleted tickets.
    #[arg(long)]
    pub deleted: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub filters: Filters,
    /// priority, updated, created or id.
    #[arg(long, value_name = "key")]
    pub sort: Option<String>,
    #[arg(long, value_name = "n")]
    pub limit: Option<usize>,
    /// Two lines per ticket.
    #[arg(long)]
    pub long: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub id: String,
    /// all, last or none.
    #[arg(long, value_name = "which")]
    pub notes: Option<String>,
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Args, Default)]
pub struct GuardArgs {
    /// Fail with E_STALE if the ticket changed since this revision.
    #[arg(long = "if-rev", value_name = "rev")]
    pub if_rev: Option<String>,
    /// Fail with E_STALE unless the ticket has this status.
    #[arg(long = "if-status", value_name = "name")]
    pub if_status: Option<String>,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    pub id: String,
    #[arg(long, value_name = "text")]
    pub title: Option<String>,
    #[arg(short = 's', long, value_name = "name")]
    pub status: Option<String>,
    #[arg(short = 'p', long, value_name = "0-4")]
    pub priority: Option<i64>,
    /// `-` clears it.
    #[arg(long, value_name = "name", allow_hyphen_values = true)]
    pub assignee: Option<String>,
    #[arg(short = 't', long = "type", value_name = "name")]
    pub ticket_type: Option<String>,
    #[arg(long = "add-label", value_name = "label")]
    pub add_label: Vec<String>,
    #[arg(long = "rm-label", value_name = "label")]
    pub rm_label: Vec<String>,
    #[arg(long = "add-dep", value_name = "id")]
    pub add_dep: Vec<String>,
    #[arg(long = "rm-dep", value_name = "id")]
    pub rm_dep: Vec<String>,
    #[arg(long = "add-link", value_name = "kind:target")]
    pub add_link: Vec<String>,
    #[arg(long = "rm-link", value_name = "kind:target")]
    pub rm_link: Vec<String>,
    /// An extra field: <field>=<json>.
    #[arg(long = "set", value_name = "field=json")]
    pub set: Vec<String>,
    /// Replace the description; `-` reads stdin.
    #[arg(long = "desc", value_name = "text", allow_hyphen_values = true)]
    pub desc: Option<String>,
    #[arg(long = "desc-file", value_name = "path")]
    pub desc_file: Option<PathBuf>,
    /// Add text at the end of the description.
    #[arg(long, value_name = "text", allow_hyphen_values = true)]
    pub append: Option<String>,
    /// An exact replacement in the description.
    #[arg(
        long,
        num_args = 2,
        value_names = ["old", "new"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    pub replace: Vec<String>,
    /// Edit the ticket in the editor.
    #[arg(short = 'e', long)]
    pub edit: bool,
    #[arg(long)]
    pub delete: bool,
    #[arg(long)]
    pub restore: bool,
    /// Resolve these conflicts in the same change.
    #[arg(long = "resolve", value_name = "cf")]
    pub resolve: Vec<String>,
    #[arg(long, value_name = "choice")]
    pub choice: Option<String>,
    #[arg(long, value_name = "label")]
    pub pick: Option<String>,
    #[command(flatten)]
    pub guards: GuardArgs,
}

#[derive(Debug, Args)]
pub struct CommentArgs {
    pub id: String,
    /// `-` reads stdin.
    #[arg(allow_hyphen_values = true)]
    pub body: String,
    #[arg(long, value_name = "name")]
    pub kind: Option<String>,
}

#[derive(Debug, Args)]
pub struct ClaimArgs {
    pub id: String,
    #[arg(long, value_name = "dur")]
    pub lease: Option<String>,
    #[arg(long)]
    pub takeover: bool,
    #[arg(long = "no-start")]
    pub no_start: bool,
    #[command(flatten)]
    pub guards: GuardArgs,
}

#[derive(Debug, Args)]
pub struct ReleaseArgs {
    pub id: String,
    #[arg(long)]
    pub force: bool,
    #[arg(short = 's', long, value_name = "name")]
    pub status: Option<String>,
    #[command(flatten)]
    pub guards: GuardArgs,
}

#[derive(Debug, Args)]
pub struct NextArgs {
    #[arg(short = 'n', value_name = "count")]
    pub count: Option<usize>,
    #[arg(long)]
    pub claim: bool,
    #[arg(short = 'l', long = "label", value_name = "label")]
    pub labels: Vec<String>,
    #[arg(short = 't', long = "type", value_name = "name")]
    pub ticket_type: Option<String>,
    #[arg(long, value_name = "dur")]
    pub lease: Option<String>,
    #[arg(long = "no-start")]
    pub no_start: bool,
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    pub query: String,
    #[command(flatten)]
    pub filters: Filters,
    #[arg(long, value_name = "n")]
    pub limit: Option<usize>,
    #[arg(long, value_name = "n")]
    pub offset: Option<usize>,
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Args)]
pub struct InboxArgs {
    #[arg(long)]
    pub asks: bool,
    #[arg(long)]
    pub conflicts: bool,
    #[arg(long)]
    pub review: bool,
}

#[derive(Debug, Args)]
pub struct ConflictsArgs {
    pub id: Option<String>,
    #[arg(long)]
    pub all: bool,
    #[arg(long, value_name = "kind")]
    pub kind: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ResolveArgs {
    pub conflicts: Vec<String>,
    #[arg(long)]
    pub keep: bool,
    #[arg(long)]
    pub ours: bool,
    #[arg(long)]
    pub theirs: bool,
    #[arg(long, value_name = "label")]
    pub pick: Option<String>,
    #[arg(long)]
    pub dismiss: bool,
    /// Field conflicts: give the field this value.
    #[arg(long = "set", value_name = "value")]
    pub set: Option<String>,
    #[arg(long)]
    pub edit: bool,
    #[arg(long)]
    pub delete: bool,
    /// Every unresolved conflict except claim and cycle.
    #[arg(long)]
    pub all: bool,
    #[arg(long, value_name = "id")]
    pub ticket: Option<String>,
}

#[derive(Debug, Args)]
pub struct AskArgs {
    pub question: String,
    #[arg(short = 'o', long = "option", value_name = "text")]
    pub options: Vec<String>,
    #[arg(long, value_name = "id")]
    pub ticket: Option<String>,
    #[arg(long)]
    pub block: bool,
}

#[derive(Debug, Args)]
pub struct AnswerArgs {
    pub ask: String,
    pub text: Option<String>,
    #[arg(long = "option", value_name = "n")]
    pub option: Option<usize>,
}

#[derive(Debug, Args)]
pub struct HandoffArgs {
    pub id: String,
    /// `-` reads stdin.
    #[arg(allow_hyphen_values = true)]
    pub body: Option<String>,
    #[arg(short = 'e', long)]
    pub edit: bool,
    #[arg(long)]
    pub release: bool,
    #[arg(short = 's', long, value_name = "name")]
    pub status: Option<String>,
    #[command(flatten)]
    pub guards: GuardArgs,
}

#[derive(Debug, Args)]
pub struct ResumeArgs {
    #[arg(long, value_name = "m")]
    pub model: Option<String>,
    #[arg(long, value_name = "n")]
    pub limit: Option<usize>,
    #[arg(long = "no-context")]
    pub no_context: bool,
    #[arg(long)]
    pub full: bool,
}

#[derive(Debug, Args)]
pub struct PrimeArgs {
    #[arg(long)]
    pub hook: bool,
    #[arg(long = "no-context")]
    pub no_context: bool,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// Read and write ~/.matyan/config.toml instead.
    #[arg(long, global = true)]
    pub machine: bool,
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    Get {
        key: String,
    },
    Set {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: Option<String>,
        #[arg(long, value_name = "path")]
        file: Option<PathBuf>,
    },
    List,
}

#[derive(Debug, Args)]
pub struct ViewsArgs {
    #[command(subcommand)]
    pub action: Option<ViewsAction>,
}

#[derive(Debug, Subcommand)]
pub enum ViewsAction {
    /// Print the views directory.
    Path,
    /// Ingest hand edits, then regenerate every view.
    Regen,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    #[arg(long)]
    pub fix: bool,
    #[arg(long)]
    pub rebuild: bool,
    #[arg(long)]
    pub quarantine: bool,
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Commit, fetch and merge, but don't push.
    #[arg(long)]
    pub no_push: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {}
