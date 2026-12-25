use std::path::{Path, PathBuf};
use std::{env, fs};

use crate::json::Value;
use crate::store;

const REPORT: &str = "--report";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Agent {
    Claude,
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    Absent,
    Off,
    On,
    Trouble,
}

impl Agent {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn short_name(self) -> &'static str {
        self.name().split(' ').next().unwrap_or_default()
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.key() == key)
    }

    fn events(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[
                "UserPromptSubmit",
                "PreToolUse",
                "PostToolUse",
                "PostToolUseFailure",
                "PermissionRequest",
                "Stop",
                "StopFailure",
                "Interrupt",
                "SessionEnd",
            ],
            Self::Codex => &[
                "UserPromptSubmit",
                "PreToolUse",
                "PostToolUse",
                "PermissionRequest",
                "Stop",
                "Interrupt",
                "SessionEnd",
            ],
        }
    }

    fn file(self) -> Option<PathBuf> {
        let (variable, folder, name) = match self {
            Self::Claude => ("CLAUDE_CONFIG_DIR", ".claude", "settings.json"),
            Self::Codex => ("CODEX_HOME", ".codex", "hooks.json"),
        };
        let own = env::var_os(variable).filter(|path| !path.is_empty()).map(PathBuf::from);
        let folder = own.or_else(|| Some(PathBuf::from(env::var_os("USERPROFILE")?).join(folder)));
        folder.filter(|folder| folder.is_dir()).map(|folder| folder.join(name))
    }

    fn ending(self) -> String {
        format!(" {REPORT} {} | Out-Null", self.key())
    }

    fn handler(self, event: &str, program: &str) -> Value {
        let field = |name: &str, value| (crate::json::quote(name), value);
        let mut fields = vec![field("type", Value::string("command"))];
        match self {
            Self::Claude => {
                fields.push(field("command", Value::string(program)));
                let args = [REPORT, self.key()].map(Value::string);
                fields.push(field("args", Value::List(args.into())));
            }
            Self::Codex => {
                let program = program.replace('\'', "''");
                let command = format!("& '{program}'{}", self.ending());
                fields.push(field("command", Value::string(&command)));
            }
        }
        if !matches!(event, "Stop" | "StopFailure" | "SessionEnd" | "Interrupt") {
            fields.push(field("async", Value::Plain("true".into())));
        }
        Value::Map(fields)
    }

    fn is_own(self, handler: &Value) -> bool {
        match self {
            Self::Claude => {
                let args = [REPORT, self.key()].map(Value::string);
                handler.get("args") == Some(&Value::List(args.into()))
            }
            Self::Codex => {
                handler.text("command").is_some_and(|command| command.ends_with(&self.ending()))
            }
        }
    }

    fn change(self, text: &str, program: Option<&str>) -> Option<Value> {
        let text = if text.trim().is_empty() { "{}" } else { text };
        let Value::Map(mut root) = Value::parse(text)? else { return None };
        let name = crate::json::quote("hooks");
        let at = root.iter().position(|(key, _)| *key == name).unwrap_or(root.len());
        if at == root.len() {
            root.push((name, Value::Map(Vec::new())));
        }
        let Value::Map(events) = &mut root[at].1 else { return None };
        events.retain_mut(|(_, groups)| {
            let Value::List(groups) = groups else { return true };
            let before = groups.len();
            groups.retain_mut(|group| {
                let Value::Map(fields) = group else { return true };
                let handlers = fields.iter_mut().find_map(|(key, value)| match value {
                    Value::List(handlers) if key == "\"hooks\"" => Some(handlers),
                    _ => None,
                });
                let Some(handlers) = handlers else { return true };
                let count = handlers.len();
                handlers.retain(|handler| !self.is_own(handler));
                handlers.len() == count || !handlers.is_empty()
            });
            groups.len() == before || !groups.is_empty()
        });
        for event in program.iter().flat_map(|_| self.events()) {
            let handler = self.handler(event, program?);
            let group = Value::Map(vec![("\"hooks\"".into(), Value::List(vec![handler]))]);
            let key = crate::json::quote(event);
            match events.iter_mut().find(|(known, _)| *known == key) {
                Some((_, Value::List(groups))) => groups.push(group),
                Some(_) => return None,
                None => events.push((key, Value::List(vec![group]))),
            }
        }
        if events.is_empty() {
            root.remove(at);
        }
        Some(Value::Map(root))
    }

    fn has_all(self, text: &str, program: &str) -> bool {
        let root = Value::parse(text);
        let hooks = root.as_ref().and_then(|root| root.get("hooks"));
        self.events().iter().all(|event| {
            let wanted = self.handler(event, program);
            let Some(Value::List(groups)) = hooks.and_then(|hooks| hooks.get(event)) else {
                return false;
            };
            groups.iter().any(|group| {
                matches!(group.get("hooks"), Some(Value::List(own)) if own.contains(&wanted))
            })
        })
    }

    pub fn link(self) -> Link {
        let (Some(file), Some(program)) = (self.file(), program()) else { return Link::Absent };
        match fs::read_to_string(file) {
            Ok(text) if self.has_all(&text, &program) => Link::On,
            _ => Link::Off,
        }
    }

    pub fn connect(self, on: bool) -> Link {
        let (Some(file), Some(program)) = (self.file(), program()) else { return Link::Absent };
        match self.rewrite(&file, on.then_some(program.as_str())) {
            Some(()) => self.link(),
            None => Link::Trouble,
        }
    }

    fn rewrite(self, file: &Path, program: Option<&str>) -> Option<()> {
        let text = match fs::read_to_string(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            read => read.ok()?,
        };
        let changed = self.change(&text, program)?;
        if Value::parse(&text).as_ref() == Some(&changed) || (text.is_empty() && program.is_none())
        {
            return Some(());
        }
        let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        store::replace(&file, &(changed.write() + "\n")).ok()
    }
}

