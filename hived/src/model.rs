//! Core types: stages, levels, tasks and questions.
//! Contracts: docs/stages.md, docs/board-format.md, docs/components/roundup.md (questions).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// The stages every task moves through (docs/stages.md). Changing these is a breaking change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Backlog,
    Spec,
    Planned,
    Building,
    Verifying,
    Review,
    NeedsYou,
    Done,
    Blocked,
}

impl Stage {
    /// Route order, as the board and dashboard show them.
    pub const ALL: [Stage; 9] = [
        Stage::Backlog,
        Stage::Spec,
        Stage::Planned,
        Stage::Building,
        Stage::Verifying,
        Stage::Review,
        Stage::NeedsYou,
        Stage::Done,
        Stage::Blocked,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Backlog => "backlog",
            Stage::Spec => "spec",
            Stage::Planned => "planned",
            Stage::Building => "building",
            Stage::Verifying => "verifying",
            Stage::Review => "review",
            Stage::NeedsYou => "needs-you",
            Stage::Done => "done",
            Stage::Blocked => "blocked",
        }
    }

    /// Whether `move_task` may take a task from `self` to `to`.
    /// Table: docs/hived-contract.md#stage-moves. Moves into and out of `blocked` are
    /// checked by the caller against the task's `blocked_from`, see [`Stage::can_unblock_to`].
    pub fn can_move_to(self, to: Stage) -> bool {
        use Stage::*;
        if self == to || self == Done {
            return false;
        }
        if to == Blocked {
            return true;
        }
        matches!(
            (self, to),
            (Backlog, Spec)
                | (Spec, Planned)
                | (Planned, Building)
                | (Building, Planned) // released
                | (Building, Verifying)
                | (Verifying, Building)
                | (Verifying, Review)
                | (Verifying, NeedsYou)
                | (Review, Building)
                | (Review, NeedsYou)
                | (Review, Done) // clean review, project doesn't ask for merges
                | (NeedsYou, Building)
                | (NeedsYou, Review)
                | (NeedsYou, Done)
        )
    }

    /// Leaving `blocked` goes back to the stage the task was blocked from.
    pub fn can_unblock_to(blocked_from: Stage, to: Stage) -> bool {
        to == blocked_from
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {what} `{value}`")]
pub struct UnknownName {
    pub what: &'static str,
    pub value: String,
}

impl FromStr for Stage {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Stage::ALL
            .into_iter()
            .find(|st| st.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "stage",
                value: s.to_string(),
            })
    }
}

/// Agent levels (docs/components/agents.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Lead,
    Senior,
    Junior,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Lead, Level::Senior, Level::Junior];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Lead => "lead",
            Level::Senior => "senior",
            Level::Junior => "junior",
        }
    }
}

impl FromStr for Level {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Level::ALL
            .into_iter()
            .find(|l| l.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "level",
                value: s.to_string(),
            })
    }
}

/// The kind of job a task is (docs/roles.md). Independent of [`Level`].
/// Changing these is a breaking change: the board, `tasks.role` and the agents use the names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Product,
    Architect,
    Designer,
    Developer,
    Tester,
    Reviewer,
    Analyst,
    Writer,
}

impl Role {
    pub const ALL: [Role; 8] = [
        Role::Product,
        Role::Architect,
        Role::Designer,
        Role::Developer,
        Role::Tester,
        Role::Reviewer,
        Role::Analyst,
        Role::Writer,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Product => "product",
            Role::Architect => "architect",
            Role::Designer => "designer",
            Role::Developer => "developer",
            Role::Tester => "tester",
            Role::Reviewer => "reviewer",
            Role::Analyst => "analyst",
            Role::Writer => "writer",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Role::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "role",
                value: s.to_string(),
            })
    }
}

/// How much a task could do harm (docs/components/organiser.md). hive decides it; the project's
/// [`Autonomy`] says which levels it may act on unasked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub const ALL: [Risk; 3] = [Risk::Low, Risk::Medium, Risk::High];

    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
        }
    }
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Risk {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Risk::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "risk",
                value: s.to_string(),
            })
    }
}

/// `[organiser] autonomy`: which risk levels conveyor mode runs unasked. Only the person
/// changes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Autonomy {
    #[default]
    Careful,
    Balanced,
    HandsOff,
}

impl Autonomy {
    pub fn as_str(self) -> &'static str {
        match self {
            Autonomy::Careful => "careful",
            Autonomy::Balanced => "balanced",
            Autonomy::HandsOff => "hands-off",
        }
    }

    /// The setting as `hive.toml` has it: anything but the two looser names, exactly, is
    /// `careful`.
    pub fn parse(value: Option<&str>) -> Autonomy {
        match value {
            Some("balanced") => Autonomy::Balanced,
            Some("hands-off") => Autonomy::HandsOff,
            _ => Autonomy::Careful,
        }
    }

    pub fn allows(self, risk: Risk) -> bool {
        match self {
            Autonomy::Careful => risk == Risk::Low,
            Autonomy::Balanced => risk <= Risk::Medium,
            Autonomy::HandsOff => true,
        }
    }
}

