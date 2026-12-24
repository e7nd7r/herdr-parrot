//! Finding the one workspace, tab, pane or agent that a name means.
//!
//! There is one function per kind and the caller picks it, because the kind is
//! never guessed: a tab and its first pane often share a label. Within a kind a
//! reference is compared, exactly and case-sensitively, with the label, the
//! Herdr id and, for a pane, the name of the agent running in it. Several
//! matches are never narrowed down here: acting on a guess could close the
//! wrong thing.

use crate::herdr::{Agent, Pane, Snapshot, Tab, Workspace};

/// A reference that means no entity or several, explained with the ids to
/// choose from.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unresolved(String);

/// Finds a workspace by label or id.
///
/// # Errors
///
/// When none or several match.
pub fn workspace<'a>(snapshot: &'a Snapshot, reference: &str) -> Result<&'a Workspace, Unresolved> {
    Search {
        kind: "workspace",
        scope: None,
        reference,
    }
    .only(
        snapshot.workspaces.iter(),
        |w| w.label() == Some(reference) || w.id == reference,
        |w| with_id(&name_or_unlabeled(w.label(), "workspace"), &w.id),
        |w| with_id(&name_or_unlabeled(w.label(), "workspace"), &w.id),
    )
}

/// Finds a tab of `workspace` by label or id.
///
/// # Errors
///
/// When none or several match.
pub fn tab<'a>(
    snapshot: &'a Snapshot,
    workspace: &'a Workspace,
    reference: &str,
) -> Result<&'a Tab, Unresolved> {
    Search {
        kind: "tab",
        scope: Some(workspace),
        reference,
    }
    .only(
        snapshot.tabs_of(workspace),
        |t| t.label() == Some(reference) || t.id == reference,
        |t| with_id(&name_or_unlabeled(t.label(), "tab"), &t.id),
        |t| with_id(&name_or_unlabeled(t.label(), "tab"), &t.id),
    )
}

/// Finds a pane of `workspace` by label, id or the name of its agent.
///
/// # Errors
///
/// When none or several match.
pub fn pane<'a>(
    snapshot: &'a Snapshot,
    workspace: &Workspace,
    reference: &str,
) -> Result<&'a Pane, Unresolved> {
    let agent_name = |p: &Pane| snapshot.agent_in(p).and_then(Agent::name);
    Search {
        kind: "pane",
        scope: Some(workspace),
        reference,
    }
    .only(
        snapshot
            .panes
            .iter()
            .filter(|p| p.workspace_id == workspace.id),
        |p| p.label() == Some(reference) || p.id == reference || agent_name(p) == Some(reference),
        |p| with_id(&name_or_unlabeled(p.label(), "pane"), &p.id),
        |p| {
            let by_agent = p.label() != Some(reference) && agent_name(p) == Some(reference);
            let whose = format!("a pane whose agent is {reference}");
            let name = match p.label() {
                Some(label) if by_agent => format!("{label}, {whose}"),
                None if by_agent => whose,
                label => name_or_unlabeled(label, "pane"),
            };
            let agent = match snapshot.agent_in(p) {
                None => "no agent".to_owned(),
                // Its name was just said.
                Some(agent) if by_agent => agent.status.to_string(),
                Some(agent) => match agent.name() {
                    Some(name) => format!("agent {name}, {}", agent.status),
                    None => describe_agent(agent),
                },
            };
            let tab = in_tab(snapshot, &p.tab_id);
            format!("{name} (id {}, {tab}, {agent})", p.id)
        },
    )
}

/// Finds an agent in `workspace` by its name or the id of its pane.
///
/// # Errors
///
/// When none or several match.
pub fn agent<'a>(
    snapshot: &'a Snapshot,
    workspace: &Workspace,
    reference: &str,
) -> Result<&'a Agent, Unresolved> {
    let name = |a: &Agent| match a.name() {
        Some(name) => name.to_owned(),
        None => format!("a {}", unnamed(a)),
    };
    Search {
        kind: "agent",
        scope: Some(workspace),
        reference,
    }
    .only(
        snapshot
            .agents
            .iter()
            .filter(|a| a.workspace_id == workspace.id),
        |a| a.name() == Some(reference) || a.pane_id == reference,
        |a| with_id(&name(a), &a.pane_id),
        |a| {
            let tab = in_tab(snapshot, &a.tab_id);
            format!("{} (id {}, {tab}, {})", name(a), a.pane_id, a.status)
        },
    )
}

