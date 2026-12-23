//! Events (docs/events.md): one JSON object per change. The dashboard is built from these.

use crate::model::{AlwaysAsk, Risk};
use crate::model::{Level, Stage, UnknownName};
use crate::tools::DecideAction;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventKind {
    #[serde(rename = "session.start")]
    SessionStart,
    #[serde(rename = "session.end")]
    SessionEnd,
    #[serde(rename = "agent.start")]
    AgentStart,
    #[serde(rename = "agent.stop")]
    AgentStop,
    #[serde(rename = "task.claim")]
    TaskClaim,
    #[serde(rename = "task.release")]
    TaskRelease,
    #[serde(rename = "task.stage")]
    TaskStage,
    #[serde(rename = "task.tick")]
    TaskTick,
    #[serde(rename = "gate.run")]
    GateRun,
    #[serde(rename = "review.finding")]
    ReviewFinding,
    #[serde(rename = "question.open")]
    QuestionOpen,
    #[serde(rename = "question.answered")]
    QuestionAnswered,
    #[serde(rename = "needs-you")]
    NeedsYou,
    #[serde(rename = "tool.use")]
    ToolUse,
    #[serde(rename = "merge.approved")]
    MergeApproved,
    #[serde(rename = "settings.changed")]
    SettingsChanged,
    #[serde(rename = "action.delivered")]
    ActionDelivered,
    #[serde(rename = "project.paused")]
    ProjectPaused,
    #[serde(rename = "project.resumed")]
    ProjectResumed,
    #[serde(rename = "start.requested")]
    StartRequested,
    #[serde(rename = "task.added")]
    TaskAdded,
    #[serde(rename = "task.edited")]
    TaskEdited,
    #[serde(rename = "task.removed")]
    TaskRemoved,
    #[serde(rename = "rules.changed")]
    RulesChanged,
    #[serde(rename = "organiser.decided")]
    OrganiserDecided,
    #[serde(rename = "decision.returned")]
    DecisionReturned,
    #[serde(rename = "task.files")]
    TaskFiles,
}

impl EventKind {
    pub const ALL: [EventKind; 27] = [
        EventKind::SessionStart,
        EventKind::SessionEnd,
        EventKind::AgentStart,
        EventKind::AgentStop,
        EventKind::TaskClaim,
        EventKind::TaskRelease,
        EventKind::TaskStage,
        EventKind::TaskTick,
        EventKind::GateRun,
        EventKind::ReviewFinding,
        EventKind::QuestionOpen,
        EventKind::QuestionAnswered,
        EventKind::NeedsYou,
        EventKind::ToolUse,
        EventKind::MergeApproved,
        EventKind::SettingsChanged,
        EventKind::ActionDelivered,
        EventKind::ProjectPaused,
        EventKind::ProjectResumed,
        EventKind::StartRequested,
        EventKind::TaskAdded,
        EventKind::TaskEdited,
        EventKind::TaskRemoved,
        EventKind::RulesChanged,
        EventKind::OrganiserDecided,
        EventKind::DecisionReturned,
        EventKind::TaskFiles,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::SessionStart => "session.start",
            EventKind::SessionEnd => "session.end",
            EventKind::AgentStart => "agent.start",
            EventKind::AgentStop => "agent.stop",
            EventKind::TaskClaim => "task.claim",
            EventKind::TaskRelease => "task.release",
            EventKind::TaskStage => "task.stage",
            EventKind::TaskTick => "task.tick",
            EventKind::GateRun => "gate.run",
            EventKind::ReviewFinding => "review.finding",
            EventKind::QuestionOpen => "question.open",
            EventKind::QuestionAnswered => "question.answered",
            EventKind::NeedsYou => "needs-you",
            EventKind::ToolUse => "tool.use",
            EventKind::MergeApproved => "merge.approved",
            EventKind::SettingsChanged => "settings.changed",
            EventKind::ActionDelivered => "action.delivered",
            EventKind::ProjectPaused => "project.paused",
            EventKind::ProjectResumed => "project.resumed",
            EventKind::StartRequested => "start.requested",
            EventKind::TaskAdded => "task.added",
            EventKind::TaskEdited => "task.edited",
            EventKind::TaskRemoved => "task.removed",
            EventKind::RulesChanged => "rules.changed",
            EventKind::OrganiserDecided => "organiser.decided",
            EventKind::DecisionReturned => "decision.returned",
            EventKind::TaskFiles => "task.files",
        }
    }
}

