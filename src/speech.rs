//! Every sentence a tool answers with.
//!
//! Results are read aloud, so each is short and holds no JSON. The tools decide
//! which result it is; how it is said is decided only here. Ids appear only
//! where the assistant needs one to call again.

use std::{
    fmt::{self, Write},
    io,
    path::{Component, Path},
};

use rmcp::model::{CallToolResult, ContentBlock};

use crate::herdr::{Agent, HerdrError, HerdrInfo, MIN_PROTOCOL, Pane, Snapshot, Tab, Workspace};

/// A read-only tool ran out of time.
pub(crate) const TOO_LONG: &str = "That took too long, so I stopped waiting.";

/// A request that changes something went out, but its outcome is unknown.
pub(crate) const UNCONFIRMED: &str = "I sent it, but I don't have a confirmation yet.";

/// Another call was changing something for too long.
pub(crate) const BUSY: &str =
    "Parrot is busy with another change, so I did nothing. Try again in a moment.";

/// `list` found nothing at all.
pub(crate) const NO_WORKSPACES: &str = "Herdr has no workspaces.";

/// A new name breaks the format.
pub(crate) const NAME_RULE: &str = "Names use lowercase letters, digits, hyphens and underscores, \
                                    start with a letter, and have at most 32 characters, like \
                                    pergamini-logs.";

/// A new workspace name could be taken for an id.
pub(crate) const NAME_LIKE_AN_ID: &str =
    "That name looks like a workspace id; pick another, like w1-api.";

/// `list` was given a tab without the workspace it is in.
pub(crate) const WHICH_WORKSPACE_FOR_TAB: &str = "Which workspace is that tab in?";

/// A tool that acts inside a workspace was not told which.
pub(crate) const WHICH_WORKSPACE: &str = "Which workspace? I need it for that.";

/// A new pane was asked for without saying where it goes.
pub(crate) const NEXT_TO_WHAT: &str =
    "Next to which tab or pane? Tell me which, and whether it's a tab or a pane.";

/// A new workspace was asked for without its folder.
pub(crate) const WHICH_FOLDER: &str = "I need the folder for the new workspace.";

/// A folder is neither absolute nor in the home folder.
pub(crate) const FULL_FOLDER: &str = "Give me the full folder, like ~/repos/pergamini.";

/// A folder is given as `~name`.
pub(crate) const ONLY_OWN_HOME: &str = "Use ~ alone for your home folder.";

/// A path holds control characters. It is not repeated: a line break in it could
/// pass for a message of Parrot's own.
pub(crate) const BAD_PATH_CHARACTERS: &str = "That path has characters that aren't valid.";

/// A path is longer than the system accepts.
pub(crate) const PATH_TOO_LONG: &str = "That path is too long.";

/// A folder is outside the allowed ones. Always the same, so that it says
/// nothing about what exists there.
pub(crate) const FOLDER_OUTSIDE: &str =
    "I can't use that folder; it's outside the ones Parrot may open things in.";

/// A new pane's share of the split is not a whole number in range.
pub(crate) const BAD_PERCENT: &str = "The percent is the new pane's share, a whole number from 10 \
                                      to 90, like 30 for a small pane.";

/// A new pane can only go on two sides.
pub(crate) const DIRECTIONS: &str = "Direction can be right or down.";

/// The kinds that can be created or renamed.
pub(crate) const KINDS: &str = "Kind can be workspace, tab or pane.";

/// The kinds that can come to the front.
pub(crate) const KINDS_AND_AGENT: &str = "Kind can be workspace, tab, pane or agent.";

/// `rename` was asked to name an agent.
pub(crate) const AGENTS_ARE_NAMED: &str = "Agents are named with name_agent, not rename.";

/// A workspace was said to be inside another.
pub(crate) const WORKSPACE_IN_WORKSPACE: &str =
    "A workspace isn't inside another one, so leave that other workspace out.";

/// Longest text from outside that is repeated in a sentence, in characters.
const ECHO_LIMIT: usize = 64;

/// Whether `c` breaks a line, or is invisible and can change how the text around
/// it looks, such as a right-to-left override. These are Unicode's categories
/// Cc, Cf, Zl and Zp; the standard library only knows the first.
fn is_layout(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{600}'..='\u{605}'
                | '\u{61c}'
                | '\u{6dd}'
                | '\u{70f}'
                | '\u{890}'..='\u{891}'
                | '\u{8e2}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{110bd}'
                | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0001}'
                | '\u{e0020}'..='\u{e007f}'
        )
}