/// An agent as `list` shows it: `claude agent backend, working`.
pub(super) fn describe_agent(agent: &Agent) -> String {
    match agent.name() {
        Some(name) => format!("{} {name}, {}", kind_of(agent), agent.status),
        None => format!("{}, {}", unnamed(agent), agent.status),
    }
}

fn unnamed(agent: &Agent) -> String {
    format!("{} with no agreed name", kind_of(agent))
}

fn kind_of(agent: &Agent) -> String {
    match agent.kind.as_deref() {
        Some(kind) => format!("{kind} agent"),
        None => "agent".to_owned(),
    }
}

fn name_or_unlabeled(label: Option<&str>, kind: &str) -> String {
    label.map_or_else(|| format!("an unlabeled {kind}"), str::to_owned)
}

fn with_id(name: &str, id: &str) -> String {
    format!("{name} (id {id})")
}

fn in_tab(snapshot: &Snapshot, id: &str) -> String {
    match snapshot.tabs.iter().find(|t| t.id == id).map(Tab::label) {
        Some(Some(label)) => format!("tab {label}"),
        _ => format!("unlabeled tab {id}"),
    }
}

/// One lookup: what is wanted, and where.
struct Search<'a> {
    kind: &'static str,
    scope: Option<&'a Workspace>,
    reference: &'a str,
}

