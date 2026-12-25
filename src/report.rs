use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use windows::Win32::Foundation::{FILETIME, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA,
};
use windows::core::w;

use crate::hooks::Agent;
use crate::json::Value;

pub const MARK: usize = 0x496E6C74;
const LARGEST_INPUT: u64 = 64 << 20;
const ANSWER_MS: u32 = 1000;
const LONGEST_NAME: usize = 60;
const LONGEST_DETAIL: usize = 160;
const TITLE_ROOM: u64 = 512 << 10;
const NAMELESS: &str = "New chat";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Prompt,
    Tool,
    Result,
    Ask,
    Done,
    Failed,
    Stopped,
    End,
}

impl Kind {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Prompt, "prompt"),
        (Self::Tool, "tool"),
        (Self::Result, "result"),
        (Self::Ask, "ask"),
        (Self::Done, "done"),
        (Self::Failed, "failed"),
        (Self::Stopped, "stopped"),
        (Self::End, "end"),
    ];
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub agent: Agent,
    pub kind: Kind,
    pub helper: bool,
    pub time: u64,
    pub session: String,
    pub project: String,
    pub detail: String,
}

impl Report {
    fn write(&self) -> String {
        let kind =
            Kind::ALL.iter().find(|(kind, _)| *kind == self.kind).map_or("", |(_, name)| name);
        let (agent, helper) = (self.agent.key(), u8::from(self.helper));
        let (session, project, detail) = (&self.session, &self.project, &self.detail);
        format!("{agent}\t{kind}\t{helper}\t{}\t{session}\t{project}\t{detail}", self.time)
    }

    pub fn read(text: &str) -> Option<Self> {
        let [agent, kind, helper, time, session, project, detail] =
            text.split('\t').collect::<Vec<_>>()[..]
        else {
            return None;
        };
        Some(Self {
            agent: Agent::from_key(agent)?,
            kind: Kind::ALL.iter().find(|(_, name)| *name == kind)?.0,
            helper: helper == "1",
            time: time.parse().ok()?,
            session: short(session, LONGEST_NAME),
            project: short(project, LONGEST_NAME),
            detail: short(detail, LONGEST_DETAIL),
        })
    }

    fn understand(agent: Agent, input: &str, folder: Option<String>, time: u64) -> Option<Self> {
        let input = Value::parse(input)?;
        let tool = input.text("tool_name").unwrap_or_default();
        let doing = || describe(&tool, input.get("tool_input"));
        let question = question(&tool);
        let (kind, detail) = match input.text("hook_event_name")?.as_str() {
            "UserPromptSubmit" => (Kind::Prompt, String::new()),
            "PreToolUse" => match question {
                Some(question) => (Kind::Ask, question.to_string()),
                None => (Kind::Tool, doing()),
            },
            "PostToolUse" | "PostToolUseFailure" => (Kind::Result, String::new()),
            "PermissionRequest" => {
                let asked = question.map(String::from);
                (Kind::Ask, asked.unwrap_or_else(|| format!("Asks to allow: {}", doing())))
            }
            "Stop" => (Kind::Done, input.text("last_assistant_message").unwrap_or_default()),
            "StopFailure" => (Kind::Failed, String::new()),
            "Interrupt" => (Kind::Stopped, String::new()),
            "SessionEnd" => (Kind::End, String::new()),
            _ => return None,
        };
        let project = [folder, input.text("cwd")]
            .into_iter()
            .flatten()
            .find_map(|folder| project(&folder))
            .or_else(|| input.text("session_title"))
            .or_else(|| title(Path::new(&input.text("transcript_path")?)))
            .unwrap_or_else(|| NAMELESS.to_string());
        Some(Self {
            agent,
            kind,
            helper: input.get("agent_id").is_some(),
            time,
            session: short(&input.text("session_id")?, LONGEST_NAME),
            project: short(&project, LONGEST_NAME),
            detail: short(&detail, LONGEST_DETAIL),
        })
    }
}

fn project(folder: &str) -> Option<String> {
    let folder = folder.split_once("/.claude/worktrees/").map_or(folder, |(main, _)| main);
    let folder = folder.split_once("\\.claude\\worktrees\\").map_or(folder, |(main, _)| main);
    let folder = Path::new(folder);
    let temporary = |name: &str| name == "scratch-workspaces" || name.starts_with("scratch-20");
    let home = std::env::var_os("USERPROFILE");
    if folder.iter().any(|part| part.to_str().is_some_and(temporary))
        || folder.starts_with(std::env::temp_dir())
        || home.is_some_and(|home| folder == Path::new(&home))
    {
        return None;
    }
    let root = folder.ancestors().find(|parent| parent.join(".git").exists());
    Some(root.unwrap_or(folder).file_name()?.to_string_lossy().into_owned())
}