pub fn disconnect_all() {
    for agent in Agent::ALL {
        if let Some(file) = agent.file() {
            let _ = agent.rewrite(&file, None);
        }
    }
}

fn program() -> Option<String> {
    Some(env::current_exe().ok()?.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = "C:\\Program Files\\O'Neil\\inlet.exe";
    const FOREIGN: &str = r#"{
  "model": "x",
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "node check.js"
          }
        ]
      }
    ]
  },
  "limit": 1.50
}"#;

    #[test]
    fn connecting_and_disconnecting_leaves_the_rest_alone() {
        for agent in Agent::ALL {
            let on = agent.change(FOREIGN, Some(PROGRAM)).unwrap().write();
            assert!(agent.has_all(&on, PROGRAM) && !agent.has_all(&on, "C:\\other.exe"));
            assert!(on.contains("node check.js") && on.contains("\"limit\": 1.50"));
            assert_eq!(agent.change(&on, Some(PROGRAM)).unwrap().write(), on);
            assert_eq!(agent.change(&on, None).unwrap().write(), FOREIGN);
            let moved = agent.change(&on, Some("C:\\new.exe")).unwrap().write();
            assert!(!moved.contains("O'Neil") && !moved.contains("O''Neil"));
        }
    }

    #[test]
    fn a_missing_file_is_started_and_emptied() {
        for agent in Agent::ALL {
            let on = agent.change("", Some(PROGRAM)).unwrap().write();
            assert!(agent.has_all(&on, PROGRAM));
            assert_eq!(agent.change(&on, None).unwrap().write(), "{}");
        }
    }

    #[test]
    fn files_that_cannot_be_understood_are_left_alone() {
        for text in ["{", "[]", "{\"hooks\": 1}", "{\"hooks\": {\"Stop\": 1}}", "// note\n{}"] {
            assert_eq!(Agent::Claude.change(text, Some(PROGRAM)), None, "{text}");
        }
    }

    #[test]
    fn a_group_shared_with_another_hook_keeps_it() {
        let own = Agent::Claude.handler("Stop", PROGRAM).write();
        let text = format!(r#"{{"hooks":{{"Stop":[{{"hooks":[{own},{{"command":"a"}}]}}]}}}}"#);
        let left = Agent::Claude.change(&text, None).unwrap().write();
        assert!(left.contains("\"a\"") && !left.contains(REPORT));
    }

    #[test]
    fn files_on_disk_are_replaced() {
        let folder = env::temp_dir().join(format!("inlet-hooks-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.json");
        let agent = Agent::Claude;
        assert_eq!(agent.rewrite(&file, None), Some(()));
        assert!(!file.exists());
        agent.rewrite(&file, Some(PROGRAM)).unwrap();
        assert!(agent.has_all(&fs::read_to_string(&file).unwrap(), PROGRAM));
        fs::write(&file, "damaged").unwrap();
        assert_eq!(agent.rewrite(&file, Some(PROGRAM)), None);
        assert_eq!(fs::read_to_string(&file).unwrap(), "damaged");
        fs::remove_dir_all(folder).unwrap();
    }
}
