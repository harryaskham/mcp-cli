//! `TOOL skill` through the CLI text, the JSON envelope and MCP.

use mcp_cli::skill::{SkillPage, SkillRequest, SkillWriteError};
use mcp_cli::{McpServer, StdioServerConfig, StructuredError, ToolRouter};
use serde_json::{Value, json};

const PAGE: &str = "---\nname: note-pad\ndescription: \"Use when taking notes.\"\n---\n\n# Note pad\n\nAdd one with `note-pad add`.\n";
const SEARCH: &str = "# Search the notes\n\n`note-pad find WORD`\n";
const STUCK: &str = "---\ndescription: When a note won't save\n---\n# Stuck\n\nRead the log.\n";

fn page() -> SkillPage {
    SkillPage::new("note-pad", "1.4.0", PAGE)
        .with_topic("search", SEARCH)
        .with_topic("when-stuck", STUCK)
}

fn text(request: &SkillRequest) -> String {
    let mut out = Vec::new();
    assert!(page().write(&mut out, request, false).unwrap());
    String::from_utf8(out).unwrap()
}

#[test]
fn the_page_starts_with_the_version_and_ends_with_the_topics() {
    assert_eq!(
        text(&SkillRequest::default()),
        "note-pad 1.4.0\n\n# Note pad\n\nAdd one with `note-pad add`.\n\nMore:\n\n  \
         note-pad skill search        Search the notes\n  \
         note-pad skill when-stuck    When a note won't save\n"
    );
}

#[test]
fn a_topic_and_the_list_print_only_themselves() {
    assert_eq!(
        text(&SkillRequest::topic("when-stuck")),
        "note-pad 1.4.0\n\n# Stuck\n\nRead the log.\n"
    );
    let list = text(&SkillRequest::list());
    assert!(!list.contains("# Note pad"), "{list}");
    assert!(list.contains("note-pad skill search "), "{list}");
}

#[test]
fn a_page_without_front_matter_or_topics_is_printed_whole() {
    let page = SkillPage::new("tiny", "0.1.0", "Run `tiny`.\n");
    let shown = page.show(&SkillRequest::default()).unwrap();
    assert_eq!(shown.to_string(), "tiny 0.1.0\n\nRun `tiny`.\n");
    let error = page.show(&SkillRequest::topic("x")).unwrap_err();
    assert!(error.message.contains("only its page"), "{}", error.message);
}

#[test]
fn an_unknown_topic_names_the_real_ones() {
    let mut out = Vec::new();
    let request = SkillRequest::topic("serach");
    let error = page().write(&mut out, &request, false).unwrap_err();
    assert!(matches!(&error, SkillWriteError::Topic(e) if e.code() == "unknown_skill_topic"));
    assert_eq!(
        error.to_string(),
        "no topic named \"serach\": the topics are search, when-stuck"
    );
    assert_eq!(out, b"");

    assert!(!page().write(&mut out, &request, true).unwrap());
    let envelope: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(envelope["status"], "error");
    assert_eq!(
        envelope["error"]["details"]["topics"],
        json!(["search", "when-stuck"])
    );
}

#[test]
fn json_carries_the_version_the_text_and_the_topics() {
    let mut out = Vec::new();
    page()
        .write(&mut out, &SkillRequest::default(), true)
        .unwrap();
    let data = serde_json::from_slice::<Value>(&out).unwrap()["data"].clone();
    assert_eq!(data["version"], "1.4.0");
    assert_eq!(data["topics"][1]["about"], "When a note won't save");
    assert!(data["text"].as_str().unwrap().starts_with("# Note pad"));
    assert!(data.get("topic").is_none());
}

