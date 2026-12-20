//! The tools' parameter types as MCP sees them: the inputs in `tools.rs` plus a JSON schema.
//!
//! `tools.rs` stays free of schema code, so each input has a twin here deriving
//! `rmcp::schemars::JsonSchema`, converted with `From`. The conversions build the `tools.rs`
//! structs field by field, so a field added to or removed from an input there fails to compile
//! here until its twin matches. `Stage` and `Level` get hand-written schemas listing
//! `Stage::ALL` / `Level::ALL`, so their names can't drift either; `QuestionAbout`'s is checked
//! against serde by a test.

use crate::model::{Level, QuestionAbout, Stage};
use crate::tools::{
    AnswerInput, AskInput, ClaimTaskInput, ListTasksInput, MoveTaskInput, TaskIdInput, TickInput,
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
