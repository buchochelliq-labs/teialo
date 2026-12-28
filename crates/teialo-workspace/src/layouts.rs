//! How a team arranges a page about a thing, by the thing's type.
//!
//! ```yaml
//! layouts:
//!   - type: BusinessConcept
//!     sections:
//!       - { title: What one row is, show: [grain], as: cards }
//!       - { title: Everything else, show: ["*"] }
//!     sources: false
//! ```
//!
//! A layout is not a fact. It is read from the workspace's own pack only, and
//! never reaches the store: it cannot change what an agent is told, and one in
//! a pack that came from elsewhere does nothing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::pack::{self, PackFile};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// The file in the pack that [`save`] writes.
pub const FILE: &str = "layouts.yaml";
pub(crate) const ABOUT: &str = "How this team arranges its pages. Written by `teialo app`; layouts never change facts.";
/// In [`Section::show`]: every fact no other section shows.
pub const REST: &str = "*";
const MAX_SECTIONS: usize = 30;

/// The page of a type's entities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    #[serde(rename = "type")]
    pub for_type: String,
    pub sections: Vec<Section>,
    /// Whether each fact shows who says it.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub sources: bool,
    /// Whether each fact shows how sure it is: reviewed, declared, observed or inferred.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub authority: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub title: String,
    /// Predicate ids, or [`REST`].
    pub show: Vec<String>,
    #[serde(default, rename = "as")]
    pub style: Style,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Table,
    Cards,
    List,
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

impl Layout {
    /// The page of a type that has no layout: every fact, in one table.
    pub fn standard(for_type: &str) -> Self {
        let facts = Section { title: "Facts".into(), show: vec![REST.into()], style: Style::Table };
        Self { for_type: for_type.into(), sections: vec![facts], sources: true, authority: true }
    }

    /// What is wrong with it, if anything.
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.for_type.trim().is_empty() {
            return Err("a layout needs a `type`".into());
        }
        if self.sections.len() > MAX_SECTIONS {
            return Err(format!("the layout for `{}` has {} sections; the limit is {MAX_SECTIONS}", self.for_type, self.sections.len()));
        }
        if self.sections.iter().any(|s| s.title.trim().is_empty()) {
            return Err(format!("every section of the layout for `{}` needs a title", self.for_type));
        }
        Ok(())
    }
}

/// The layouts in the workspace's own pack, by type. [`FILE`] wins over
/// another file of the pack. A type with the standard page is not listed.
/// None when there is no such pack.
pub fn load(workspace: &Workspace) -> Result<BTreeMap<String, Layout>> {
    let Ok((_, dir)) = workspace.proposal_target() else { return Ok(BTreeMap::new()) };
    let mut layouts = BTreeMap::new();
    let mut own = Vec::new();
    for (name, file) in pack::read_files(&dir)? {
        if name == FILE {
            own = file.layouts;
        } else {
            layouts.extend(file.layouts.into_iter().map(|l| (l.for_type.clone(), l)));
        }
    }
    layouts.extend(own.into_iter().map(|l| (l.for_type.clone(), l)));
    layouts.retain(|for_type, layout| *layout != Layout::standard(for_type));
    Ok(layouts)
}

/// Keep `layout` as the one for its type, in [`FILE`].
pub fn save(workspace: &Workspace, layout: Layout) -> Result<()> {
    layout.check().map_err(WorkspaceError::Config)?;
    let for_type = layout.for_type.clone();
    change(workspace, &for_type, Some(layout))
}

/// Go back to the standard page for a type. When another file of the pack has
/// a layout for it, [`FILE`] says that the standard page is used instead.
pub fn reset(workspace: &Workspace, for_type: &str) -> Result<()> {
    change(workspace, for_type, None)?;
    if load(workspace)?.contains_key(for_type) {
        save(workspace, Layout::standard(for_type))?;
    }
    Ok(())
}

fn change(workspace: &Workspace, for_type: &str, layout: Option<Layout>) -> Result<()> {
    let (_, dir) = workspace.proposal_target()?;
    let path = dir.join(FILE);
    let mut file: PackFile = pack::read_file(&path)?;
    file.layouts.retain(|l| l.for_type != for_type);
    file.layouts.extend(layout);
    file.layouts.sort_by(|a, b| a.for_type.cmp(&b.for_type));
    pack::write_file(&path, ABOUT, &file)
}
