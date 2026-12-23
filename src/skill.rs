//! `TOOL skill`: a command-line tool that explains itself to agents.
//!
//! The page is Markdown compiled into the program, so it always describes the
//! version that is installed. It has the shape of an agent skill: one page of
//! steps, and longer topics opened only at the step that needs them.
//!
//! ```
//! use mcp_cli::skill::{SkillPage, SkillRequest};
//!
//! // In a tool: include_str!("skill/SKILL.md"), env!("CARGO_PKG_VERSION").
//! let page = SkillPage::new("notes", "1.4.0", "---\ndescription: Use when taking notes.\n---\n# Notes\n\nRun `notes add`.\n")
//!     .with_topic("search", "# Search the notes\n\nRun `notes find WORD`.\n");
//!
//! let shown = page.show(&SkillRequest::default()).unwrap();
//! assert!(shown.to_string().starts_with("notes 1.4.0\n\n# Notes"));
//! assert!(shown.to_string().ends_with("  notes skill search    Search the notes\n"));
//!
//! let topic = page.show(&SkillRequest::topic("search")).unwrap();
//! assert!(topic.to_string().contains("notes find WORD"));
//! ```
//!
//! With the `clap` feature, [`SkillRequest`] is a `clap::Args`, so the command
//! is `Skill(SkillRequest)`, and [`SkillPage::unknown_commands`] lets a test
//! fail when the page names a command or an option the program doesn't have.

use std::fmt;
use std::io::Write;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{ErrorCategory, JsonError, McpCliError, Tool, ToolAnnotations, write_json_result_ref};

/// What was asked for: the page, one topic, or the list of topics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[cfg_attr(feature = "clap", derive(clap::Args))]
#[serde(default, deny_unknown_fields)]
pub struct SkillRequest {
    /// Topic to read. Leave it out for the main page.
    #[cfg_attr(feature = "clap", arg(conflicts_with = "list"))]
    pub topic: Option<String>,
    /// List the topics, one per line.
    #[cfg_attr(feature = "clap", arg(long))]
    pub list: bool,
}

impl SkillRequest {
    /// Ask for one topic.
    #[must_use]
    pub fn topic(name: impl Into<String>) -> Self {
        Self {
            topic: Some(name.into()),
            list: false,
        }
    }

    /// Ask for the list of topics.
    #[must_use]
    pub fn list() -> Self {
        Self {
            topic: None,
            list: true,
        }
    }
}

/// A topic's name and what it covers, in one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillTopic {
    pub name: String,
    pub about: String,
}

/// What `TOOL skill` prints. Its `Display` is the text for a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkillText {
    pub tool: String,
    pub version: String,
    /// The topic shown, or none for the main page and the list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The Markdown; empty when only the list was asked for.
    pub text: String,
    /// The topics there are to open. Left empty when a topic is shown.
    pub topics: Vec<SkillTopic>,
}

impl fmt::Display for SkillText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{} {}", self.tool, self.version)?;
        if !self.text.is_empty() {
            write!(f, "\n{}\n", self.text)?;
        }
        if !self.topics.is_empty() {
            writeln!(f, "\nMore:\n")?;
            let width = self.topics.iter().map(|t| t.name.chars().count()).max();
            for topic in &self.topics {
                let (tool, name, about) = (&self.tool, &topic.name, &topic.about);
                writeln!(
                    f,
                    "  {tool} skill {name:<0$}    {about}",
                    width.unwrap_or(0)
                )?;
            }
        }
        Ok(())
    }
}

/// A tool's own instructions: one page, and the topics it points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPage {
    tool: String,
    version: String,
    about: String,
    text: String,
    topics: Vec<(SkillTopic, String)>,
}

impl SkillPage {
    /// A page from Markdown. YAML front matter is left out of what is printed;
    /// its one-line `description` becomes the MCP tool's description.
    #[must_use]
    pub fn new(tool: impl Into<String>, version: impl Into<String>, markdown: &str) -> Self {
        let tool = tool.into();
        let (description, text) = split_front_matter(markdown);
        Self {
            about: description.unwrap_or_else(|| format!("How to use {tool}.")),
            text: text.to_owned(),
            version: version.into(),
            tool,
            topics: Vec::new(),
        }
    }

