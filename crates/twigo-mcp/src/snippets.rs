//! What connects each agent to a client: the command that adds Twigo's
//! server to the agent's configuration, or the JSON its file takes, each
//! starting `<binary> mcp --client <id>` with the binary's absolute path, as
//! the agent runs it from any directory.

use serde_json::{Value, json};
use twigo_ipc::{McpSnippet, SnippetPlace};

use crate::client::{CLIENT_FLAG, MODE};

/// The server's name in every agent's configuration.
const NAME: &str = "twigo";

/// Where the Claude desktop app reads its servers on macOS and on Linux, the
/// places the MCP documentation names; MCP is not on Windows yet.
const CLAUDE_DESKTOP_FILE: &str = if cfg!(target_os = "macos") {
    "~/Library/Application Support/Claude/claude_desktop_config.json"
} else {
    "~/.config/Claude/claude_desktop_config.json"
};

/// The snippets of the client `client` for the binary at `binary`, an
/// absolute path.
pub fn snippets(binary: &str, client: &str) -> Vec<McpSnippet> {
    let launch = [binary, MODE, CLIENT_FLAG, client];
    let command = |words: &[&str]| -> String {
        let words = words.iter().chain(&launch).copied();
        shlex::try_join(words).expect("a path and a client's id hold no NUL")
    };
    let args = &launch[1..];
    vec![
        terminal(
            "Claude Code",
            command(&[
                "claude",
                "mcp",
                "add",
                "--scope",
                "user",
                "--transport",
                "stdio",
                NAME,
                "--",
            ]),
        ),
        file(
            "Claude Desktop",
            CLAUDE_DESKTOP_FILE,
            json!({ "mcpServers": { NAME: { "command": binary, "args": args } } }),
        ),
        file(
            "Cursor",
            "~/.cursor/mcp.json",
            json!({ "mcpServers": { NAME: { "type": "stdio", "command": binary, "args": args } } }),
        ),
        file(
            "VS Code with Copilot, and the Copilot CLI",
            "~/.copilot/mcp-config.json",
            json!({ "mcpServers": { NAME: {
                "type": "stdio", "command": binary, "args": args, "tools": ["*"]
            } } }),
        ),
        terminal("Codex", command(&["codex", "mcp", "add", NAME, "--"])),
        terminal(
            "Gemini CLI",
            command(&["gemini", "mcp", "add", "-s", "user", NAME]),
        ),
        file(
            "Zed",
            "~/.config/zed/settings.json",
            json!({ "context_servers": { NAME: { "command": binary, "args": args, "env": {} } } }),
        ),
    ]
}

fn terminal(agent: &str, text: String) -> McpSnippet {
    McpSnippet {
        agent: agent.to_owned(),
        place: SnippetPlace::Terminal,
        text,
    }
}

fn file(agent: &str, path: &str, json: Value) -> McpSnippet {
    McpSnippet {
        agent: agent.to_owned(),
        place: SnippetPlace::File {
            path: path.to_owned(),
        },
        text: serde_json::to_string_pretty(&json).expect("JSON of strings serializes"),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;
    use crate::client_argument;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn claude_desktop() -> &'static str {
        if cfg!(target_os = "macos") {
            "~/Library/Application Support/Claude/claude_desktop_config.json"
        } else {
            "~/.config/Claude/claude_desktop_config.json"
        }
    }

    fn launched(binary: &str, words: &[String]) {
        assert_eq!(words[0], binary);
        assert_eq!(words[1], MODE);
        let rest: Vec<OsString> = words[2..].iter().map(OsString::from).collect();
        assert_eq!(client_argument(&rest).unwrap().as_str(), ID);
    }

    #[test]
    fn each_snippet_reads_as_its_format_and_launches_the_binary_for_the_client() {
        for binary in [
            "/Applications/Twigo.app/Contents/MacOS/twigo",
            "/Users/a person/Apps/Twigo's.app/Contents/MacOS/twigo",
        ] {
            let snippets = snippets(binary, ID);
            let agents: Vec<&str> = snippets.iter().map(|s| s.agent.as_str()).collect();
            assert_eq!(
                agents,
                [
                    "Claude Code",
                    "Claude Desktop",
                    "Cursor",
                    "VS Code with Copilot, and the Copilot CLI",
                    "Codex",
                    "Gemini CLI",
                    "Zed"
                ]
            );
            for snippet in snippets {
                match snippet.place {
                    SnippetPlace::Terminal => {
                        let words = shlex::split(&snippet.text).unwrap();
                        let before: &[&str] = match snippet.agent.as_str() {
                            "Claude Code" => &[
                                "claude",
                                "mcp",
                                "add",
                                "--scope",
                                "user",
                                "--transport",
                                "stdio",
                                "twigo",
                                "--",
                            ],
                            "Codex" => &["codex", "mcp", "add", "twigo", "--"],
                            "Gemini CLI" => &["gemini", "mcp", "add", "-s", "user", "twigo"],
                            other => panic!("{other} is no command"),
                        };
                        assert_eq!(words[..before.len()], *before, "{}", snippet.agent);
                        launched(binary, &words[before.len()..]);
                    }
                    SnippetPlace::File { path } => {
                        let json: Value = serde_json::from_str(&snippet.text).unwrap();
                        let (servers, kind, tools) = match path.as_str() {
                            file if file == claude_desktop() => ("mcpServers", None, None),
                            "~/.cursor/mcp.json" => ("mcpServers", Some("stdio"), None),
                            "~/.copilot/mcp-config.json" => {
                                ("mcpServers", Some("stdio"), Some(json!(["*"])))
                            }
                            "~/.config/zed/settings.json" => ("context_servers", None, None),
                            other => panic!("{other} is no agent's file"),
                        };
                        let server = &json[servers]["twigo"];
                        assert_eq!(server["type"].as_str(), kind, "{path}");
                        assert_eq!(server.get("tools").cloned(), tools, "{path}");
                        let mut words = vec![server["command"].as_str().unwrap().to_owned()];
                        for arg in server["args"].as_array().unwrap() {
                            words.push(arg.as_str().unwrap().to_owned());
                        }
                        launched(binary, &words);
                    }
                }
            }
        }
    }
}
