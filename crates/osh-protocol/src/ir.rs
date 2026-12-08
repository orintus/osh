//! 执行中间表示（Execution Intermediate Representation，Execution IR）。
//!
//! IR 位于“解析”和“执行”之间，用来描述已经完成语法解析、但尚未交给
//! Engine/Runtime 执行的程序。POSIX 文本经过 Lexer、AST 和 lowering 后
//! 转换为 IR；结构化请求也会直接构造成同一套 IR 结构。
//!
//! ```text
//! POSIX 文本 → Lexer → AST → Lowering → IR → Engine/Runtime
//! 结构化请求 ───────────────────────────→ IR → Engine/Runtime
//! ```
//!
//! Engine 只读取 IR，不需要知道原始输入来自 POSIX 文本还是结构化请求。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ProcessOperation;

/// 一次待执行程序。
///
/// 当前版本只包含一个管道；后续控制流会增加顺序、条件和循环等程序结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    pub pipeline: Pipeline,
    #[serde(default)]
    pub connector: Connector,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connector {
    #[default]
    Always,
    And,
    Or,
}

impl Program {
    #[must_use]
    pub fn command(command: CommandInvocation) -> Self {
        Self {
            statements: vec![Statement {
                pipeline: Pipeline {
                    stages: vec![CommandStage {
                        command: StageCommand::External(command),
                        redirects: StageRedirects::default(),
                    }],
                },
                connector: Connector::Always,
                background: false,
            }],
        }
    }

    #[must_use]
    pub fn builtin(operation: SessionOperation) -> Self {
        Self {
            statements: vec![Statement {
                pipeline: Pipeline {
                    stages: vec![CommandStage {
                        command: StageCommand::Builtin(operation),
                        redirects: StageRedirects::default(),
                    }],
                },
                connector: Connector::Always,
                background: false,
            }],
        }
    }

    #[must_use]
    pub fn primitive(invocation: PrimitiveInvocation) -> Self {
        Self {
            statements: vec![Statement {
                pipeline: Pipeline {
                    stages: vec![CommandStage {
                        command: StageCommand::Primitive(invocation),
                        redirects: StageRedirects::default(),
                    }],
                },
                connector: Connector::Always,
                background: false,
            }],
        }
    }

    #[must_use]
    pub fn pipeline(stages: Vec<CommandStage>) -> Self {
        Self {
            statements: vec![Statement {
                pipeline: Pipeline { stages },
                connector: Connector::Always,
                background: false,
            }],
        }
    }

    #[must_use]
    pub fn statements(statements: Vec<Statement>) -> Self {
        Self { statements }
    }
}

/// 由若干命令阶段组成的管道。
///
/// 例如 `printf hello | wc -c` 会包含两个 `CommandStage`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pipeline {
    pub stages: Vec<CommandStage>,
}

/// 管道中的一个命令阶段，以及该阶段自己的重定向。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandStage {
    pub command: StageCommand,
    pub redirects: StageRedirects,
}

/// 管道阶段中可执行的外部程序或 Osh builtin。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StageCommand {
    External(CommandInvocation),
    Builtin(SessionOperation),
    Primitive(PrimitiveInvocation),
}

/// 直接操作 Session 的强类型 builtin。
///
/// POSIX 文本和结构化请求都会生成同一类型，因此它们共享相同的 Session 语义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SessionOperation {
    Pwd,
    Cd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    Export {
        key: String,
        value: String,
    },
    Unset {
        key: String,
    },
    #[serde(rename = "tx.begin")]
    TxBegin,
    #[serde(rename = "tx.commit")]
    TxCommit,
    #[serde(rename = "tx.preview")]
    TxPreview {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    #[serde(rename = "tx.rollback")]
    TxRollback,
}

/// 结构化请求可直接选择 Session builtin 或 typed primitive。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StructuredOperation {
    Session(SessionOperation),
    Primitive(PrimitiveInvocation),
    Process(ProcessOperation),
}

/// 不经过 Shell 字符串解析的原生操作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PrimitiveInvocation {
    FsRead {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_line: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_line: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_lines: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    CodeSearch {
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        glob: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_lines: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_results: Option<usize>,
    },
    FsPatch {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_sha256: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        edits: Vec<PatchEdit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unified_diff: Option<String>,
    },
    FsWrite {
        path: PathBuf,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_sha256: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        create_only: bool,
    },
    FsDelete {
        path: PathBuf,
    },
    FsMkdir {
        path: PathBuf,
    },
    FsMove {
        source: PathBuf,
        destination: PathBuf,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    FsCopy {
        source: PathBuf,
        destination: PathBuf,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    FsStat {
        path: PathBuf,
    },
    FsList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recursive: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_hidden: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_entries: Option<usize>,
    },
    OutputRead {
        artifact_id: String,
        #[serde(default)]
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    OutputTail {
        artifact_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchEdit {
    pub old_text: String,
    pub new_text: String,
}

/// 单个命令阶段的 stdin、stdout 和 stderr 重定向。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRedirects {
    /// stdin 来源文件，例如 `cat < input.txt`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin_data: Option<String>,
    /// stdout 目标文件，例如 `echo hello > output.txt`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<FileRedirect>,
    /// stderr 目标文件，例如 `cmd 2> errors.txt`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<FileRedirect>,
    /// `2>&1`: send stderr to the same destination as stdout.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stderr_to_stdout: bool,
}

/// 输出文件重定向及其写入模式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRedirect {
    /// 可以相对于 Session cwd 的文件路径。
    pub path: PathBuf,
    /// `true` 表示追加（`>>`），`false` 表示截断覆盖（`>`）。
    pub append: bool,
}

/// 一个已经解析成可执行文件和参数数组的命令。
///
/// Runtime 直接使用 executable 和 argv 启动进程，不会把它们重新拼成
/// Shell 字符串，也不会交给 `sh` 或 `bash` 解析。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInvocation {
    pub executable: String,
    pub arguments: Vec<String>,
}

impl CommandInvocation {
    #[must_use]
    pub fn new(executable: impl Into<String>, arguments: Vec<String>) -> Self {
        Self {
            executable: executable.into(),
            arguments,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Program, SessionOperation};

    #[test]
    fn statement_background_defaults_to_false_for_older_json() {
        let program: Program = serde_json::from_value(serde_json::json!({
            "statements": [{
                "pipeline": {
                    "stages": [{
                        "command": {
                            "type": "builtin",
                            "op": "pwd"
                        },
                        "redirects": {}
                    }]
                }
            }]
        }))
        .expect("older IR JSON");

        assert_eq!(program, Program::builtin(SessionOperation::Pwd));
    }

    #[test]
    fn foreground_background_field_is_omitted_from_json() {
        let value =
            serde_json::to_value(Program::builtin(SessionOperation::Pwd)).expect("serialize IR");

        assert!(value["statements"][0].get("background").is_none());
    }
}