    /// Add a topic. Its line in the list is the front matter's `description`,
    /// or else its first heading.
    ///
    /// # Panics
    ///
    /// When the name is empty, has a space in it, starts with a dash or is
    /// already taken: nobody could ask for that topic.
    #[must_use]
    pub fn with_topic(mut self, name: impl Into<String>, markdown: &str) -> Self {
        let name = name.into();
        assert!(
            !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace),
            "a skill topic's name is one word, not {name:?}"
        );
        assert!(
            self.topics.iter().all(|(topic, _)| topic.name != name),
            "there are two skill topics named {name:?}"
        );
        let (description, text) = split_front_matter(markdown);
        let heading = || text.lines().find_map(|line| line.strip_prefix("# "));
        let about = description.unwrap_or_else(|| heading().unwrap_or(&name).trim().to_owned());
        self.topics
            .push((SkillTopic { name, about }, text.to_owned()));
        self
    }

    /// The topics, in the order they were added.
    #[must_use]
    pub fn topics(&self) -> Vec<SkillTopic> {
        self.topics.iter().map(|(topic, _)| topic.clone()).collect()
    }

    /// The text asked for. An unknown topic is an error that names the real ones.
    pub fn show(&self, request: &SkillRequest) -> Result<SkillText, JsonError> {
        let mut shown = SkillText {
            tool: self.tool.clone(),
            version: self.version.clone(),
            topic: None,
            text: String::new(),
            topics: Vec::new(),
        };
        if let Some(name) = request.topic.as_deref() {
            let found = self.topics.iter().find(|(topic, _)| topic.name == name);
            let (topic, text) = found.ok_or_else(|| self.unknown_topic(name))?;
            shown.topic = Some(topic.name.clone());
            shown.text.clone_from(text);
        } else {
            shown.topics = self.topics();
            if !request.list {
                shown.text.clone_from(&self.text);
            }
        }
        Ok(shown)
    }

    /// Run the `skill` command: write the text, or with `json` its envelope.
    /// Returns whether the topic was found, for the exit status; when it wasn't
    /// and `json` is off, nothing is written and the error is returned.
    pub fn write<W: Write>(
        &self,
        mut writer: W,
        request: &SkillRequest,
        json: bool,
    ) -> Result<bool, SkillWriteError> {
        let shown = self.show(request);
        if json {
            write_json_result_ref(&mut writer, &shown).map_err(SkillWriteError::Output)?;
            return Ok(shown.is_ok());
        }
        let shown = shown.map_err(SkillWriteError::Topic)?;
        write!(writer, "{shown}").map_err(|error| SkillWriteError::Output(error.into()))?;
        Ok(true)
    }

    /// The same page as an MCP tool named `TOOL_skill`, for the tool's router.
    #[must_use]
    pub fn tool<Ctx>(&self) -> Tool<Ctx> {
        let page = self.clone();
        let name = format!("{}_skill", self.tool.replace(['-', ' '], "_"));
        let about = format!(
            "How to use {}, from the installed version. {}",
            self.tool, self.about
        );
        Tool::new_typed(name, about, move |_: &Ctx, request: SkillRequest| {
            page.show(&request)
        })
        .with_annotations(ToolAnnotations::read_only())
    }

    fn unknown_topic(&self, name: &str) -> JsonError {
        let names: Vec<_> = self.topics.iter().map(|(topic, _)| &topic.name).collect();
        let known = if names.is_empty() {
            format!("{} has no topics, only its page", self.tool)
        } else {
            let list: Vec<&str> = names.iter().map(|name| name.as_str()).collect();
            format!("the topics are {}", list.join(", "))
        };
        JsonError::new(
            ErrorCategory::TargetNotFound,
            "unknown_skill_topic",
            format!("no topic named {name:?}: {known}"),
        )
        .with_details(json!({ "topics": names }))
    }
}

/// Why [`SkillPage::write`] stopped.
#[derive(Debug, thiserror::Error)]
pub enum SkillWriteError {
    #[error("{}", .0.message)]
    Topic(JsonError),
    #[error(transparent)]
    Output(McpCliError),
}