/// `text` short enough to say, on one line. Text from outside must not flood a
/// result, or look like several.
pub(crate) fn capped(text: &str) -> String {
    let mut chars = text.chars().map(|c| if is_layout(c) { ' ' } else { c });
    let mut capped: String = chars.by_ref().take(ECHO_LIMIT).collect();
    if chars.next().is_some() {
        capped.push('…');
    }
    capped
}

/// A kind of thing in Herdr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Thing {
    Workspace,
    Tab,
    Pane,
    Agent,
}

impl fmt::Display for Thing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Workspace => "workspace",
            Self::Tab => "tab",
            Self::Pane => "pane",
            Self::Agent => "agent",
        })
    }
}

/// An input that only some kinds take.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Extra {
    PaneName,
    Neighbour,
    Direction,
    Percent,
}

/// An input was given for a kind that has no use for it.
pub(crate) fn does_not_take(kind: Thing, extra: Extra) -> String {
    let extra = match extra {
        Extra::PaneName => "a pane name",
        Extra::Neighbour => "a tab or pane to go next to",
        Extra::Direction => "a direction",
        Extra::Percent => "a percent",
    };
    format!("A {kind} doesn't take {extra}.")
}

/// An input was given that the tool does not know under any kind.
pub(crate) fn unknown_input(tool: &str, input: &str) -> String {
    let input = capped(input);
    if input.trim().is_empty() {
        return format!("{tool} doesn't take an input without a name.");
    }
    format!("{tool} doesn't take {input}.")
}

/// An input the tool cannot do without is missing.
pub(crate) fn needed(input: &str) -> String {
    format!("I need the {input} for that.")
}

/// An input is a number, a list or something else that is not text.
pub(crate) fn not_text(input: &str) -> String {
    format!("The {input} has to be text.")
}

/// The answer of `parrot_status`.
pub(crate) fn reachable(herdr: &HerdrInfo, agents: usize) -> String {
    let agents = match agents {
        0 => "no agents".to_owned(),
        1 => "1 agent".to_owned(),
        n => format!("{n} agents"),
    };
    format!(
        "Herdr {} is reachable on protocol {}, with {agents}.",
        herdr.version, herdr.protocol
    )
}

// What things are called

/// `pergamini`. Like the names below it never contains an id, because it is
/// meant to be read aloud.
pub(crate) fn workspace_name(workspace: &Workspace) -> &str {
    workspace.label().unwrap_or("an unlabeled workspace")
}

/// `workspace pergamini`.
pub(crate) fn workspace_with_kind(workspace: &Workspace) -> String {
    match workspace.label() {
        Some(label) => format!("workspace {label}"),
        None => "an unlabeled workspace".to_owned(),
    }
}

/// `tab tests`.
pub(crate) fn tab_name(tab: Option<&Tab>) -> String {
    tab.and_then(Tab::label)
        .map_or_else(|| "an unlabeled tab".to_owned(), |l| format!("tab {l}"))
}

/// `the backend agent`.
fn agent_name(agent: &Agent) -> String {
    match agent.name() {
        Some(name) => format!("the {name} agent"),
        None => format!("a {}", unnamed(agent)),
    }
}

/// What a pane is called: its label, or else the most telling thing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaneName {
    name: String,
    /// Where it is, unless `name` says so already.
    place: Option<String>,
}

impl PaneName {
    /// `pane api`.
    pub(crate) fn labeled(label: &str, tab: Option<&Tab>) -> Self {
        Self {
            name: format!("pane {label}"),
            place: Some(tab_name(tab)),
        }
    }

    /// `the backend agent's pane`.
    pub(crate) fn of_agent(agent: &str, tab: Option<&Tab>) -> Self {
        Self {
            name: format!("the {agent} agent's pane"),
            place: Some(tab_name(tab)),
        }
    }

    /// ``the pane running `npm run dev` in tab logs of workspace blog``.
    pub(crate) fn running(command: &str, tab: Option<&Tab>, workspace: &Workspace) -> Self {
        let (command, tab) = (capped(command), tab_name(tab));
        let workspace = workspace_with_kind(workspace);
        Self {
            name: format!("the pane running `{command}` in {tab} of {workspace}"),
            place: None,
        }
    }