fn title(transcript: &Path) -> Option<String> {
    let mut file = File::open(transcript).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TITLE_ROOM);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut end = Vec::new();
    file.take(TITLE_ROOM).read_to_end(&mut end).ok()?;
    let end = String::from_utf8_lossy(&end);
    let lines = end.lines().rev().filter(|line| line.contains("\"customTitle\""));
    lines.filter_map(Value::parse).find_map(|line| line.text("customTitle"))
}

fn short(text: &str, most: usize) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let line = line.trim_start_matches(['#', '*', '>', '-', ' ']);
    line.split(char::is_control).collect::<Vec<_>>().join(" ").chars().take(most).collect()
}

fn question(tool: &str) -> Option<&'static str> {
    match tool {
        "AskUserQuestion" | "request_user_input" => Some("Has a question for you"),
        "ExitPlanMode" => Some("Has a plan for you to read"),
        _ => None,
    }
}

fn describe(tool: &str, input: Option<&Value>) -> String {
    let field = |name: &str| input.and_then(|input| input.text(name)).unwrap_or_default();
    let file = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
    match tool {
        "Bash" | "PowerShell" | "shell" => match field("description") {
            text if text.is_empty() => format!("Running {}", program(&field("command"))),
            text => text,
        },
        "Edit" | "Write" | "MultiEdit" => format!("Editing {}", file(&field("file_path"))),
        "NotebookEdit" => format!("Editing {}", file(&field("notebook_path"))),
        "apply_patch" => {
            let patch = field("command");
            let path = patch.lines().find_map(|line| {
                line.strip_prefix("*** ")?.split_once(" File: ").map(|(_, path)| path.trim())
            });
            format!("Editing {}", path.map_or("files".to_string(), file))
        }
        "Read" => format!("Reading {}", file(&field("file_path"))),
        "Grep" | "Glob" | "ToolSearch" => "Searching".to_string(),
        "WebSearch" | "WebFetch" | "web_search" => "Reading the web".to_string(),
        "Agent" | "Task" => "Running a helper".to_string(),
        _ => match tool.strip_prefix("mcp__").and_then(|name| name.split_once("__")) {
            Some((server, _)) => format!("Using {}", server.replace('_', " ")),
            None => format!("Using {tool}"),
        },
    }
}

fn program(command: &str) -> String {
    let parts = command.split(['\n', ';', '|', '&']).map(str::trim);
    let main = parts.into_iter().find(|part| {
        let first = part.split_whitespace().next().unwrap_or_default();
        !first.is_empty() && !first.contains('=') && !matches!(first, "cd" | "export" | "set")
    });
    let mut words = main.unwrap_or("a command").split_whitespace();
    let first = words.next().unwrap_or_default().trim_matches(['"', '\'']);
    let first = first.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain = |word: &&str| word.chars().all(|letter| letter.is_ascii_lowercase());
    match words.next().filter(plain) {
        Some(second) => format!("{first} {second}"),
        None => first.to_string(),
    }
}

pub fn send(agent: &str) {
    let Some(agent) = Agent::from_key(agent) else { return };
    let mut input = Vec::new();
    let _ = std::io::stdin().take(LARGEST_INPUT).read_to_end(&mut input);
    let folder = std::env::var("CLAUDE_PROJECT_DIR").ok().filter(|_| agent == Agent::Claude);
    let input = String::from_utf8_lossy(&input);
    let Some(report) = Report::understand(agent, &input, folder, started()) else { return };
    let text = report.write();
    let data =
        COPYDATASTRUCT { dwData: MARK, cbData: text.len() as u32, lpData: text.as_ptr() as _ };
    unsafe {
        let Ok(window) = FindWindowW(w!("InletNotch"), None) else { return };
        let data = LPARAM(&data as *const _ as isize);
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            data,
            SMTO_ABORTIFHUNG,
            ANSWER_MS,
            None,
        );
    }
}