#[test]
fn mcp_serves_the_same_page_read_only() {
    let mut router = ToolRouter::new();
    router.add_tool(page().tool::<()>());
    let config = StdioServerConfig {
        server_name: "note-pad".to_owned(),
        server_version: "1.4.0".to_owned(),
    };
    let server = McpServer::new(config, router);
    let tool = &server.tool_metadata()[0];
    assert_eq!(tool.name, "note_pad_skill");
    assert!(tool.description.ends_with("Use when taking notes."));
    let hints = tool.annotations.as_ref().unwrap();
    assert_eq!(hints.read_only_hint, Some(true));

    let call = |arguments: Value| {
        let mut router = ToolRouter::new();
        router.add_tool(page().tool::<()>());
        serde_json::to_value(router.call_tool(&(), "note_pad_skill", arguments)).unwrap()
    };
    assert_eq!(call(json!({}))["data"]["topics"][0]["name"], "search");
    assert_eq!(call(json!({"topic": "search"}))["data"]["topic"], "search");
    assert_eq!(call(json!({"topic": "nope"}))["status"], "error");
    assert_eq!(call(json!({"topc": "search"}))["status"], "error");
}

#[test]
#[should_panic(expected = "two skill topics named")]
fn two_topics_cannot_share_a_name() {
    let _ = page().with_topic("search", SEARCH);
}

#[test]
#[should_panic(expected = "one word")]
fn a_topic_name_is_one_word() {
    let _ = page().with_topic("when stuck", STUCK);
}

#[cfg(feature = "clap")]
mod with_clap {
    use super::*;
    use clap::{CommandFactory, Parser, Subcommand};

    #[derive(Debug, Parser)]
    #[command(name = "note-pad")]
    struct Cli {
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Debug, Subcommand)]
    enum Command {
        Add {
            text: Option<String>,
            #[arg(long, alias = "in")]
            folder: Option<String>,
        },
        #[command(subcommand)]
        Folder(Folder),
        /// How to use this tool.
        Skill(SkillRequest),
    }

    #[derive(Debug, Subcommand)]
    enum Folder {
        List,
        Show { name: String },
    }

    fn unknown(markdown: &str) -> Vec<String> {
        SkillPage::new("note-pad", "1", markdown).unknown_commands(Cli::command())
    }

    #[test]
    fn skill_is_a_clap_command() {
        let parse = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Command::Skill(request) => request,
            other => panic!("{other:?}"),
        };
        assert_eq!(parse(&["note-pad", "skill"]), SkillRequest::default());
        assert_eq!(
            parse(&["note-pad", "skill", "--list"]),
            SkillRequest::list()
        );
        assert_eq!(
            parse(&["note-pad", "skill", "search"]),
            SkillRequest::topic("search")
        );
        assert!(Cli::try_parse_from(["note-pad", "skill", "search", "--list"]).is_err());
    }

    #[test]
    fn real_commands_pass_as_people_write_them() {
        let markdown = "`note-pad --json add \"buy milk\"` and `note-pad folder list/show`\n\
            ```sh\ncat x | note-pad add --in Home   # a comment about note-pad\n\
            $ note-pad folder show Home && note-pad folder list\n\
            note-pad add --folder=Home [--json] < x.md\nnote-pad folder … \n```\n\
            `other --flag`, `note-pad`, and `note-pads nothing`";
        assert_eq!(unknown(markdown), Vec::<String>::new());
    }

    #[test]
    fn commands_and_options_that_are_not_there_are_found_once() {
        let markdown = "`note-pad remove x`, again `note-pad remove x`\n\
            ```sh\nnote-pad add --colour red x\nnote-pad folder list; note-pad folder rename a b\n```";
        assert_eq!(
            unknown(markdown),
            [
                "note-pad remove x",
                "note-pad add --colour red x",
                "note-pad folder rename a b"
            ]
        );
    }

    #[test]
    fn topics_are_checked_too() {
        let page = page().with_topic("extra", "`note-pad folder drop`");
        assert_eq!(
            page.unknown_commands(Cli::command()),
            ["note-pad find WORD", "note-pad folder drop"]
        );
    }
}