    /// `the pane in ~/repos/blog, in tab logs`.
    pub(crate) fn in_folder(folder: &str, home: Option<&Path>, tab: Option<&Tab>) -> Self {
        let folder = match home.and_then(|home| Path::new(folder).strip_prefix(home).ok()) {
            Some(rest) if rest.as_os_str().is_empty() => "your home folder".to_owned(),
            Some(rest) => format!("~/{}", rest.display()),
            None => folder.to_owned(),
        };
        Self {
            name: format!("the pane in {}, in {}", capped(&folder), tab_name(tab)),
            place: None,
        }
    }

    /// `an unlabeled pane in tab logs`.
    pub(crate) fn unknown(tab: Option<&Tab>) -> Self {
        Self {
            name: format!("an unlabeled pane in {}", tab_name(tab)),
            place: None,
        }
    }

    /// The name, with the tab it is in.
    fn with_place(&self) -> String {
        match &self.place {
            Some(place) => format!("{} in {place}", self.name),
            None => self.name.clone(),
        }
    }
}

impl fmt::Display for PaneName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

// Lists, misses and collisions

/// One line of `list`: `tab tests (id w1:t4)`.
pub(crate) fn listed(kind: Thing, label: Option<&str>, id: &str) -> String {
    match label {
        Some(label) => format!("{kind} {label} (id {id})"),
        None => format!("unlabeled {kind} (id {id})"),
    }
}

/// What `list` says of the agent in a pane.
pub(crate) fn listed_agent(agent: Option<&Agent>) -> String {
    agent.map_or_else(|| "no agent".to_owned(), describe_agent)
}

/// `claude agent backend, working`.
fn describe_agent(agent: &Agent) -> String {
    match agent.name() {
        Some(name) => format!("{} {name}, {}", kind_of(agent), agent.status),
        None => format!("{}, {}", unnamed(agent), agent.status),
    }
}

/// `claude agent with no agreed name`.
fn unnamed(agent: &Agent) -> String {
    format!("{} with no agreed name", kind_of(agent))
}

fn kind_of(agent: &Agent) -> String {
    match agent.kind.as_deref() {
        Some(kind) => format!("{kind} agent"),
        None => "agent".to_owned(),
    }
}

/// `tests`, or `an unlabeled tab`.
pub(crate) fn name_or_unlabeled(label: Option<&str>, kind: Thing) -> String {
    label.map_or_else(|| format!("an unlabeled {kind}"), str::to_owned)
}

/// `tests (id w1:t4)`.
pub(crate) fn with_id(name: &str, id: &str) -> String {
    format!("{name} (id {id})")
}

/// `backend`, or `a claude agent with no agreed name`.
pub(crate) fn agent_or_unnamed(agent: &Agent) -> String {
    match agent.name() {
        Some(name) => name.to_owned(),
        None => format!("a {}", unnamed(agent)),
    }
}

/// One of several panes that match `reference`, with what tells it apart.
pub(crate) fn colliding_pane(snapshot: &Snapshot, pane: &Pane, reference: &str) -> String {
    let agent = snapshot.agent_in(pane);
    let label = pane.label();
    let by_agent = label != Some(reference) && agent.and_then(Agent::name) == Some(reference);
    let whose = format!("a pane whose agent is {reference}");
    let name = match label {
        Some(label) if by_agent => format!("{label}, {whose}"),
        None if by_agent => whose,
        label => name_or_unlabeled(label, Thing::Pane),
    };
    let agent = match agent {
        None => "no agent".to_owned(),
        // Its name was just said.
        Some(agent) if by_agent => agent.status.to_string(),
        Some(agent) => match agent.name() {
            Some(name) => format!("agent {name}, {}", agent.status),
            None => describe_agent(agent),
        },
    };
    let tab = in_tab(snapshot, &pane.tab_id);
    format!("{name} (id {}, {tab}, {agent})", pane.id)
}

/// As [`colliding_pane`], for an agent.
pub(crate) fn colliding_agent(snapshot: &Snapshot, agent: &Agent) -> String {
    let (name, tab) = (agent_or_unnamed(agent), in_tab(snapshot, &agent.tab_id));
    format!("{name} (id {}, {tab}, {})", agent.pane_id, agent.status)
}

/// `tab tests`, or `unlabeled tab w1:t3`.
fn in_tab(snapshot: &Snapshot, id: &str) -> String {
    match snapshot.tab(id).and_then(Tab::label) {
        Some(label) => format!("tab {label}"),
        None => format!("unlabeled tab {id}"),
    }
}