fn started() -> u64 {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user);
    }
    (created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn understood(input: &str) -> Report {
        Report::understand(Agent::Claude, input, None, 7).unwrap()
    }

    #[test]
    fn events_become_reports() {
        let report = understood(
            r#"{"session_id":"s1","cwd":"C:\\Projects\\Inlet\\","hook_event_name":"PreToolUse",
                "tool_name":"Edit","tool_input":{"file_path":"C:\\a\\render.rs"},"agent_id":"x"}"#,
        );
        assert_eq!(report.kind, Kind::Tool);
        assert_eq!(report.detail, "Editing render.rs");
        assert_eq!((report.project.as_str(), report.session.as_str()), ("Inlet", "s1"));
        assert!(report.helper);
        assert_eq!(Report::read(&report.write()), Some(report));
    }

    #[test]
    fn a_project_is_named_after_its_repository() {
        let folder = std::env::current_dir().unwrap().join("src");
        assert_eq!(project(folder.to_str().unwrap()).unwrap().to_lowercase(), "inlet");
        assert_eq!(project("C:\\none\\shop\\.claude\\worktrees\\a-1").unwrap(), "shop");
        assert_eq!(project("C:\\none\\site\\").unwrap(), "site");
        assert_eq!(project("C:\\x\\scratch-workspaces\\a\\b"), None);
        assert_eq!(project("C:\\x\\scratch-2026-12-24-9ec811"), None);
        assert_eq!(project(std::env::temp_dir().join("a").to_str().unwrap()), None);
    }

    #[test]
    fn a_session_without_a_project_has_its_title() {
        let file = std::env::temp_dir().join(format!("inlet-title-{}.jsonl", std::process::id()));
        let line = |title: &str| format!(r#"{{"type":"custom-title","customTitle":"{title}"}}"#);
        let text = format!("{}\n{{\"a\":1}}\n{}\n{{\"cut", line("Old"), line("New one"));
        std::fs::write(&file, text).unwrap();
        let path = file.to_str().unwrap().replace('\\', "/");
        let read = |more: &str| {
            understood(&format!(
                r#"{{"session_id":"s","cwd":"C:/a/scratch-2026-1","hook_event_name":"Stop"{more}}}"#
            ))
            .project
        };
        assert_eq!(read(&format!(r#","transcript_path":"{path}""#)), "New one");
        assert_eq!(read(r#","session_title":"Given""#), "Given");
        assert_eq!(read(""), NAMELESS);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_answer_is_cut_to_its_first_line() {
        let report = understood(
            r#"{"session_id":"s","cwd":"/a/b","hook_event_name":"Stop",
                "last_assistant_message":"\n## All\tdone.\nMore"}"#,
        );
        assert_eq!((report.kind, report.detail.as_str()), (Kind::Done, "All done."));
        assert_eq!(report.project, "b");
    }

    #[test]
    fn questions_and_permissions_wait_for_the_user() {
        let ask = |event: &str, tool: &str| {
            understood(&format!(
                r#"{{"session_id":"s","cwd":"/a","hook_event_name":"{event}","tool_name":"{tool}",
                    "tool_input":{{"command":"git push origin main"}}}}"#
            ))
        };
        let permission = ask("PermissionRequest", "Bash");
        assert_eq!(permission.kind, Kind::Ask);
        assert_eq!(permission.detail, "Asks to allow: Running git push");
        for event in ["PreToolUse", "PermissionRequest"] {
            let question = ask(event, "AskUserQuestion");
            assert_eq!(
                (question.kind, &question.detail[..]),
                (Kind::Ask, "Has a question for you")
            );
        }
    }

    #[test]
    fn commands_are_shown_without_their_values() {
        for (command, shown) in [
            ("cargo test --all", "cargo test"),
            ("cd /a && TOKEN=x npm run build", "a command"),
            ("cd /a && curl -H 'Key: x' http://a", "curl"),
            ("\"C:/Tools/a.exe\" SECRET", "a.exe"),
            ("", "a command"),
        ] {
            assert_eq!(program(command), shown);
        }
    }

    #[test]
    fn other_tools_have_names() {
        assert_eq!(describe("mcp__some_mail__send", None), "Using some mail");
        assert_eq!(describe("Odd", None), "Using Odd");
        let patch = Value::parse(r#"{"command":"*** Begin Patch\n*** Update File: src/a.rs\n"}"#);
        assert_eq!(describe("apply_patch", patch.as_ref()), "Editing a.rs");
    }

    #[test]
    fn strange_messages_are_refused() {
        for text in ["", "claude\tdone", "x\tdone\t0\t1\ts\tp\td", "claude\tx\t0\t1\ts\tp\td"] {
            assert_eq!(Report::read(text), None);
        }
        assert_eq!(Report::understand(Agent::Codex, "{}", None, 0), None);
    }
}
