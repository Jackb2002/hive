//! The tools' parameter types as MCP sees them: the inputs in `tools.rs` plus a JSON schema.
//!
//! `tools.rs` stays free of schema code, so each input has a twin here deriving
//! `rmcp::schemars::JsonSchema`, converted with `From`. The conversions build the `tools.rs`
//! structs field by field, so a field added to or removed from an input there fails to compile
//! here until its twin matches. `Stage` and `Level` get hand-written schemas listing
//! `Stage::ALL` / `Level::ALL`, so their names can't drift either; `QuestionAbout`'s is checked
//! against serde by a test.

use crate::model::{AlwaysAsk, Level, QuestionAbout, Risk, Role, Stage};
use crate::store::records::RecordKind;
use crate::tools::{
    AddTaskInput, AnswerInput, AskInput, ClaimTaskInput, DecideAction, DecideInput, EditTaskInput,
    ListTasksInput, MoveTaskInput, SearchRecordsInput, SetRulesInput, TaskIdInput, TickInput,
    WidenInput,
};
use rmcp::schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use std::borrow::Cow;

impl JsonSchema for Stage {
    fn schema_name() -> Cow<'static, str> {
        "Stage".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = Stage::ALL.iter().map(|s| s.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "A task stage (docs/stages.md)",
        })
    }
}

impl JsonSchema for Level {
    fn schema_name() -> Cow<'static, str> {
        "Level".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = Level::ALL.iter().map(|l| l.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "Agent level (docs/components/agents.md)",
        })
    }
}

impl JsonSchema for Role {
    fn schema_name() -> Cow<'static, str> {
        "Role".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = Role::ALL.iter().map(|r| r.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "Who does the task (docs/roles.md); none means developer",
        })
    }
}

impl JsonSchema for Risk {
    fn schema_name() -> Cow<'static, str> {
        "Risk".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = Risk::ALL.iter().map(|r| r.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "How much the task could do harm (docs/components/organiser.md); hive rates a task with none",
        })
    }
}

impl JsonSchema for DecideAction {
    fn schema_name() -> Cow<'static, str> {
        "DecideAction".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = DecideAction::ALL.iter().map(|a| a.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "start or merge a task, answer a question, tick a manual check, settle another decision, pass it to the person, or rate a task's risk",
        })
    }
}

impl JsonSchema for AlwaysAsk {
    fn schema_name() -> Cow<'static, str> {
        "AlwaysAsk".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = AlwaysAsk::ALL.iter().map(|a| a.as_str()).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": "Why the task asks the person whatever the autonomy setting. `sent-back` and `proposed` are hived's own",
        })
    }
}

impl JsonSchema for QuestionAbout {
    fn schema_name() -> Cow<'static, str> {
        "QuestionAbout".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "enum": QUESTION_ABOUT,
            "description": "What a question is about: the project, or hive itself",
        })
    }
}

const QUESTION_ABOUT: [&str; 2] = ["project", "hive"];

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct ListTasksParams {
    /// Only tasks in this stage. Omit for every task.
    #[serde(default)]
    pub stage: Option<Stage>,
}