/// A reference matched nothing; `all` describes everything it could have been.
pub(crate) fn miss(
    kind: Thing,
    reference: &str,
    scope: Option<&Workspace>,
    all: Vec<String>,
) -> String {
    let reference = capped(reference);
    let place = place(scope);
    let (owner, nothing) = match scope {
        Some(_) => ("Its", "It has no"),
        None => ("The", "Herdr has no"),
    };
    if all.is_empty() {
        format!("There's no {kind} called {reference}{place}. {nothing} {kind}s.")
    } else {
        let all = join(all);
        format!("There's no {kind} called {reference}{place}. {owner} {kind}s: {all}.")
    }
}

/// A reference matched several things, described by `matching`.
pub(crate) fn collision(
    kind: Thing,
    reference: &str,
    scope: Option<&Workspace>,
    matching: Vec<String>,
) -> String {
    let reference = capped(reference);
    let place = place(scope);
    let count = match matching.len() {
        2 => "Two".to_owned(),
        3 => "Three".to_owned(),
        n => n.to_string(),
    };
    let matching = join(matching);
    format!(
        "{count} {kind}s{place} match {reference}: {matching}. Call again with the id of the one \
         meant."
    )
}

fn place(scope: Option<&Workspace>) -> String {
    match scope.map(|workspace| (workspace.label(), &workspace.id)) {
        None => String::new(),
        Some((Some(label), _)) => format!(" in {label}"),
        Some((None, id)) => format!(" in unlabeled workspace {id}"),
    }
}

/// `a`, `a and b`, or `a, b, and c`.
fn join(mut items: Vec<String>) -> String {
    let last = items.pop().unwrap_or_default();
    match items.as_slice() {
        [] => last,
        [first] => format!("{first} and {last}"),
        several => format!("{}, and {last}", several.join(", ")),
    }
}

// Creating, renaming and switching

/// Another thing of this kind has the name. Workspaces have no scope to name:
/// theirs is the whole Herdr session.
pub(crate) fn name_taken(kind: Thing, name: &str, scope: Option<&Workspace>) -> String {
    match scope.map(workspace_name) {
        Some(scope) => format!("There's already a {kind} called {name} in {scope}."),
        None => format!("There's already a {kind} called {name}."),
    }
}

/// Herdr holds as many panes as Parrot may let it.
pub(crate) fn too_many_panes(panes: usize) -> String {
    let (are, s) = if panes == 1 { ("is", "") } else { ("are", "s") };
    format!("There {are} already {panes} pane{s}; close some first.")
}

/// A pane was to go in a tab that has none to split.
pub(crate) fn nothing_to_split(tab: &Tab) -> String {
    let tab = sentence_start(&tab_name(Some(tab)));
    format!("{tab} has no panes, so there's nothing to split.")
}

/// Something new, named before it is used in a sentence.
#[derive(Debug)]
pub(crate) enum Made<'a> {
    Workspace {
        name: &'a str,
    },
    Tab {
        name: &'a str,
        workspace: &'a Workspace,
    },
    Pane {
        name: &'a str,
        workspace: &'a Workspace,
    },
}

/// Everything asked for was made and named.
pub(crate) fn created(made: &Made) -> String {
    match made {
        Made::Workspace { name } => format!("Created workspace {name}."),
        Made::Tab { name, workspace } => {
            format!("Created tab {name} in {}.", workspace_name(workspace))
        }
        Made::Pane { name, workspace } => {
            format!("Created pane {name} in {}.", workspace_name(workspace))
        }
    }
}

/// A tab was made, and its first pane left without the name nobody asked for.
pub(crate) fn created_with_unlabeled_pane(name: &str, workspace: &Workspace) -> String {
    let created = created(&Made::Tab { name, workspace });
    let workspace = workspace_name(workspace);
    format!("{created} Its first pane is unlabeled, because {name} is taken in {workspace}.")
}

/// `the pane next to api`: a new pane that may not have its name.
pub(crate) fn pane_next_to(label: Option<&str>, neighbour: &PaneName) -> String {
    match label {
        Some(label) => format!("the pane next to {label}"),
        None => format!("the pane next to {neighbour}"),
    }
}

/// `workspace blog` or `tab tests in pergamini`, in the middle of a sentence.
pub(crate) fn made_workspace(name: &str) -> String {
    format!("workspace {name}")
}

/// As [`made_workspace`], for a tab.
pub(crate) fn made_tab(name: &str, workspace: &Workspace) -> String {
    format!("tab {name} in {}", workspace_name(workspace))
}

