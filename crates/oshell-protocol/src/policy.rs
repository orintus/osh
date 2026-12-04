use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ReadWorkspace,
    WriteWorkspace,
    ExecuteCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityProfile {
    Local,
    Managed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPolicy {
    profile: SecurityProfile,
    workspace_root: Option<PathBuf>,
    granted: BTreeSet<Capability>,
}

impl SessionPolicy {
    #[must_use]
    pub fn local() -> Self {
        Self {
            profile: SecurityProfile::Local,
            workspace_root: None,
            granted: BTreeSet::from([
                Capability::ReadWorkspace,
                Capability::WriteWorkspace,
                Capability::ExecuteCommand,
            ]),
        }
    }

    #[must_use]
    pub fn managed(
        workspace_root: impl Into<PathBuf>,
        granted: impl IntoIterator<Item = Capability>,
    ) -> Self {
        Self {
            profile: SecurityProfile::Managed,
            workspace_root: Some(workspace_root.into()),
            granted: granted.into_iter().collect(),
        }
    }

    #[must_use]
    pub const fn profile(&self) -> SecurityProfile {
        self.profile
    }

    #[must_use]
    pub fn workspace_root(&self) -> Option<&Path> {
        self.workspace_root.as_deref()
    }

    #[must_use]
    pub fn allows(&self, capability: Capability) -> bool {
        self.granted.contains(&capability)
    }
}