impl Search<'_> {
    /// The one candidate that `matches`. A miss names every candidate with
    /// `brief`, a collision the matching ones with `full`.
    fn only<'a, T>(
        &self,
        candidates: impl Iterator<Item = &'a T>,
        matches: impl Fn(&T) -> bool,
        brief: impl Fn(&T) -> String,
        full: impl Fn(&T) -> String,
    ) -> Result<&'a T, Unresolved> {
        let candidates: Vec<_> = candidates.collect();
        let matching: Vec<_> = candidates.iter().copied().filter(|c| matches(c)).collect();
        match matching.as_slice() {
            [] => Err(self.miss(candidates.into_iter().map(brief).collect())),
            [only] => Ok(only),
            several => Err(self.collision(several.iter().copied().map(full).collect())),
        }
    }

    fn miss(&self, all: Vec<String>) -> Unresolved {
        let Self {
            kind, reference, ..
        } = self;
        let place = self.place();
        let (owner, nothing) = match self.scope {
            Some(_) => ("Its", "It has no"),
            None => ("The", "Herdr has no"),
        };
        Unresolved(if all.is_empty() {
            format!("There's no {kind} called {reference}{place}. {nothing} {kind}s.")
        } else {
            let all = join(all);
            format!("There's no {kind} called {reference}{place}. {owner} {kind}s: {all}.")
        })
    }

    fn collision(&self, matching: Vec<String>) -> Unresolved {
        let Self {
            kind, reference, ..
        } = self;
        let place = self.place();
        let count = match matching.len() {
            2 => "Two".to_owned(),
            3 => "Three".to_owned(),
            n => n.to_string(),
        };
        let matching = join(matching);
        Unresolved(format!(
            "{count} {kind}s{place} match {reference}: {matching}. Call again with the id of the \
             one meant."
        ))
    }

    fn place(&self) -> String {
        match self.scope {
            None => String::new(),
            Some(workspace) => match workspace.label() {
                Some(label) => format!(" in {label}"),
                None => format!(" in unlabeled workspace {}", workspace.id),
            },
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply recorded from Herdr 0.7.5.
    fn recorded() -> Snapshot {
        let reply: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/snapshot.json")).unwrap();
        serde_json::from_value(reply["snapshot"].clone()).unwrap()
    }

    fn in_pergamini<'a, T>(
        snapshot: &'a Snapshot,
        find: impl Fn(&'a Snapshot, &'a Workspace, &str) -> Result<&'a T, Unresolved>,
        reference: &str,
    ) -> Result<&'a T, String> {
        let pergamini = workspace(snapshot, "pergamini").unwrap();
        find(snapshot, pergamini, reference).map_err(|e| e.to_string())
    }

    #[test]
    fn each_kind_resolves_by_label_and_by_id() {
        let s = &recorded();
        for reference in ["pergamini", "w1"] {
            assert_eq!(workspace(s, reference).unwrap().id, "w1");
        }
        for reference in ["tests", "w1:t4"] {
            assert_eq!(in_pergamini(s, tab, reference).unwrap().id, "w1:t4");
        }
        for reference in ["api", "w1:p1"] {
            assert_eq!(in_pergamini(s, pane, reference).unwrap().id, "w1:p1");
        }
        for reference in ["backend", "w1:p3"] {
            assert_eq!(in_pergamini(s, agent, reference).unwrap().pane_id, "w1:p3");
        }
    }

    #[test]
    fn a_hand_made_label_matches_exactly() {
        let s = &recorded();
        assert_eq!(workspace(s, "Pergamini Docs").unwrap().id, "w2");
        assert_eq!(workspace(s, "pergamini-docs").unwrap().id, "w4");
        for near in ["pergamini docs", "Pergamini", "pergamin", " pergamini"] {
            assert!(workspace(s, near).is_err(), "{near:?}");
        }
        let notes = workspace(s, "w5").unwrap();
        assert_eq!(tab(s, notes, "My Notes").unwrap().id, "w5:t1");
        assert!(tab(s, notes, "my-notes").is_err());
    }

    #[test]
    fn only_a_pane_also_resolves_by_the_name_of_its_agent() {
        let s = &recorded();
        assert_eq!(in_pergamini(s, pane, "backend").unwrap().id, "w1:p3");
        assert!(in_pergamini(s, tab, "backend").is_err());
        assert!(workspace(s, "backend").is_err());
        // An agent is not found by the label of its pane.
        assert_eq!(in_pergamini(s, agent, "runner").unwrap().pane_id, "w1:p6");
    }

    #[test]
    fn a_pane_matched_twice_counts_once() {
        let mut s = recorded();
        // Pane w1:p3 is labelled runner; its agent now has the same name, and
        // the other agent of that name is gone.
        s.agents.retain(|a| a.pane_id == "w1:p3");
        s.agents[0] = serde_json::from_value(serde_json::json!({
            "pane_id": "w1:p3", "tab_id": "w1:t1", "workspace_id": "w1",
            "agent": "claude", "name": "runner", "agent_status": "idle"
        }))
        .unwrap();
        assert_eq!(in_pergamini(&s, pane, "runner").unwrap().id, "w1:p3");
    }

    #[test]
    fn a_tab_and_a_pane_with_one_label_never_collide() {
        let s = &recorded();
        assert_eq!(in_pergamini(s, tab, "tests").unwrap().id, "w1:t4");
        assert_eq!(in_pergamini(s, pane, "tests").unwrap().id, "w1:p7");
    }

    #[test]
    fn a_label_shaped_like_an_id_leaves_the_id_to_its_owner() {
        let s = &recorded();
        // Workspace w7 is labelled w1, and pane w1:p9 is labelled w1:p1.
        assert_eq!(workspace(s, "w1").unwrap().id, "w1");
        assert_eq!(workspace(s, "w7").unwrap().id, "w7");
        assert_eq!(in_pergamini(s, pane, "w1:p1").unwrap().id, "w1:p1");
        assert_eq!(in_pergamini(s, pane, "w1:p9").unwrap().id, "w1:p9");
    }

    #[test]
    fn a_tab_labelled_with_its_position_has_no_name() {
        let s = &recorded();
        // Its label is "2" and its number 3.
        for reference in ["2", "3"] {
            assert_eq!(
                in_pergamini(s, tab, reference).unwrap_err(),
                format!(
                    "There's no tab called {reference} in pergamini. Its tabs: editor (id \
                     w1:t1), an unlabeled tab (id w1:t3), and tests (id w1:t4)."
                )
            );
        }
        assert_eq!(in_pergamini(s, tab, "w1:t3").unwrap().id, "w1:t3");
    }

    #[test]
    fn a_collision_within_one_step_names_every_candidate() {
        let s = &recorded();
        assert_eq!(
            workspace(s, "notes").unwrap_err().to_string(),
            "Two workspaces match notes: notes (id w5) and notes (id w6). Call again with the id \
             of the one meant."
        );
        let notes = workspace(s, "w5").unwrap();
        assert_eq!(
            tab(s, notes, "twin").unwrap_err().to_string(),
            "Two tabs in notes match twin: twin (id w5:t2) and twin (id w5:t3). Call again with \
             the id of the one meant."
        );
        assert_eq!(
            in_pergamini(s, pane, "logs").unwrap_err(),
            "Two panes in pergamini match logs: logs (id w1:p5, unlabeled tab w1:t3, no agent) \
             and logs (id w1:p8, unlabeled tab w1:t3, no agent). Call again with the id of the \
             one meant."
        );
    }

    #[test]
    fn a_collision_across_steps_names_every_candidate() {
        let s = &recorded();
        assert_eq!(
            in_pergamini(s, pane, "runner").unwrap_err(),
            "Two panes in pergamini match runner: runner (id w1:p3, tab editor, agent backend, \
             working) and a pane whose agent is runner (id w1:p6, tab tests, idle). Call again \
             with the id of the one meant."
        );
    }

    #[test]
    fn a_colliding_pane_found_by_its_agent_keeps_its_own_label() {
        let mut s = recorded();
        s.agents.push(
            serde_json::from_value(serde_json::json!({
                "pane_id": "w1:p7", "tab_id": "w1:t4", "workspace_id": "w1",
                "agent": "claude", "name": "api", "agent_status": "done"
            }))
            .unwrap(),
        );
        assert_eq!(
            in_pergamini(&s, pane, "api").unwrap_err(),
            "Two panes in pergamini match api: api (id w1:p1, tab editor, no agent) and tests, a \
             pane whose agent is api (id w1:p7, tab tests, done). Call again with the id of the \
             one meant."
        );
    }

    #[test]
    fn a_miss_names_every_entity_of_the_kind_in_the_scope() {
        let s = &recorded();
        assert_eq!(
            workspace(s, "pergamin").unwrap_err().to_string(),
            "There's no workspace called pergamin. The workspaces: pergamini (id w1), Pergamini \
             Docs (id w2), pergamini-fix (id w3), pergamini-docs (id w4), notes (id w5), notes \
             (id w6), and an unlabeled workspace (id w7)."
        );
        assert_eq!(
            in_pergamini(s, pane, "editor").unwrap_err(),
            "There's no pane called editor in pergamini. Its panes: api (id w1:p1), an unlabeled \
             pane (id w1:p2), runner (id w1:p3), logs (id w1:p5), logs (id w1:p8), an unlabeled \
             pane (id w1:p9), an unlabeled pane (id w1:p6), and tests (id w1:p7)."
        );
        assert_eq!(
            in_pergamini(s, agent, "fixer").unwrap_err(),
            "There's no agent called fixer in pergamini. Its agents: a claude agent with no \
             agreed name (id w1:p2), backend (id w1:p3), and runner (id w1:p6)."
        );
        let unlabeled = workspace(s, "w7").unwrap();
        assert_eq!(
            agent(s, unlabeled, "fixer").unwrap_err().to_string(),
            "There's no agent called fixer in unlabeled workspace w7. It has no agents."
        );
    }

    #[test]
    fn an_id_from_another_workspace_is_a_miss() {
        let s = &recorded();
        assert!(in_pergamini(s, tab, "w3:t1").is_err());
        assert!(in_pergamini(s, pane, "w3:p1").is_err());
        assert!(in_pergamini(s, agent, "w3:p1").is_err());
        let fix = workspace(s, "pergamini-fix").unwrap();
        assert_eq!(pane(s, fix, "w3:p1").unwrap().id, "w3:p1");
    }

    #[test]
    fn the_recorded_worktree_group_is_decoded() {
        let s = recorded();
        let linked: Vec<_> = s
            .workspaces
            .iter()
            .filter_map(|w| Some((w.id.as_str(), w.worktree.as_ref()?.is_linked_worktree)))
            .collect();
        assert_eq!(
            linked,
            [("w1", false), ("w2", false), ("w3", true), ("w4", true)]
        );
    }
}