/// The first tab of something new, as what could not be named.
pub(crate) const FIRST_TAB: &str = "its first tab";

/// As [`FIRST_TAB`], for the first pane.
pub(crate) const FIRST_PANE: &str = "its first pane";

/// As [`FIRST_TAB`], for the new thing itself.
pub(crate) fn itself(name: &str) -> String {
    format!("it {name}")
}

/// What could not be named after something was made, by cause.
#[derive(Debug, Default)]
pub(crate) struct Unnamed {
    /// Herdr said no, or could not be asked.
    pub(crate) failed: Vec<String>,
    /// Herdr was gone, so nothing was asked.
    pub(crate) unreachable: Vec<String>,
    /// Asked, but the answer never came or made no sense.
    pub(crate) unconfirmed: Vec<String>,
}

impl Unnamed {
    /// Whether everything got its name.
    pub(crate) fn is_empty(&self) -> bool {
        self.failed.is_empty() && self.unreachable.is_empty() && self.unconfirmed.is_empty()
    }
}

/// Something was made, but not all of it has its name. It says what exists, what
/// failed and why, and what is uncertain, so that nobody makes it again.
pub(crate) fn made_but_unnamed(made: &str, unnamed: &Unnamed) -> String {
    let mut sentence = format!("I made {made}");
    // Writing to a string cannot fail.
    if !unnamed.failed.is_empty() {
        let what = unnamed.failed.join(" or ");
        let _ = write!(sentence, ", but couldn't name {what}");
    }
    if !unnamed.unreachable.is_empty() {
        let what = unnamed.unreachable.join(" or ");
        let link = if unnamed.failed.is_empty() {
            "but"
        } else {
            "and"
        };
        let _ = write!(
            sentence,
            ", {link} Herdr stopped responding before I could name {what}"
        );
    }
    if !unnamed.unconfirmed.is_empty() {
        let what = unnamed.unconfirmed.join(" and ");
        let _ = write!(
            sentence,
            "; naming {what} was sent, but I don't have a confirmation yet"
        );
    }
    sentence.push('.');
    sentence
}

/// Something has a new name; `old` says what it was called.
pub(crate) fn renamed(old: &str, new: &str) -> String {
    format!("Renamed {old} to {new}.")
}

/// Something that can come to the front.
#[derive(Debug)]
pub(crate) enum Front<'a> {
    Workspace(&'a Workspace),
    Tab(&'a Tab, &'a Workspace),
    Pane(PaneName),
    Agent(&'a Agent, Option<&'a Tab>),
}

/// Something came to the front.
pub(crate) fn in_front(front: &Front) -> String {
    let front = match front {
        Front::Workspace(workspace) => workspace_name(workspace).to_owned(),
        Front::Tab(tab, workspace) => {
            format!("{} in {}", tab_name(Some(tab)), workspace_name(workspace))
        }
        Front::Pane(pane) => pane.with_place(),
        Front::Agent(agent, tab) => format!("{} in {}", agent_name(agent), tab_name(*tab)),
    };
    format!("{} is in front.", sentence_start(&front))
}

fn sentence_start(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

// Folders

/// The folder of a workspace is missing, or cannot be used.
pub(crate) fn unknown_folder(workspace: &Workspace) -> String {
    let whose = workspace.label().unwrap_or("that workspace");
    format!("I can't tell {whose}'s folder; tell me which folder to use.")
}

/// A folder inside the allowed ones cannot be used. The system's own words come
/// last, for the assistant to explain more when asked.
pub(crate) fn unusable_folder(path: &Path, home: Option<&Path>, error: &io::Error) -> String {
    let sentence = match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => no_folder(path, home),
        io::ErrorKind::PermissionDenied => {
            "I'm not allowed to open that folder; give Parrot access to it first.".to_owned()
        }
        _ => "I can't open that folder.".to_owned(),
    };
    format!("{sentence} Detail: {error}.")
}

/// Names the folder by its last two components: a whole path is hard to follow
/// when it is read aloud. The home folder is never named, because its name is
/// the user's account.
fn no_folder(path: &Path, home: Option<&Path>) -> String {
    let mut plain = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            other => plain.push(other),
        }
    }
    if Some(plain.as_path()) == home {
        return "I can't find your home folder.".to_owned();
    }
    let name = |path: &Path| path.file_name().map(|name| capped(&name.to_string_lossy()));
    let parent = plain.parent();
    match (name(&plain), parent.and_then(name)) {
        (Some(name), _) if parent.is_some() && parent == home => {
            format!("There's no folder called {name} in your home folder.")
        }
        (Some(name), Some(parent)) => format!("There's no folder called {name} under {parent}."),
        (Some(name), None) => format!("There's no folder called {name}."),
        (None, _) => "There's no such folder.".to_owned(),
    }
}

