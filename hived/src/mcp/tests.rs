//! Speaks MCP to [`HiveServer`] as a client would: newline-delimited JSON-RPC over an
//! in-process pipe, against an in-memory fake of [`HiveTools`].

use super::*;
use crate::model::{CheckItem, Question, QuestionAbout, QuestionStatus, Stage, Task};
use crate::tools::{
    AddTaskInput, AnswerInput, AskInput, BoardRules, Claim, ClaimTaskInput, EditTaskInput,
    ListTasksInput, MoveTaskInput, Roundup, SetRulesInput, TaskIdInput, TaskView, TickInput,
};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

/// Just enough of a board to tell a claim from a refusal.
struct FakeBoard {
    tasks: Mutex<Vec<TaskView>>,
}

fn task(id: &str, stage: Stage) -> TaskView {
    TaskView {
        task: Task {
            id: id.into(),
            title: format!("Task {id}"),
            stage,
            depends: vec![],
            owner: None,
            files: vec!["src/**".into()],
            spec: "PLAN.md".into(),
            done_when: vec![],
            role: None,
        },
        ready: stage == Stage::Planned,
        claim: None,
        stage_since: "2026-12-20T10:00:00Z".into(),
        blocked_reason: None,
        approved: false,
        needs_you_reason: None,
        start_requested: None,
    }
}

impl FakeBoard {
    fn new() -> Self {
        let mut t1 = task("T1", Stage::Planned);
        t1.task.done_when = vec![
            CheckItem::new("builds", false),
            CheckItem::new("Manual check: looks right", false),
        ];
        FakeBoard {
            tasks: Mutex::new(vec![t1, task("T2", Stage::Backlog)]),
        }
    }
}

impl HiveTools for FakeBoard {
    fn list_tasks(&self, input: ListTasksInput) -> ToolResult<Vec<TaskView>> {
        let tasks = self.tasks.lock().unwrap();
        Ok(tasks
            .iter()
            .filter(|t| input.stage.is_none_or(|s| t.task.stage == s))
            .cloned()
            .collect())
    }

    fn next_ready(&self) -> ToolResult<Vec<TaskView>> {
        let tasks = self.tasks.lock().unwrap();
        Ok(tasks.iter().filter(|t| t.ready).cloned().collect())
    }

    fn claim_task(&self, input: ClaimTaskInput) -> ToolResult<TaskView> {
        let mut tasks = self.tasks.lock().unwrap();
        let t = tasks
            .iter_mut()
            .find(|t| t.task.id == input.id)
            .ok_or_else(|| ToolError::UnknownTask(input.id.clone()))?;
        if let Some(claim) = &t.claim {
            return Err(ToolError::AlreadyClaimed {
                id: input.id,
                branch: claim.branch.clone(),
            });
        }
        if !t.ready {
            return Err(ToolError::NotReady {
                id: input.id,
                stage: t.task.stage,
                waiting_on: vec![],
            });
        }
        t.task.stage = Stage::Building;
        t.task.owner = Some(input.branch.clone());
        t.ready = false;
        t.claim = Some(Claim {
            agent: input.agent,
            level: input.level,
            branch: input.branch,
            session: None,
            since: "2026-12-20T10:05:00Z".into(),
        });
        Ok(t.clone())
    }

    fn move_task(&self, input: MoveTaskInput) -> ToolResult<TaskView> {
        Err(ToolError::UnknownTask(input.id))
    }

    fn release_task(&self, input: TaskIdInput) -> ToolResult<TaskView> {
        Err(ToolError::NotClaimed { id: input.id })
    }

    fn tick(&self, input: TickInput) -> ToolResult<TaskView> {
        let mut tasks = self.tasks.lock().unwrap();
        let t = tasks
            .iter_mut()
            .find(|t| t.task.id == input.id)
            .ok_or_else(|| ToolError::UnknownTask(input.id.clone()))?;
        let count = t.task.done_when.len();
        let item = (input.item as usize)
            .checked_sub(1)
            .and_then(|i| t.task.done_when.get_mut(i))
            .ok_or(ToolError::UnknownItem {
                id: input.id,
                item: input.item,
                count,
            })?;
        item.done = input.done;
        Ok(t.clone())
    }