/// Why a task asks the person whatever the autonomy setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlwaysAsk {
    DataLoss,
    Money,
    Outside,
    Security,
    Check,
    Spec,
    SentBack,
    /// A session building another task added it. Only hived sets it.
    Proposed,
}

impl AlwaysAsk {
    pub const ALL: [AlwaysAsk; 8] = [
        AlwaysAsk::DataLoss,
        AlwaysAsk::Money,
        AlwaysAsk::Outside,
        AlwaysAsk::Security,
        AlwaysAsk::Check,
        AlwaysAsk::Spec,
        AlwaysAsk::SentBack,
        AlwaysAsk::Proposed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AlwaysAsk::DataLoss => "data-loss",
            AlwaysAsk::Money => "money",
            AlwaysAsk::Outside => "outside",
            AlwaysAsk::Security => "security",
            AlwaysAsk::Check => "check",
            AlwaysAsk::Spec => "spec",
            AlwaysAsk::SentBack => "sent-back",
            AlwaysAsk::Proposed => "proposed",
        }
    }

    /// For messages.
    pub fn words(self) -> &'static str {
        match self {
            AlwaysAsk::DataLoss => "possible data loss",
            AlwaysAsk::Money => "spending money or API credit",
            AlwaysAsk::Outside => "publishing or reaching outside the repo",
            AlwaysAsk::Security => "security, permissions or hive's own rules",
            AlwaysAsk::Check => "a failing check hive can't fix",
            AlwaysAsk::Spec => "a spec too unclear to build",
            AlwaysAsk::SentBack => "you sent back a decision on it",
            AlwaysAsk::Proposed => "a session building another task added it",
        }
    }

    /// Whether only hived sets it: what happened to the task, not what is in it. The person
    /// setting a level settles it.
    pub fn hiveds_own(self) -> bool {
        matches!(self, AlwaysAsk::SentBack | AlwaysAsk::Proposed)
    }
}

impl FromStr for AlwaysAsk {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AlwaysAsk::ALL
            .into_iter()
            .find(|a| a.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "always-ask reason",
                value: s.to_string(),
            })
    }
}

/// One `done-when` checklist item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckItem {
    /// The text after the checkbox, including any `Manual check:` prefix.
    pub text: String,
    pub done: bool,
    /// Starts with `Manual check:`: needs a person (docs/board-format.md#manual-items).
    pub manual: bool,
}

pub const MANUAL_PREFIX: &str = "Manual check:";

impl CheckItem {
    pub fn new(text: impl Into<String>, done: bool) -> Self {
        let text = text.into();
        let manual = text.starts_with(MANUAL_PREFIX);
        CheckItem { text, done, manual }
    }
}

/// A task as the board and the `tasks` table hold it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    pub depends: Vec<String>,
    /// Board `owner`: the branch working on it. In hived this comes from the open assignment.
    pub owner: Option<String>,
    pub files: Vec<String>,
    pub spec: String,
    pub done_when: Vec<CheckItem>,
    /// Board `role`: who does the job. `None` means the default, the Developer.
    #[serde(default)]
    pub role: Option<Role>,
}

impl Task {
    /// Unticked `Manual check:` items.
    pub fn manual_open(&self) -> usize {
        self.done_when
            .iter()
            .filter(|c| c.manual && !c.done)
            .count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionStatus {
    Open,
    Answered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionAbout {
    Project,
    Hive,
}

/// A question (`questions` table; `.hive/questions.md` in v0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub task: Option<String>,
    pub about: QuestionAbout,
    pub context: Option<String>,
    pub status: QuestionStatus,
    pub answer: Option<String>,
    pub raised_at: String,
    pub answered_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_names_round_trip() {
        for s in Stage::ALL {
            assert_eq!(s.as_str().parse::<Stage>(), Ok(s));
            assert_eq!(serde_json::to_string(&s).unwrap(), format!("\"{s}\""));
        }
        assert!("needs_you".parse::<Stage>().is_err());
    }

    #[test]
    fn stage_moves() {
        use Stage::*;
        assert!(Planned.can_move_to(Building));
        assert!(Verifying.can_move_to(NeedsYou));
        assert!(Building.can_move_to(Blocked));
        assert!(!Planned.can_move_to(Done));
        assert!(!Done.can_move_to(Blocked));
        assert!(!Building.can_move_to(Building));
        assert!(Stage::can_unblock_to(Building, Building));
        assert!(!Stage::can_unblock_to(Building, Review));
        assert!(Review.can_move_to(Done));
    }

    #[test]
    fn role_names_round_trip() {
        for r in Role::ALL {
            assert_eq!(r.as_str().parse::<Role>(), Ok(r));
            assert_eq!(serde_json::to_string(&r).unwrap(), format!("\"{r}\""));
        }
        assert!("implementer".parse::<Role>().is_err());
    }

    #[test]
    fn manual_items() {
        let c = CheckItem::new("Manual check: open the menu", false);
        assert!(c.manual);
        assert!(!CheckItem::new("tests pass", false).manual);
    }
}