// Herdr's own failures

/// Something that can be said to the user in one sentence.
pub trait Spoken {
    /// The sentence.
    fn spoken(&self) -> String;
}

impl Spoken for HerdrError {
    fn spoken(&self) -> String {
        match self {
            Self::NotRunning => "Herdr isn't running on the laptop.".into(),
            Self::Io(_) => "Parrot couldn't talk to Herdr.".into(),
            Self::Timeout => "Herdr didn't answer in time.".into(),
            Self::Malformed(_) => "Herdr sent an answer Parrot couldn't read.".into(),
            Self::Remote { .. } => "Herdr refused that request.".into(),
            Self::UnsupportedProtocol { found } => format!(
                "This Herdr is too old; Parrot needs protocol {MIN_PROTOCOL} or newer and found \
                 {found}."
            ),
        }
    }
}

/// A tool error rather than a protocol error: the assistant can read it out,
/// while a protocol error looks like a broken server.
impl From<HerdrError> for CallToolResult {
    fn from(error: HerdrError) -> Self {
        Self::error(vec![ContentBlock::text(error.spoken())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_outside_is_said_short_and_on_one_line() {
        let longest = "a".repeat(64);
        assert_eq!(capped(&longest), longest);
        assert_eq!(capped(&format!("{longest}b")), format!("{longest}…"));
        assert_eq!(
            capped("ñ".repeat(65).as_str()),
            format!("{}…", "ñ".repeat(64))
        );
        assert_eq!(capped("a\n\u{1b}[31mb"), "a  [31mb");
        for c in [
            '\u{2028}',
            '\u{2029}',
            '\u{202e}',
            '\u{200b}',
            '\u{feff}',
            '\u{e0041}',
        ] {
            assert_eq!(capped(&format!("a{c}b")), "a b", "{c:?}");
        }
        assert_eq!(capped("añ 日本-🦜"), "añ 日本-🦜");
    }

    #[test]
    fn a_missing_folder_is_named_without_the_account() {
        let home = Some(Path::new("/home/polly"));
        for (path, sentence) in [
            (
                "/home/polly/repos/pergamini/",
                "There's no folder called pergamini under repos.",
            ),
            (
                "/home/polly/blog",
                "There's no folder called blog in your home folder.",
            ),
            (
                "/home/polly/repos/../blog",
                "There's no folder called blog in your home folder.",
            ),
            ("/home/polly", "I can't find your home folder."),
            ("/repos", "There's no folder called repos."),
        ] {
            assert_eq!(no_folder(Path::new(path), home), sentence);
        }
        let long = format!("/home/polly/{}", "a".repeat(200));
        let said = no_folder(Path::new(&long), home);
        assert!(said.contains(&format!("{}… in", "a".repeat(64))), "{said}");
    }

    #[test]
    fn each_cause_of_an_unusable_folder_has_its_own_sentence() {
        let said = |kind: io::ErrorKind| unusable_folder(Path::new("/x/y"), None, &kind.into());
        for (kind, sentence) in [
            (
                io::ErrorKind::NotFound,
                "There's no folder called y under x. Detail: ",
            ),
            (
                io::ErrorKind::NotADirectory,
                "There's no folder called y under x. Detail: ",
            ),
            (
                io::ErrorKind::PermissionDenied,
                "I'm not allowed to open that folder; give Parrot access to it first. Detail: ",
            ),
            (
                io::ErrorKind::StaleNetworkFileHandle,
                "I can't open that folder. Detail: ",
            ),
        ] {
            assert!(said(kind).starts_with(sentence), "{}", said(kind));
        }
    }

    #[test]
    fn what_could_not_be_named_is_said_with_its_cause() {
        let what = |items: &[&str]| items.iter().map(|&i| i.to_owned()).collect::<Vec<_>>();
        let unnamed = Unnamed {
            failed: what(&["a"]),
            unreachable: what(&["b"]),
            unconfirmed: what(&["c", "d"]),
        };
        assert_eq!(
            made_but_unnamed("tab x", &unnamed),
            "I made tab x, but couldn't name a, and Herdr stopped responding before I could name \
             b; naming c and d was sent, but I don't have a confirmation yet."
        );
    }
}
