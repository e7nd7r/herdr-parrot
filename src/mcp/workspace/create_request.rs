//! What `create` was asked for, checked.
//!
//! [`CreateRequest::parse`] is the only way to get one, and what is sent to
//! Herdr comes from it, so no unchecked input can go out.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    folder::GivenFolder,
    input::{Raw, Unknown, no_workspace, which_workspace},
    shared::{Kind, Names},
};
use crate::{
    mcp::ToolError,
    names,
    speech::{self, Extra, Thing},
};

/// What to create, and where.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct CreateInput {
    /// What to create.
    #[schemars(with = "Option<Kind>", required)]
    kind: Raw,
    /// Its name: lowercase letters, digits, hyphens and underscores, starting
    /// with a letter, at most 32 characters.
    #[schemars(with = "Option<String>", required)]
    name: Raw,
    /// For a tab or pane, which need it: the workspace to create it in, by its
    /// name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    workspace: Raw,
    /// The folder it starts in: absolute, or starting with ~/. Needed for a
    /// workspace; a tab or pane starts in its workspace's folder by default.
    #[schemars(with = "Option<String>")]
    path: Raw,
    /// Only for a tab: the name of its first pane. The tab's own name by
    /// default.
    #[schemars(with = "Option<String>")]
    pane_name: Raw,
    /// Only for a pane, which needs it: whether "in" is a tab or a pane.
    #[schemars(with = "Option<Place>")]
    in_kind: Raw,
    /// Only for a pane, which needs it: the pane to split, or the tab whose last
    /// pane to split. Its name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    r#in: Raw,
    /// Only for a pane: which side of the split pane it goes on. Right by
    /// default.
    #[schemars(with = "Option<Direction>")]
    direction: Raw,
    /// Only for a pane: the percentage of the split it takes, a whole number
    /// from 10 to 90; 30 makes a small pane. Half by default.
    #[schemars(with = "Option<u8>", range(min = 10, max = 90))]
    percent: Raw,
    /// The schema says that there are no others.
    #[serde(flatten)]
    #[schemars(skip)]
    pub(super) unknown: Unknown,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub(super) enum Place {
    Tab,
    Pane,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub(super) enum Direction {
    #[default]
    Right,
    Down,
}

/// A checked request, with only what its kind takes.
#[derive(Debug)]
pub(super) enum CreateRequest {
    Workspace(NewWorkspace),
    Tab(NewTab),
    Pane(NewPane),
}

#[derive(Debug)]
pub(super) struct NewWorkspace {
    name: String,
    pub(super) folder: GivenFolder,
}

#[derive(Debug)]
pub(super) struct NewTab {
    name: String,
    /// A reference, to be resolved.
    pub(super) workspace: String,
    /// The workspace's folder if there is none.
    pub(super) folder: Option<GivenFolder>,
    pub(super) first_pane: FirstPane,
}

/// The name for the first pane of a new tab.
#[derive(Debug)]
pub(super) struct FirstPane {
    name: String,
    /// False when it is the tab's own name, which nobody asked for here.
    pub(super) asked_for: bool,
}

#[derive(Debug)]
pub(super) struct NewPane {
    name: String,
    /// A reference, to be resolved.
    pub(super) workspace: String,
    /// The workspace's folder if there is none.
    pub(super) folder: Option<GivenFolder>,
    pub(super) place: Place,
    /// A reference to a tab or a pane, as `place` says.
    pub(super) next_to: String,
    pub(super) direction: Direction,
    percent: Option<u8>,
}

impl NewPane {
    /// Herdr's ratio, which is the share kept by the pane that is split. The
    /// subtraction is done on whole numbers, where it is exact.
    pub(super) fn ratio_kept(&self) -> Option<f64> {
        self.percent.map(|percent| f64::from(100 - percent) / 100.0)
    }
}

impl Names for NewWorkspace {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Names for NewTab {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Names for FirstPane {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Names for NewPane {
    fn name(&self) -> &str {
        &self.name
    }
}

impl CreateRequest {
    /// Checks everything that can be checked without asking Herdr or the disk.
    pub(super) fn parse(input: &CreateInput) -> Result<Self, ToolError> {
        let kind = input
            .kind
            .one_of(speech::KINDS)?
            .ok_or_else(|| ToolError::refused("missing input", speech::needed("kind")))?;
        let name = input.name.needed_text("name")?;
        match kind {
            Kind::Workspace => NewWorkspace::parse(input, name).map(Self::Workspace),
            Kind::Tab => NewTab::parse(input, name).map(Self::Tab),
            Kind::Pane => NewPane::parse(input, name).map(Self::Pane),
        }
    }
}

impl NewWorkspace {
    fn parse(input: &CreateInput, name: &str) -> Result<Self, ToolError> {
        no_workspace(&input.workspace)?;
        input.refuse_pane_name(Thing::Workspace)?;
        input.refuse_placement(Thing::Workspace)?;
        names::validate_workspace(name)?;
        let folder = input
            .folder()?
            .ok_or_else(|| ToolError::refused("missing input", speech::WHICH_FOLDER))?;
        Ok(Self {
            name: name.to_owned(),
            folder,
        })
    }
}

impl NewTab {
    fn parse(input: &CreateInput, name: &str) -> Result<Self, ToolError> {
        input.refuse_placement(Thing::Tab)?;
        let workspace = which_workspace(&input.workspace)?;
        names::validate(name)?;
        let pane_name = input.pane_name.text("pane name")?;
        if let Some(pane_name) = pane_name {
            names::validate(pane_name)?;
        }
        Ok(Self {
            name: name.to_owned(),
            workspace: workspace.to_owned(),
            folder: input.folder()?,
            first_pane: FirstPane {
                name: pane_name.unwrap_or(name).to_owned(),
                asked_for: pane_name.is_some(),
            },
        })
    }
}

impl NewPane {
    fn parse(input: &CreateInput, name: &str) -> Result<Self, ToolError> {
        input.refuse_pane_name(Thing::Pane)?;
        let workspace = which_workspace(&input.workspace)?;
        let next_to_what = || ToolError::refused("missing input", speech::NEXT_TO_WHAT);
        let place = input.in_kind.one_of(speech::NEXT_TO_WHAT)?;
        let place = place.ok_or_else(next_to_what)?;
        let next_to = input.r#in.reference("tab or pane to go next to")?;
        let next_to = next_to.ok_or_else(next_to_what)?;
        names::validate(name)?;
        let direction = input.direction.one_of(speech::DIRECTIONS)?;
        let percent = input.percent.one_of::<u8>(speech::BAD_PERCENT)?;
        if percent.is_some_and(|percent| !(10..=90).contains(&percent)) {
            return Err(ToolError::refused("bad value", speech::BAD_PERCENT));
        }
        Ok(Self {
            name: name.to_owned(),
            workspace: workspace.to_owned(),
            folder: input.folder()?,
            place,
            next_to: next_to.to_owned(),
            direction: direction.unwrap_or_default(),
            percent,
        })
    }
}

impl CreateInput {
    fn folder(&self) -> Result<Option<GivenFolder>, ToolError> {
        self.path
            .text("folder")?
            .map(GivenFolder::parse)
            .transpose()
    }

    /// An input that has no effect is refused: ignored, the assistant would
    /// report something other than what the user asked for.
    fn refuse_pane_name(&self, kind: Thing) -> Result<(), ToolError> {
        refuse_given(kind, &[(self.pane_name.is_given(), Extra::PaneName)])
    }

    /// As [`refuse_pane_name`](Self::refuse_pane_name), for what places a pane.
    fn refuse_placement(&self, kind: Thing) -> Result<(), ToolError> {
        refuse_given(
            kind,
            &[
                (self.r#in.is_given_reference(), Extra::Neighbour),
                (self.in_kind.is_given(), Extra::Neighbour),
                (self.direction.is_given(), Extra::Direction),
                (self.percent.is_given(), Extra::Percent),
            ],
        )
    }
}

fn refuse_given(kind: Thing, inputs: &[(bool, Extra)]) -> Result<(), ToolError> {
    match inputs.iter().find(|(is_given, _)| *is_given) {
        Some((_, extra)) => Err(ToolError::refused(
            "input of another kind",
            speech::does_not_take(kind, *extra),
        )),
        None => Ok(()),
    }
}