impl FromStr for EventKind {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        EventKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| UnknownName {
                what: "event kind",
                value: s.to_string(),
            })
    }
}

/// One event, as sent to `POST /events`, stored in `events`, and streamed to the dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Set by hived when stored; absent when sent. The stream cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    /// UTC, ISO 8601: `2026-12-21T10:42:07Z`.
    pub ts: String,
    pub project: String,
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Extra fields for the kind; see [`EventData`]. Unknown extra fields are kept.
    #[serde(default, skip_serializing_if = "is_empty_data")]
    pub data: Value,
}

fn is_empty_data(v: &Value) -> bool {
    v.is_null() || v.as_object().is_some_and(|o| o.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GateResult {
    Pass,
    Fail,
}

/// Why a person is needed (docs/components/dashboard.md#needs-you).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NeedsYouReason {
    ManualCheck,
    Merge,
    Decision,
    Answer,
    Permission,
    GateExhausted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentData {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Claude Code's agent id: pairs an `agent.start` with its `agent.stop`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// `session.start` data, as Claude Code gives it: `source` is startup, resume, clear or compact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStartData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// `session.end` data, as Claude Code gives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEndData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageData {
    pub from: Stage,
    pub to: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `task.tick`: a done-when item ticked or unticked. `item` is its 1-based position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickData {
    pub item: u32,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateData {
    pub result: GateResult,
    pub attempt: u32,
    pub max: u32,
    pub seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindingData {
    pub severity: String,
    pub file: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionData {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NeedsYouData {
    pub reason: NeedsYouReason,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolData {
    pub tool: String,
}

/// `merge.approved`: you approved the task's merge (from the dashboard or app).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `settings.changed`: keys set in `hive.toml`, as `section.key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsData {
    pub keys: Vec<String>,
}

/// `action.delivered`: a session took the action event `event` (T17); the taking session is
/// the event's `session`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveredData {
    pub event: i64,
    /// The session gave the action back (it couldn't hand it in): pending again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub returned: bool,
}

/// `task.added` and `task.removed` (T24): the task's title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskTitleData {
    pub title: String,
}

/// `task.edited` (T24): which fields changed (`title`, `depends`, `files`, `role`, `spec`,
/// `done_when`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditedData {
    pub fields: Vec<String>,
}

/// `task.files`: `added` joined the task's `files` (or `removed` left it), and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesData {
    pub added: Vec<String>,
    /// Taken out again: a yes that added them was sent back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    pub why: String,
}

/// `rules.changed` (T24): how many rules the board has now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RulesData {
    pub count: usize,
}

/// `organiser.decided` (T21): a call the organiser made for the person, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecidedData {
    pub action: DecideAction,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For `rate` (T37): the level given, the one before and why the task always asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Risk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<AlwaysAsk>,
}

/// `decision.returned` (T21): the person sent back the decision with event id `event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturnedData {
    pub event: i64,
    pub action: DecideAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `data` decoded for its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum EventData {
    None,
    SessionStart(SessionStartData),
    SessionEnd(SessionEndData),
    Agent(AgentData),
    Stage(StageData),
    Tick(TickData),
    Gate(GateData),
    Finding(FindingData),
    Question(QuestionData),
    NeedsYou(NeedsYouData),
    Tool(ToolData),
    Approval(ApprovalData),
    Settings(SettingsData),
    Delivered(DeliveredData),
    TaskTitle(TaskTitleData),
    Edited(EditedData),
    Rules(RulesData),
    Decided(DecidedData),
    Returned(ReturnedData),
    Files(FilesData),
}

#[derive(Debug, thiserror::Error)]
pub enum EventError {
    #[error("`ts` must be UTC ISO 8601 like 2026-12-21T10:42:07Z, got `{0}`")]
    BadTimestamp(String),
    #[error("`project` is empty")]
    NoProject,
    #[error("`{kind}` needs `task`")]
    NoTask { kind: &'static str },
    #[error("bad `data` for `{kind}`: {source}")]
    BadData {
        kind: &'static str,
        source: serde_json::Error,
    },
}

impl Event {
    /// Checks what serde can't: timestamp shape, required fields and `data` per kind.
    /// `POST /events` answers 400 with this error's text.
    pub fn validate(&self) -> Result<EventData, EventError> {
        if !looks_like_utc_iso8601(&self.ts) {
            return Err(EventError::BadTimestamp(self.ts.clone()));
        }
        if self.project.trim().is_empty() {
            return Err(EventError::NoProject);
        }
        use EventKind::*;
        let kind = self.kind.as_str();
        // gate.run has a task only when the branch owns one; a main-session gate has none.
        if matches!(
            self.kind,
            TaskClaim
                | TaskRelease
                | TaskStage
                | TaskTick
                | MergeApproved
                | StartRequested
                | TaskAdded
                | TaskEdited
                | TaskRemoved
                | TaskFiles
        ) && self.task.is_none()
        {
            return Err(EventError::NoTask { kind });
        }
        let data = if self.data.is_null() {
            Value::Object(Default::default())
        } else {
            self.data.clone()
        };
        let decode = |d: Value| -> Result<EventData, serde_json::Error> {
            Ok(match self.kind {
                SessionStart => EventData::SessionStart(serde_json::from_value(d)?),
                SessionEnd => EventData::SessionEnd(serde_json::from_value(d)?),
                TaskClaim | TaskRelease => EventData::None,
                AgentStart | AgentStop => EventData::Agent(serde_json::from_value(d)?),
                TaskStage => EventData::Stage(serde_json::from_value(d)?),
                TaskTick => EventData::Tick(serde_json::from_value(d)?),
                GateRun => EventData::Gate(serde_json::from_value(d)?),
                ReviewFinding => EventData::Finding(serde_json::from_value(d)?),
                QuestionOpen | QuestionAnswered => EventData::Question(serde_json::from_value(d)?),
                NeedsYou => EventData::NeedsYou(serde_json::from_value(d)?),
                ToolUse => EventData::Tool(serde_json::from_value(d)?),
                MergeApproved => EventData::Approval(serde_json::from_value(d)?),
                SettingsChanged => EventData::Settings(serde_json::from_value(d)?),
                ActionDelivered => EventData::Delivered(serde_json::from_value(d)?),
                ProjectPaused | ProjectResumed | StartRequested => EventData::None,
                TaskAdded | TaskRemoved => EventData::TaskTitle(serde_json::from_value(d)?),
                TaskEdited => EventData::Edited(serde_json::from_value(d)?),
                RulesChanged => EventData::Rules(serde_json::from_value(d)?),
                OrganiserDecided => EventData::Decided(serde_json::from_value(d)?),
                DecisionReturned => EventData::Returned(serde_json::from_value(d)?),
                TaskFiles => EventData::Files(serde_json::from_value(d)?),
            })
        };
        decode(data).map_err(|source| EventError::BadData { kind, source })
    }
}

/// `YYYY-MM-DDTHH:MM:SS` with optional fraction, ending in `Z`.
fn looks_like_utc_iso8601(ts: &str) -> bool {
    let b = ts.as_bytes();
    if b.len() < 20 || b.last() != Some(&b'Z') {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let fraction = &b[19..b.len() - 1];
    digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && (fraction.is_empty()
            || (fraction[0] == b'.'
                && fraction.len() > 1
                && fraction[1..].iter().all(u8::is_ascii_digit)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_example_parses() {
        let line = r#"{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"task.stage","task":"T3",
            "agent":"implementer","level":"senior","session":"s1","branch":"wt/procmon",
            "data":{"from":"building","to":"verifying"}}"#;
        let e: Event = serde_json::from_str(line).unwrap();
        assert_eq!(e.kind, EventKind::TaskStage);
        assert_eq!(e.level, Some(Level::Senior));
        match e.validate().unwrap() {
            EventData::Stage(s) => assert_eq!((s.from, s.to), (Stage::Building, Stage::Verifying)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn kind_names_round_trip() {
        for k in EventKind::ALL {
            assert_eq!(k.as_str().parse::<EventKind>().unwrap(), k);
            assert_eq!(
                serde_json::to_string(&k).unwrap(),
                format!("\"{}\"", k.as_str())
            );
        }
    }

    #[test]
    fn rejects_bad_events() {
        let base = |kind: &str, data: &str| -> Event {
            serde_json::from_str(&format!(
                r#"{{"ts":"2026-12-21T10:42:07.5Z","project":"kiln","kind":"{kind}","task":"T1","data":{data}}}"#
            ))
            .unwrap()
        };
        assert!(base("session.start", "{}").validate().is_ok());
        assert!(
            base("gate.run", r#"{"result":"maybe"}"#)
                .validate()
                .is_err()
        );
        assert!(
            base("needs-you", r#"{"reason":"merge"}"#)
                .validate()
                .is_ok()
        );
        assert!(
            base("needs-you", r#"{"reason":"lunch"}"#)
                .validate()
                .is_err()
        );
        let mut e = base("session.start", "{}");
        e.ts = "2026-12-21 10:42".into();
        assert!(e.validate().is_err());
        let mut e = base("task.claim", "{}");
        e.task = None;
        assert!(e.validate().is_err());
        let tick = base("task.tick", r#"{"item":2,"text":"builds","done":true}"#);
        assert_eq!(
            tick.validate().unwrap(),
            EventData::Tick(TickData {
                item: 2,
                text: "builds".into(),
                done: true,
            })
        );
        assert!(base("task.tick", r#"{"item":2}"#).validate().is_err());
        let mut e = tick;
        e.task = None;
        assert!(e.validate().is_err());
        assert!(
            serde_json::from_str::<Event>(r#"{"ts":"x","project":"p","kind":"nope"}"#).is_err()
        );
        assert!(base("merge.approved", "{}").validate().is_ok());
        let mut e = base("merge.approved", r#"{"note":"ship it"}"#);
        e.task = None;
        assert!(e.validate().is_err());
        assert!(
            base("settings.changed", r#"{"keys":["checks.on_stop"]}"#)
                .validate()
                .is_ok()
        );
        assert!(base("settings.changed", "{}").validate().is_err());
        assert!(base("task.added", r#"{"title":"x"}"#).validate().is_ok());
        assert!(base("task.added", "{}").validate().is_err());
        let mut e = base("task.removed", r#"{"title":"x"}"#);
        e.task = None;
        assert!(e.validate().is_err());
        assert!(
            base("task.edited", r#"{"fields":["title"]}"#)
                .validate()
                .is_ok()
        );
        let mut e = base("rules.changed", r#"{"count":2}"#);
        e.task = None;
        assert!(e.validate().is_ok());
    }

    /// Lines exactly as scripts/lifecycle.sh, gate.sh and event.sh write them (docs/events.md).
    #[test]
    fn accepts_what_the_hooks_write() {
        let lines = [
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"session.start","task":"T3","session":"s1","branch":"t3-hotkeys","data":{"source":"startup","model":"claude-opus-5-5"}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"agent.start","task":"T3","agent":"implementer","level":"senior","session":"s1","branch":"t3-hotkeys","data":{"role":"implementer","model":"sonnet","id":"a1"}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"gate.run","task":"T3","agent":"implementer","level":"senior","session":"s1","branch":"t3-hotkeys","data":{"result":"fail","attempt":2,"max":1,"seconds":0}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"needs-you","task":"T3","agent":"implementer","level":"senior","session":"s1","branch":"t3-hotkeys","data":{"reason":"gate-exhausted"}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"agent.stop","task":"T3","agent":"implementer","level":"senior","session":"s1","branch":"t3-hotkeys","data":{"role":"implementer","model":"sonnet","id":"a1"}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"task.stage","task":"T3","branch":"t3-hotkeys","data":{"from":"building","to":"review"}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"session.end","task":"T3","session":"s1","branch":"t3-hotkeys","data":{"reason":"exit"}}"#,
            // Main session on main: no task, no agent, no data.
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"gate.run","session":"s1","branch":"main","data":{"result":"pass","attempt":1,"max":3,"seconds":12}}"#,
            r#"{"ts":"2026-12-20T15:37:58Z","project":"demo","kind":"session.end","session":"s1"}"#,
        ];
        for line in lines {
            let e: Event = serde_json::from_str(line).unwrap_or_else(|err| panic!("{line}: {err}"));
            e.validate().unwrap_or_else(|err| panic!("{line}: {err}"));
        }
        let start: Event = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(
            start.validate().unwrap(),
            EventData::SessionStart(SessionStartData {
                source: Some("startup".into()),
                model: Some("claude-opus-5-5".into()),
            })
        );
        let agent: Event = serde_json::from_str(lines[1]).unwrap();
        match agent.validate().unwrap() {
            EventData::Agent(a) => assert_eq!(a.id.as_deref(), Some("a1")),
            other => panic!("not agent data: {other:?}"),
        }
    }
}
