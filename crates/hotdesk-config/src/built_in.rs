use std::fmt::{self, Display, Formatter};

/// A profile that hotdesk brings, which is an agent without any settings. All others go back to one of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BuiltIn {
    /// Also counts for a shell without a profile
    #[default]
    Claude,
    Antigravity,
}

impl BuiltIn {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Antigravity];

    /// The name of the profile
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.name() == name)
    }
}

/// What the agent is called
impl Display for BuiltIn {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
        })
    }
}