impl From<ListTasksParams> for ListTasksInput {
    fn from(p: ListTasksParams) -> Self {
        ListTasksInput { stage: p.stage }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct ClaimTaskParams {
    /// Task id, `T3`.
    pub id: String,
    /// Role, as in `agents/<name>.md`: `implementer`, …
    pub agent: String,
    pub level: Level,
    /// The branch the work happens on.
    pub branch: String,
}

impl From<ClaimTaskParams> for ClaimTaskInput {
    fn from(p: ClaimTaskParams) -> Self {
        ClaimTaskInput {
            id: p.id,
            agent: p.agent,
            level: p.level,
            branch: p.branch,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct MoveTaskParams {
    /// Task id, `T3`.
    pub id: String,
    /// The stage to move it to.
    pub to: Stage,
    /// Why, for the event log (and the `needs-you` reason when moving there).
    #[serde(default)]
    pub reason: Option<String>,
}

impl From<MoveTaskParams> for MoveTaskInput {
    fn from(p: MoveTaskParams) -> Self {
        MoveTaskInput {
            id: p.id,
            to: p.to,
            reason: p.reason,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct TaskIdParams {
    /// Task id, `T3`.
    pub id: String,
}

impl From<TaskIdParams> for TaskIdInput {
    fn from(p: TaskIdParams) -> Self {
        TaskIdInput { id: p.id }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct WidenParams {
    /// The task you have claimed, `T3`.
    pub id: String,
    /// Glob patterns to add to its `files`, at least one.
    pub globs: Vec<String>,
    /// One line: why the task needs them.
    pub why: String,
}

impl From<WidenParams> for WidenInput {
    fn from(p: WidenParams) -> Self {
        WidenInput {
            id: p.id,
            globs: p.globs,
            why: p.why,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct TickParams {
    /// Task id, `T3`.
    pub id: String,
    /// The done-when item's position in the task's list as `list_tasks` returns it, from 1.
    #[schemars(range(min = 1))]
    pub item: u32,
    /// `false` unticks it. Default `true`.
    #[serde(default = "ticked")]
    pub done: bool,
}

fn ticked() -> bool {
    true
}

impl From<TickParams> for TickInput {
    fn from(p: TickParams) -> Self {
        TickInput {
            id: p.id,
            item: p.item,
            done: p.done,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct AskParams {
    /// The question, for the person running hive.
    pub question: String,
    /// The task it blocks, if any: that task moves to `needs-you`.
    #[serde(default)]
    pub task: Option<String>,
    /// `hive` for a question about hive itself; default `project`.
    #[serde(default)]
    pub about: Option<QuestionAbout>,
    /// Where to read more: a link or a path.
    #[serde(default)]
    pub context: Option<String>,
}

impl From<AskParams> for AskInput {
    fn from(p: AskParams) -> Self {
        AskInput {
            question: p.question,
            task: p.task,
            about: p.about,
            context: p.context,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct AnswerParams {
    /// Question id, `Q3`.
    pub id: String,
    pub text: String,
}

impl From<AnswerParams> for AnswerInput {
    fn from(p: AnswerParams) -> Self {
        AnswerInput {
            id: p.id,
            text: p.text,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct AddTaskParams {
    /// Short imperative title, one line.
    pub title: String,
    /// Link to the doc section describing the work (`docs/x.md#part`).
    #[serde(default)]
    pub spec: String,
    /// Glob patterns of the files the task may change.
    #[serde(default)]
    pub files: Vec<String>,
    /// Checklist items, one line each; start one with `Manual check:` when a person must check it.
    #[serde(default)]
    pub done_when: Vec<String>,
    /// Ids of tasks that must be done first (they must exist).
    #[serde(default)]
    pub depends: Vec<String>,
    /// Who does it; omit for the Developer.
    #[serde(default)]
    pub role: Option<Role>,
    /// `backlog`, `spec` or `planned` (the default).
    #[serde(default)]
    pub stage: Option<Stage>,
    /// `low`, `medium` or `high`; omit it and hive rates the task later.
    #[serde(default)]
    pub risk: Option<Risk>,
    /// One line: why that level. Needed with `risk`.
    #[serde(default)]
    pub risk_reason: Option<String>,
}

impl From<AddTaskParams> for AddTaskInput {
    fn from(p: AddTaskParams) -> Self {
        AddTaskInput {
            title: p.title,
            spec: p.spec,
            files: p.files,
            done_when: p.done_when,
            depends: p.depends,
            role: p.role,
            stage: p.stage,
            risk: p.risk,
            risk_reason: p.risk_reason,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct EditTaskParams {
    /// Task id, `T3`.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub spec: Option<String>,
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// The whole new list; an item with the same text as an old one keeps its tick.
    #[serde(default)]
    pub done_when: Option<Vec<String>>,
    #[serde(default)]
    pub depends: Option<Vec<String>>,
    /// A role to set; `null` clears it (back to the default developer).
    #[serde(default, deserialize_with = "crate::tools::double_option")]
    pub role: Option<Option<Role>>,
    /// A first level, or a raise. Lower one with `decide`, `action: "rate"`.
    #[serde(default, deserialize_with = "crate::tools::double_option")]
    pub risk: Option<Option<Risk>>,
    /// One line: why that level. Needed with a new `risk`.
    #[serde(default)]
    pub risk_reason: Option<String>,
}

impl From<EditTaskParams> for EditTaskInput {
    fn from(p: EditTaskParams) -> Self {
        EditTaskInput {
            id: p.id,
            title: p.title,
            spec: p.spec,
            files: p.files,
            done_when: p.done_when,
            depends: p.depends,
            role: p.role,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct DecideParams {
    pub action: DecideAction,
    /// One line: why.
    pub reason: String,
    /// The task, `T3`: for start, merge, tick, settle, pass and rate.
    #[serde(default)]
    pub task: Option<String>,
    /// The question, `Q3`: for answer and pass.
    #[serde(default)]
    pub question: Option<String>,
    /// For tick: the done-when item's position, from 1.
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub item: Option<u32>,
    /// For answer: the answer. For settle: what you decided.
    #[serde(default)]
    pub text: Option<String>,
    /// For rate: the level.
    #[serde(default)]
    pub risk: Option<Risk>,
    /// For rate: set when the task must always ask; its level is then `high`.
    #[serde(default)]
    pub asks: Option<AlwaysAsk>,
}

impl From<DecideParams> for DecideInput {
    fn from(p: DecideParams) -> Self {
        DecideInput {
            action: p.action,
            reason: p.reason,
            task: p.task,
            question: p.question,
            item: p.item,
            text: p.text,
            risk: p.risk,
            asks: p.asks,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct SetRulesParams {
    /// The board's rules, one line each; replaces the old list.
    pub rules: Vec<String>,
    /// Free text shown above the rules; omit to keep it.
    #[serde(default)]
    pub intro: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct SearchRecordsParams {
    /// Each word must be in a record's text, or in its task's title or id.
    #[serde(default)]
    pub words: Option<String>,
    /// Only this task's records (`T3`).
    #[serde(default)]
    pub task: Option<String>,
    /// Only one kind: brief, report, review or check.
    #[serde(default)]
    pub kind: Option<RecordKindParam>,
    /// How many, at most 10; 5 when not given.
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "lowercase")]
pub enum RecordKindParam {
    Brief,
    Report,
    Review,
    Check,
}

impl From<SearchRecordsParams> for SearchRecordsInput {
    fn from(p: SearchRecordsParams) -> Self {
        SearchRecordsInput {
            words: p.words,
            task: p.task,
            kind: p.kind.map(|k| match k {
                RecordKindParam::Brief => RecordKind::Brief,
                RecordKindParam::Report => RecordKind::Report,
                RecordKindParam::Review => RecordKind::Review,
                RecordKindParam::Check => RecordKind::Check,
            }),
            limit: p.limit,
        }
    }
}

impl From<SetRulesParams> for SetRulesInput {
    fn from(p: SetRulesParams) -> Self {
        SetRulesInput {
            rules: p.rules,
            intro: p.intro,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::schemars::schema_for;

    #[test]
    fn stage_schema_lists_every_stage() {
        let schema = serde_json::to_value(schema_for!(Stage)).unwrap();
        let names = schema["enum"].as_array().unwrap();
        assert_eq!(names.len(), Stage::ALL.len());
        for s in Stage::ALL {
            assert!(names.contains(&s.as_str().into()), "{s} missing");
        }
    }

    #[test]
    fn question_about_schema_matches_serde() {
        for name in QUESTION_ABOUT {
            let about: QuestionAbout = serde_json::from_value(name.into()).unwrap();
            assert_eq!(serde_json::to_value(about).unwrap(), name);
        }
        assert!(serde_json::from_value::<QuestionAbout>("other".into()).is_err());
    }

    #[test]
    fn params_read_the_same_json_as_the_inputs() {
        let json = r#"{"id":"T3","agent":"implementer","level":"senior","branch":"wt/procmon"}"#;
        let via_params: ClaimTaskInput = serde_json::from_str::<ClaimTaskParams>(json)
            .unwrap()
            .into();
        let direct: ClaimTaskInput = serde_json::from_str(json).unwrap();
        assert_eq!(format!("{via_params:?}"), format!("{direct:?}"));

        let json = r#"{"id":"T3","to":"needs-you"}"#;
        let via_params: MoveTaskInput =
            serde_json::from_str::<MoveTaskParams>(json).unwrap().into();
        let direct: MoveTaskInput = serde_json::from_str(json).unwrap();
        assert_eq!(format!("{via_params:?}"), format!("{direct:?}"));

        for json in [
            r#"{"id":"T3","item":2}"#,
            r#"{"id":"T3","item":1,"done":false}"#,
        ] {
            let via_params: TickInput = serde_json::from_str::<TickParams>(json).unwrap().into();
            let direct: TickInput = serde_json::from_str(json).unwrap();
            assert_eq!(format!("{via_params:?}"), format!("{direct:?}"));
        }

        let json =
            r#"{"question":"Which crate?","task":"T3","about":"hive","context":"docs/x.md"}"#;
        let via_params: AskInput = serde_json::from_str::<AskParams>(json).unwrap().into();
        let direct: AskInput = serde_json::from_str(json).unwrap();
        assert_eq!(format!("{via_params:?}"), format!("{direct:?}"));
    }
}