    /// Echoes the question back, so a test can see what reached the tool.
    fn ask(&self, input: AskInput) -> ToolResult<Question> {
        if let Some(task) = &input.task
            && !self
                .tasks
                .lock()
                .unwrap()
                .iter()
                .any(|t| &t.task.id == task)
        {
            return Err(ToolError::UnknownTask(task.clone()));
        }
        Ok(Question {
            id: "Q1".into(),
            text: input.question,
            task: input.task,
            about: input.about.unwrap_or(QuestionAbout::Project),
            context: input.context,
            status: QuestionStatus::Open,
            answer: None,
            raised_at: "2026-12-20T10:06:00Z".into(),
            answered_at: None,
        })
    }

    fn answer(&self, input: AnswerInput) -> ToolResult<Question> {
        Err(ToolError::UnknownQuestion(input.id))
    }

    fn roundup(&self) -> ToolResult<Roundup> {
        Ok(Roundup {
            counts: Stage::ALL.iter().map(|s| (*s, 0)).collect(),
            ready: vec!["T1".into()],
            open_questions: vec![],
            next_step: "Claim T1.".into(),
        })
    }

    fn add_task(&self, input: AddTaskInput) -> ToolResult<TaskView> {
        if input.title.trim().is_empty() {
            return Err(ToolError::BadTask("a task needs a title".into()));
        }
        let mut tasks = self.tasks.lock().unwrap();
        let mut t = task(&format!("T{}", tasks.len() + 1), Stage::Planned);
        t.task.title = input.title;
        tasks.push(t.clone());
        Ok(t)
    }

    fn edit_task(&self, input: EditTaskInput) -> ToolResult<TaskView> {
        Err(ToolError::UnknownTask(input.id))
    }

    fn remove_task(&self, input: TaskIdInput) -> ToolResult<TaskView> {
        Err(ToolError::CantRemove {
            id: input.id,
            why: "it is claimed".into(),
        })
    }

    fn get_rules(&self) -> ToolResult<BoardRules> {
        Ok(BoardRules {
            intro: String::new(),
            rules: vec!["Only T1 changes Cargo.toml.".into()],
        })
    }

    fn set_rules(&self, input: SetRulesInput) -> ToolResult<BoardRules> {
        Ok(BoardRules {
            intro: input.intro.unwrap_or_default(),
            rules: input.rules,
        })
    }
}

/// The client end of the pipe.
struct Client {
    writer: WriteHalf<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    next_id: u64,
}

impl Client {
    /// Starts `tools` behind an MCP server on one end of a pipe and does the handshake.
    async fn start<T: HiveTools + Send + Sync + 'static>(tools: T) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let running = HiveServer::new(tools).serve(theirs).await.unwrap();
            let _ = running.waiting().await;
        });
        let (reader, writer) = tokio::io::split(ours);
        let mut client = Client {
            writer,
            lines: BufReader::new(reader).lines(),
            next_id: 1,
        };
        let init = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "hived-test", "version": "0"},
                }),
            )
            .await;
        assert_eq!(init["result"]["serverInfo"]["name"], "hive", "{init}");
        assert!(
            init["result"]["capabilities"]["tools"].is_object(),
            "{init}"
        );
        client
            .send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        client
    }

    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.flush().await.unwrap();
    }

    /// Sends a request and returns the whole response (`result` or `error`).
    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let line = self
                    .lines
                    .next_line()
                    .await
                    .unwrap()
                    .expect("server hung up");
                let message: Value = serde_json::from_str(&line).unwrap();
                if message["id"] == id {
                    return message;
                }
            }
        })
        .await
        .expect("no answer within 10 s")
    }

    /// Calls a tool; returns (is_error, the text it answered).
    async fn call(&mut self, tool: &str, arguments: Value) -> (bool, String) {
        let response = self
            .request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await;
        let result = &response["result"];
        assert!(result.is_object(), "{tool}: {response}");
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        (result["isError"] == true, text)
    }
}