#[cfg(feature = "clap")]
impl SkillPage {
    /// The commands the page and its topics name that `command` doesn't have.
    ///
    /// It reads every inline code span and every line of a code block that
    /// starts with the tool's name, follows the subcommands, and checks that
    /// each `--option` exists there. It ignores what comes after `--`, `|`,
    /// `;`, `&&`, `<` or `#`, and values. Have a test assert that the answer
    /// is empty, so renaming a command fails until its page is right:
    ///
    /// ```
    /// use clap::{CommandFactory, Parser};
    /// use mcp_cli::skill::SkillPage;
    ///
    /// #[derive(Parser)]
    /// #[command(name = "notes")]
    /// enum Cli { Add { #[arg(long)] pinned: bool } }
    ///
    /// let page = SkillPage::new("notes", "1", "`notes add --pinned x`, `notes ad`, `notes add --pin`");
    /// assert_eq!(page.unknown_commands(Cli::command()), ["notes ad", "notes add --pin"]);
    /// ```
    #[must_use]
    pub fn unknown_commands(&self, mut command: clap::Command) -> Vec<String> {
        command.build();
        let texts = std::iter::once(&self.text).chain(self.topics.iter().map(|(_, text)| text));
        let mut unknown = Vec::new();
        for line in texts.flat_map(|text| code_lines(text)) {
            for part in line.split(['|', ';']).flat_map(|part| part.split("&&")) {
                let mut words = part.split_whitespace();
                if words.next() != Some(self.tool.as_str()) {
                    continue;
                }
                let part = part.trim();
                if !is_known(&command, words) && !unknown.iter().any(|seen| seen == part) {
                    unknown.push(part.to_owned());
                }
            }
        }
        unknown
    }
}

/// Follow `words` down `command`; false at the first one that isn't there.
#[cfg(feature = "clap")]
fn is_known<'a>(command: &clap::Command, words: impl Iterator<Item = &'a str>) -> bool {
    let mut at = command;
    let mut skip_value = false;
    for word in words {
        // Usage brackets: `[--limit N]`, `[--daily | --weekly]`.
        let word = word.trim_matches(['[', ']', '(', ')', ',', '…']);
        if word == "--" || word.starts_with(['#', '<', '>']) {
            break;
        }
        if std::mem::take(&mut skip_value) && !word.starts_with("--") {
            continue;
        }
        if let Some(option) = word.strip_prefix("--") {
            let (name, value) = option
                .split_once('=')
                .map_or((option, None), |(n, v)| (n, Some(v)));
            let Some(arg) = at.get_arguments().find(|arg| {
                arg.get_long() == Some(name)
                    || arg.get_all_aliases().is_some_and(|all| all.contains(&name))
            }) else {
                return false;
            };
            skip_value = value.is_none() && arg.get_action().takes_values();
        } else if word.starts_with('-') || word.is_empty() {
            // Short options are left alone: `-n 80` and `-n80` both occur.
        } else if let Some(next) = at.find_subcommand(word) {
            at = next;
        } else if at.has_subcommands() && at.get_positionals().next().is_none() {
            // `list|show` and `list/show` name several commands at once; so
            // does a capitalised placeholder, or `…`, stand for any of them.
            let names: Vec<_> = word.split('/').collect();
            let placeholder = word.chars().all(|c| !c.is_lowercase());
            return placeholder
                || (names.len() > 1 && names.iter().all(|n| at.find_subcommand(n).is_some()));
        }
    }
    true
}

/// Each line of a fenced block, and each inline code span outside one.
#[cfg(feature = "clap")]
fn code_lines(markdown: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            found.push(line.trim_start().trim_start_matches("$ "));
        } else {
            found.extend(line.split('`').skip(1).step_by(2));
        }
    }
    found
}

/// The front matter's one-line `description`, and the Markdown after it.
fn split_front_matter(markdown: &str) -> (Option<String>, &str) {
    let text = markdown.trim();
    let Some((front, body)) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
    else {
        return (None, text);
    };
    let description = front
        .lines()
        .find_map(|line| line.strip_prefix("description:"))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .filter(|value| !value.is_empty());
    (description, body.trim())
}