#[tokio::test]
async fn lists_every_tool_with_its_schema() {
    let mut client = Client::start(FakeBoard::new()).await;
    let response = client.request("tools/list", json!({})).await;
    let tools = response["result"]["tools"].as_array().unwrap();

    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_task",
            "answer",
            "ask",
            "claim_task",
            "decide",
            "edit_task",
            "get_rules",
            "list_tasks",
            "move_task",
            "next_ready",
            "release_task",
            "remove_task",
            "roundup",
            "search_records",
            "set_rules",
            "tick",
            "widen_files"
        ]
    );

    let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
    let claim = &tool("claim_task")["inputSchema"];
    let mut required: Vec<&str> = claim["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    required.sort();
    assert_eq!(required, ["agent", "branch", "id", "level"]);
    let level = serde_json::to_string(&claim).unwrap();
    assert!(
        level.contains("senior") && level.contains("junior"),
        "{claim}"
    );

    let list = &tool("list_tasks")["inputSchema"];
    assert!(
        list["required"].as_array().is_none_or(|r| r.is_empty()),
        "{list}"
    );
    assert!(
        serde_json::to_string(list).unwrap().contains("needs-you"),
        "{list}"
    );

    let tick = &tool("tick")["inputSchema"];
    let mut required: Vec<&str> = tick["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    required.sort();
    assert_eq!(required, ["id", "item"], "{tick}");
    assert_eq!(tick["properties"]["item"]["minimum"], 1, "{tick}");
    assert_eq!(tick["properties"]["done"]["type"], "boolean", "{tick}");

    let ask = &tool("ask")["inputSchema"];
    assert_eq!(ask["required"], json!(["question"]), "{ask}");
    for field in ["task", "about", "context"] {
        assert!(ask["properties"][field].is_object(), "{field}: {ask}");
    }
    assert!(
        serde_json::to_string(ask).unwrap().contains("\"hive\""),
        "{ask}"
    );

    assert_eq!(tool("roundup")["annotations"]["readOnlyHint"], true);
    for t in tools {
        assert!(
            t["description"].as_str().is_some_and(|d| !d.is_empty()),
            "{t}"
        );
    }
}

#[tokio::test]
async fn calls_reach_the_tools_and_answer_json() {
    let mut client = Client::start(FakeBoard::new()).await;

    let (is_error, text) = client.call("next_ready", json!({})).await;
    assert!(!is_error, "{text}");
    let ready: Vec<TaskView> = serde_json::from_str(&text).unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].task.id, "T1");

    let (is_error, text) = client
        .call(
            "claim_task",
            json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "wt/a"}),
        )
        .await;
    assert!(!is_error, "{text}");
    let claimed: TaskView = serde_json::from_str(&text).unwrap();
    assert_eq!(claimed.task.stage, Stage::Building);
    assert_eq!(claimed.claim.unwrap().branch, "wt/a");

    let (is_error, text) = client
        .call("list_tasks", json!({"stage": "building"}))
        .await;
    assert!(!is_error, "{text}");
    let building: Vec<TaskView> = serde_json::from_str(&text).unwrap();
    assert_eq!(building.len(), 1);

    let (is_error, text) = client.call("roundup", json!({})).await;
    assert!(!is_error, "{text}");
    let roundup: Roundup = serde_json::from_str(&text).unwrap();
    assert_eq!(roundup.next_step, "Claim T1.");

    let (is_error, text) = client.call("tick", json!({"id": "T1", "item": 2})).await;
    assert!(!is_error, "{text}");
    let ticked: TaskView = serde_json::from_str(&text).unwrap();
    let done: Vec<bool> = ticked.task.done_when.iter().map(|c| c.done).collect();
    assert_eq!(done, [false, true]);
    let (is_error, text) = client
        .call("tick", json!({"id": "T1", "item": 2, "done": false}))
        .await;
    assert!(!is_error, "{text}");
    let unticked: TaskView = serde_json::from_str(&text).unwrap();
    assert!(unticked.task.done_when.iter().all(|c| !c.done));

    let (is_error, text) = client
        .call(
            "ask",
            json!({"question": "Is the tray icon right?", "task": "T1", "about": "hive", "context": "https://example.com/t1"}),
        )
        .await;
    assert!(!is_error, "{text}");
    let q: Question = serde_json::from_str(&text).unwrap();
    assert_eq!(q.about, QuestionAbout::Hive);
    assert_eq!(q.context.as_deref(), Some("https://example.com/t1"));
}

#[tokio::test]
async fn tool_errors_come_back_as_error_results_with_the_message() {
    let mut client = Client::start(FakeBoard::new()).await;
    let claim = |id: &str, branch: &str| json!({"id": id, "agent": "implementer", "level": "junior", "branch": branch});

    let (is_error, _) = client.call("claim_task", claim("T1", "wt/a")).await;
    assert!(!is_error);
    let (is_error, text) = client.call("claim_task", claim("T1", "wt/b")).await;
    assert!(is_error);
    assert_eq!(text, "T1 is already claimed by wt/a");

    let (is_error, text) = client.call("claim_task", claim("T9", "wt/b")).await;
    assert!(is_error);
    assert_eq!(text, "no task T9 in this project");

    let (is_error, text) = client.call("claim_task", claim("T2", "wt/b")).await;
    assert!(is_error);
    assert_eq!(text, "T2 is not ready: it is `backlog`");

    let (is_error, text) = client
        .call("answer", json!({"id": "Q4", "text": "yes"}))
        .await;
    assert!(is_error);
    assert_eq!(text, "no question Q4 in this project");

    let (is_error, text) = client.call("tick", json!({"id": "T9", "item": 1})).await;
    assert!(is_error);
    assert_eq!(text, "no task T9 in this project");
    let (is_error, text) = client.call("tick", json!({"id": "T1", "item": 3})).await;
    assert!(is_error);
    assert_eq!(
        text,
        "T1 has no done-when item 3: it has 2 (numbered from 1)"
    );
}

/// rmcp answers arguments that don't fit the schema with an error result (so the agent can
/// read why and retry), and an unknown tool with a JSON-RPC error.
#[tokio::test]
async fn bad_arguments_are_error_results() {
    let mut client = Client::start(FakeBoard::new()).await;

    let (is_error, text) = client.call("list_tasks", json!({"stage": "nope"})).await;
    assert!(is_error);
    assert!(text.contains("unknown variant `nope`"), "{text}");

    let (is_error, text) = client.call("claim_task", json!({"id": "T1"})).await;
    assert!(is_error);
    assert!(text.contains("missing field"), "{text}");

    let response = client
        .request(
            "tools/call",
            json!({"name": "no_such_tool", "arguments": {}}),
        )
        .await;
    assert!(response["error"].is_object(), "{response}");
}

#[tokio::test]
async fn board_tools_answer_and_refuse_over_mcp() {
    let mut client = Client::start(FakeBoard::new()).await;
    let (is_error, text) = client
        .call(
            "add_task",
            json!({"title": "Add export", "files": ["src/**"], "done_when": ["prints"], "role": "writer"}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["id"], "T3");
    let (is_error, text) = client.call("add_task", json!({"title": " "})).await;
    assert!(is_error);
    assert_eq!(text, "a task needs a title");
    let (is_error, text) = client
        .call("add_task", json!({"title": "x", "role": "boss"}))
        .await;
    assert!(is_error, "an unknown role is refused: {text}");
    let (is_error, text) = client.call("remove_task", json!({"id": "T1"})).await;
    assert!(is_error);
    assert_eq!(text, "can't remove T1: it is claimed");
    let (is_error, text) = client.call("get_rules", json!({})).await;
    assert!(!is_error);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["rules"][0],
        "Only T1 changes Cargo.toml."
    );
    let (is_error, text) = client
        .call("set_rules", json!({"rules": ["a"], "intro": "b"}))
        .await;
    assert!(!is_error);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"intro": "b", "rules": ["a"]})
    );
}

#[tokio::test]
async fn outside_a_project_every_tool_says_so() {
    let mut client = Client::start(Unavailable::no_project()).await;
    for (tool, args) in [
        ("roundup", json!({})),
        ("list_tasks", json!({})),
        ("release_task", json!({"id": "T1"})),
        ("add_task", json!({"title": "x"})),
        ("get_rules", json!({})),
    ] {
        let (is_error, text) = client.call(tool, args).await;
        assert!(is_error, "{tool}");
        assert_eq!(text, ToolError::NoProject.to_string());
    }
}
