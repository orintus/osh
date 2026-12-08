use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::Value;

#[test]
fn executes_a_simple_command_directly() {
    let output = osh(["-c", "printf hello"]);

    assert!(output.status.success());
    assert_eq!(output.stdout, b"hello");
    assert!(!output.stdout.contains(&b'\x1b'));
    assert!(!output.stderr.contains(&b'\x1b'));
}

#[test]
fn implicit_path_adds_user_tool_directories() {
    let home = TempDirectory::new("path-home");
    fs::create_dir_all(home.path().join(".local/bin")).expect("local bin");
    fs::create_dir_all(home.path().join(".cargo/bin")).expect("cargo bin");

    let output = Command::new(env!("CARGO_BIN_EXE_osh"))
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .args(["--json", "-c", "printenv PATH"])
        .output()
        .expect("run with minimal PATH");

    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("PATH result");
    let path = result["stdout"]["text"].as_str().expect("PATH text");
    assert!(path.starts_with("/usr/bin:/bin"));
    assert!(path.contains(home.path().join(".local/bin").to_str().expect("local bin")));
    assert!(path.contains(home.path().join(".cargo/bin").to_str().expect("cargo bin")));
}

#[test]
fn executes_a_script_with_job_control() {
    let directory = TempDirectory::new("script-job-control");
    let script = directory.path().join("tasks.osh");
    fs::write(
        &script,
        "# script comment\nprintf 'first\\n'\nsleep 0.2 &\njobs\nwait\nprintf 'last\\n'\n",
    )
    .expect("write script");

    let output = osh_in(directory.path(), [script.to_str().expect("script path")]);

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("first"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("[%1]"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("last"));
    assert!(!output.stdout.contains(&b'\x1b'));
}

#[test]
fn disowned_script_job_survives_shell_exit() {
    let directory = TempDirectory::new("disowned-job");
    let marker = directory.path().join("detached.done");
    let worker = directory.path().join("worker");
    write_executable(
        &worker,
        &format!(
            "#!/bin/sh\nsleep 0.5\nprintf done > '{}'\n",
            marker.display()
        ),
    );
    let script = directory.path().join("detach.osh");
    fs::write(&script, "./worker &\ndisown %1\n").expect("write detach script");

    let output = osh_in(directory.path(), [script.to_str().expect("script path")]);

    assert!(output.status.success());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "disowned job did not continue");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn script_jobs_accept_stop_and_continue_signals() {
    let directory = TempDirectory::new("script-signals");
    let script = directory.path().join("signals.osh");
    fs::write(
        &script,
        "sleep 1 &\nsleep 0.1\nkill -STOP %1\njobs\nkill -CONT %1\njobs\nwait\n",
    )
    .expect("write signal script");

    let output = osh_in(directory.path(), [script.to_str().expect("script path")]);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Stopped"), "{stdout}");
    assert!(stdout.contains("Running"), "{stdout}");
}

#[test]
fn reports_detailed_build_and_doctor_information() {
    let version = osh(["--version"]);
    assert!(version.status.success());
    let version = String::from_utf8(version.stdout).expect("version output");
    assert!(version.contains(env!("CARGO_PKG_VERSION")));
    assert!(version.contains("target:"));
    assert!(version.contains("profile:"));

    let doctor = osh(["doctor", "--no-config", "--json"]);
    let report: Value = serde_json::from_slice(&doctor.stdout).expect("doctor JSON");
    assert!(report["build"]["version"].as_str().is_some());
    assert_eq!(report["config"]["ok"], true);
    assert_eq!(report["config"]["startup_files"], "disabled");
    assert_eq!(report["policy"]["ok"], true);
    assert_eq!(report["path"]["ok"], true);
    assert_eq!(report["temp"]["ok"], true);
    assert!(report["pty"]["ok"].is_boolean());
    assert_eq!(report["dependencies"].as_array().map(Vec::len), Some(3));
}

#[test]
fn doctor_fails_closed_when_required_dependencies_are_missing() {
    let home = TempDirectory::new("doctor-no-deps");
    let output = Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(["doctor", "--json"])
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "")
        .output()
        .expect("run degraded doctor");

    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).expect("doctor failure JSON");
    assert_eq!(report["ok"], false);
    assert_eq!(report["path"]["ok"], true);
    let dependencies = report["dependencies"].as_array().expect("dependencies");
    let cargo = dependencies
        .iter()
        .find(|dependency| dependency["name"] == "cargo")
        .expect("cargo dependency");
    assert_eq!(cargo["ok"], false);
    assert_eq!(report["failure"]["code"], "doctor_failed");
    assert!(
        report["failure"]["hint"]
            .as_str()
            .expect("doctor hint")
            .contains("osh doctor")
    );
}

#[test]
fn repl_accepts_commands_and_exits() {
    let (success, output) = run_in_pty(&[], Some("printf repl-ok\rexit\r"));

    assert!(success, "{output}");
    assert!(
        !output.contains("Osh 0.3.0-alpha.1 (early alpha)"),
        "{output}"
    );
    assert!(!output.contains("profile: local"), "{output}");
    assert!(!output.contains("known limitations:"), "{output}");
    assert!(output.contains("repl-ok"), "{output}");
}

#[test]
fn repl_emits_semantic_prompt_and_command_markers() {
    let (success, output) = run_in_pty(&[], Some("true\rexit\r"));

    assert!(success, "{output}");
    assert!(output.contains("\x1b]133;A\x07"), "{output}");
    assert!(output.contains("\x1b]133;B\x07"), "{output}");
    assert!(output.contains("\x1b]133;C\x07"), "{output}");
    assert!(output.contains("\x1b]133;D;0\x07"), "{output}");
    assert!(output.contains("\x1b]2;"), "{output}");
}

#[test]
fn repl_repaints_empty_prompt_after_sigwinch() {
    let (success, output) = run_in_pty_with_sigwinch(&[], "exit\r");

    assert!(success, "{output}");
    assert!(
        output.matches("REPAINT-PROMPT").count() >= 2,
        "expected the initial prompt and a SIGWINCH repaint: {output:?}"
    );
}

#[test]
fn repl_loads_oshrc_exports_aliases_abbreviations_and_source() {
    let directory = TempDirectory::new("oshrc");
    let sourced = directory.path().join("extra.osh");
    fs::write(&sourced, "export SOURCED_VALUE=yes\n").expect("write sourced config");
    let runtime_source = directory.path().join("runtime.osh");
    fs::write(&runtime_source, "export RUNTIME_VALUE=loaded\n").expect("write runtime source");
    let config = directory.path().join("config.osh");
    fs::write(
        &config,
        format!(
            "export OSH_TEST_VALUE=configured\nexport PATH=\"/tmp/osh-config-bin:$PATH\"\nalias greet='printf alias-ok'\nabbr hi='printf abbr-ok'\nprompt 'CFG {{cwd}} ❯ '\nsource \"{}\"\n",
            sourced.display()
        ),
    )
    .expect("write oshrc");
    let (success, output) = run_in_pty(
        &["--config", config.to_str().expect("config path")],
        Some(&format!(
            "printenv OSH_TEST_VALUE\rprintenv PATH\rgreet\rhi\rsource \"{}\"\rprintenv SOURCED_VALUE\rprintenv RUNTIME_VALUE\rexit\r",
            runtime_source.display()
        )),
    );

    assert!(success, "{output}");
    assert!(output.contains("configured"), "{output}");
    assert!(output.contains("/tmp/osh-config-bin"), "{output}");
    assert!(output.contains("alias-ok"), "{output}");
    assert!(output.contains("abbr-ok"), "{output}");
    assert!(output.contains("yes"), "{output}");
    assert!(output.contains("loaded"), "{output}");
    assert!(output.contains("CFG "), "{output}");
}

#[test]
fn repl_runs_and_waits_for_a_background_job() {
    let (success, output) = run_in_pty(&[], Some("printf background &\rwait\rexit\r"));

    assert!(success, "{output}");
    assert!(output.contains("[%1] started"), "{output}");
    assert!(output.contains("background"), "{output}");
}

#[test]
fn repl_reports_running_background_jobs() {
    let (success, output) = run_in_pty(&[], Some("sleep 1 &\rjobs\rexit\r"));

    assert!(success, "{output}");
    assert!(output.contains("[%1] started"), "{output}");
    assert!(output.contains("[%1] Running"), "{output}");
    assert!(output.contains("sleep 1"), "{output}");
}

#[test]
fn repl_kills_a_background_job_by_handle() {
    let (_, output) = run_in_pty(&[], Some("sleep 10 &\rkill %1\rwait\rexit\r"));

    assert!(output.contains("[%1] sent SIGTERM"), "{output}");
    assert!(output.contains("143"), "{output}");
}

#[test]
fn repl_sends_configurable_job_signals() {
    let (success, output) = run_in_pty(
        &[],
        Some(
            "sleep 30 &\rkill -STOP %1\rjobs\rkill -CONT %1\rjobs\rkill -INT %1\rwait\rtrue\rexit\r",
        ),
    );

    assert!(success, "{output}");
    assert!(output.contains("[%1] sent SIGSTOP"), "{output}");
    assert!(output.contains("[%1] Stopped"), "{output}");
    assert!(output.contains("[%1] sent SIGCONT"), "{output}");
    assert!(output.contains("[%1] Running"), "{output}");
    assert!(output.contains("[%1] sent SIGINT"), "{output}");
}

#[test]
fn repl_suspends_resumes_and_foregrounds_a_job() {
    let (_, output) = run_in_pty(
        &[],
        Some("sleep 30\r\x1a\rjobs\rbg\rjobs\rfg\r\x03\rexit\r"),
    );

    assert!(output.contains("[%1] Stopped"), "{output}");
    assert!(output.contains("[%1] Stopped  sleep 30"), "{output}");
    assert!(output.contains("[%1] continued"), "{output}");
    assert!(output.contains("[%1] Running"), "{output}");
}

#[test]
fn repl_suspends_a_terminal_pipeline_as_one_job() {
    let (_, output) = run_in_pty(&[], Some("sleep 30 | cat\r\x1a\rjobs\rfg\r\x03\rexit\r"));

    assert!(output.contains("[%1] Stopped"), "{output}");
    assert!(output.contains("sleep 30 | cat"), "{output}");
}

#[test]
fn background_terminal_read_stops_and_can_be_foregrounded() {
    let directory = TempDirectory::new("background-reader");
    let reader = directory.path().join("reader");
    write_executable(
        &reader,
        "#!/bin/sh\nIFS= read -r line || exit 1\nprintf 'read:%s\\n' \"$line\"\n",
    );
    let input = format!("{} &\rjobs\rfg %1\rhello\r\rexit\r", reader.display());
    let (success, output) = run_in_pty(&[], Some(&input));

    assert!(success, "{output}");
    assert!(output.contains("[%1] Stopped"), "{output}");
    assert!(output.contains("read:hello"), "{output}");
}

#[test]
fn repl_renders_structured_results_human_readably() {
    let (success, output) = run_in_pty(&[], Some("pwd\rexit\r"));

    assert!(success, "{output}");
    assert!(output.contains('✓'), "{output}");
    assert!(output.contains("exit 0"), "{output}");
    assert!(output.contains("\x1b[2mdata\x1b[0m"), "{output}");
    assert!(output.contains("\"cwd\""), "{output}");
    assert!(output.contains('❯'), "{output}");
    assert!(output.contains('\x1b'), "{output}");
}

#[test]
fn repl_renders_ls_in_terminal_columns() {
    let directory = TempDirectory::new("repl-ls");
    fs::create_dir(directory.path().join("folder")).expect("create colored directory");
    fs::write(directory.path().join("one.txt"), "").expect("create first file");
    fs::write(directory.path().join("two.txt"), "").expect("create second file");
    let cwd = directory
        .path()
        .to_str()
        .expect("UTF-8 temporary directory");
    let (success, output) = run_in_pty(&["--cwd", cwd], Some("ls\rexit\r"));

    assert!(success, "{output}");
    assert!(
        output
            .lines()
            .any(|line| line.contains("one.txt") && line.contains("two.txt")),
        "{output}"
    );
}

#[test]
fn repl_tab_completes_nested_directory_paths() {
    let directory = TempDirectory::new("repl-path-completion");
    let target = directory.path().join("Orintus.ai/osh");
    fs::create_dir_all(&target).expect("create completion path");
    let root = directory.path().to_str().expect("root path");
    let (success, output) = run_in_pty(&["--cwd", root], Some("cd Orintus.ai/os\t\rpwd\rexit\r"));

    assert!(success, "{output}");
    assert!(output.contains("Orintus.ai/osh"), "{output}");
}

#[test]
fn repl_shows_history_suffix_as_inline_hint() {
    let (_, output) = run_in_pty_with_history(&[], Some("cd Or\rexit\r"), "cd Orintus.ai/osh\n");

    assert!(output.contains("intus.ai/osh"), "{output}");
}

#[test]
fn repl_tab_accepts_history_hint_before_completion() {
    let (success, output) =
        run_in_pty_with_history(&[], Some("printf hist\t\rexit\r"), "printf history-tab\n");

    assert!(success, "{output}");
    assert!(output.contains("history-tab"), "{output}");
}

#[test]
fn piped_ls_remains_ansi_free_and_line_oriented() {
    let directory = TempDirectory::new("piped-ls");
    fs::create_dir(directory.path().join("folder")).expect("create directory");
    fs::write(directory.path().join("one.txt"), "").expect("create first file");
    fs::write(directory.path().join("two.txt"), "").expect("create second file");
    let output = osh_in(directory.path(), ["-c", "ls"]);

    assert!(output.status.success());
    assert_eq!(output.stdout, b"folder\none.txt\ntwo.txt\n");
    assert!(!output.stdout.contains(&b'\x1b'));
}

#[test]
fn terminal_profile_runs_an_external_command() {
    let (success, output) = run_in_pty(&["-c", "printf terminal-ok"], None);

    assert!(success, "{output}");
    assert!(output.contains("terminal-ok"), "{output}");
}

#[test]
fn terminal_profile_streams_external_pipelines() {
    let (success, output) = run_in_pty(&["-c", "printf terminal-pipe | tr a-z A-Z"], None);

    assert!(success, "{output}");
    assert!(output.contains("TERMINAL-PIPE"), "{output}");
}

#[test]
fn background_syntax_fails_until_job_control_is_available() {
    let output = osh(["--json", "-c", "printf background &"]);

    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["failure"]["code"], "background_not_available");
    assert!(
        result["hint"]
            .as_str()
            .expect("background hint")
            .contains("foreground")
    );
}

#[test]
fn emits_a_versioned_structured_result() {
    let output = osh(["--json", "-c", "printf hello"]);

    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["protocol_version"], 2);
    assert_eq!(result["ok"], true);
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["stdout"]["text"], "hello");
    assert!(!output.stdout.contains(&b'\x1b'));
    assert!(!output.stderr.contains(&b'\x1b'));
}

#[test]
fn cli_failures_have_stable_json_codes_and_hints() {
    let application_failure = osh(["--json", "--managed", "-c", "printf hello"]);
    assert_eq!(application_failure.status.code(), Some(2));
    let application_error: Value =
        serde_json::from_slice(&application_failure.stdout).expect("application error JSON");
    assert_eq!(
        application_error["error"]["code"],
        "managed_workspace_required"
    );
    assert!(
        application_error["error"]["hint"]
            .as_str()
            .expect("application hint")
            .contains("--workspace-root")
    );

    let parse_failure = osh(["--json", "--managed", "--workspace-root"]);
    assert_eq!(parse_failure.status.code(), Some(2));
    let parse_error: Value =
        serde_json::from_slice(&parse_failure.stdout).expect("parse error JSON");
    assert_eq!(parse_error["error"]["code"], "invalid_cli_arguments");
    assert!(
        parse_error["error"]["hint"]
            .as_str()
            .expect("parse hint")
            .contains("osh --help")
    );

    let human_failure = osh(["--managed", "-c", "printf hello"]);
    assert_eq!(human_failure.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&human_failure.stderr);
    assert!(
        stderr.contains("osh: managed_workspace_required:"),
        "{stderr}"
    );
    assert!(stderr.contains("hint:"), "{stderr}");
}

#[test]
fn preserves_the_child_exit_code() {
    let output = osh(["-c", "false"]);

    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn runs_a_pipeline_and_returns_the_last_stage_output() {
    let output = osh(["--json", "-c", "printf hello | wc -c"]);

    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["ok"], true);
    assert_eq!(
        result["stdout"]["text"].as_str().expect("stdout").trim(),
        "5"
    );
}

#[test]
fn pipeline_exit_code_comes_from_the_last_stage() {
    let output = osh(["--json", "-c", "false | true"]);

    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["ok"], true);
    assert_eq!(result["exit_code"], 0);
}

#[test]
fn unsupported_operators_return_a_structured_parse_error() {
    let output = osh(["--json", "-c", "printf hello ( printf world"]);

    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["ok"], false);
    assert_eq!(result["failure"]["code"], "parse_error");
    assert!(
        result["failure"]["message"]
            .as_str()
            .expect("message")
            .contains("unsupported shell operator")
    );
}

#[test]
fn control_flow_short_circuits_and_sequence_runs_in_order() {
    let output = osh([
        "--json",
        "-c",
        "false && printf no; true || printf no || printf no; printf yes",
    ]);

    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["stdout"]["text"], "yes");
}

#[test]
fn control_flow_preserves_session_mutations() {
    let directory = TempDirectory::new("control-flow-cd");
    let subdirectory = directory.path().join("sub");
    fs::create_dir(&subdirectory).expect("create subdirectory");
    let canonical_subdirectory = fs::canonicalize(&subdirectory).expect("canonical subdirectory");
    let output = osh_in(directory.path(), ["-c", "cd sub && /bin/pwd"]);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout)
            .expect("UTF-8 output")
            .trim(),
        canonical_subdirectory.to_string_lossy()
    );
}

#[test]
fn expands_environment_values_defaults_and_unset() {
    let directory = TempDirectory::new("expansion-env");
    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start expansion server");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        stdin
            .write_all(&v2_input(&[
                (
                    "export",
                    serde_json::json!({"mode": "posix", "source": "export NAME='hello world'"}),
                ),
                (
                    "expanded",
                    serde_json::json!({
                        "mode": "posix",
                        "source": "printf '<%s>\\n' \"$NAME\" ${MISSING:-fallback}"
                    }),
                ),
                (
                    "unset",
                    serde_json::json!({"mode": "posix", "source": "unset NAME"}),
                ),
                (
                    "empty",
                    serde_json::json!({"mode": "posix", "source": "printf '<%s>\\n' \"$NAME\""}),
                ),
            ]))
            .expect("write expansion requests");
    }
    let output = child.wait_with_output().expect("wait for expansion server");
    assert!(output.status.success());
    let values = v2_responses(&output.stdout);
    assert_eq!(
        v2_response_by_id(&values, "expanded")["result"]["stdout"]["text"],
        "<hello world>\n<fallback>\n"
    );
    assert_eq!(
        v2_response_by_id(&values, "empty")["result"]["stdout"]["text"],
        "<>\n"
    );
}

#[test]
fn expands_unquoted_tilde_to_home() {
    let output = osh(["-c", "printf '<%s>\\n' ~ ~/src"]);
    let home = std::env::var("HOME").expect("HOME");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).expect("UTF-8 output"),
        format!("<{home}>\n<{home}/src>\n")
    );
}

#[test]
fn expands_unquoted_globs_and_preserves_no_match_patterns() {
    let directory = TempDirectory::new("expansion-glob");
    fs::write(directory.path().join("b.txt"), "").expect("write b");
    fs::write(directory.path().join("a.txt"), "").expect("write a");
    let output = osh_in(
        directory.path(),
        ["-c", "printf '<%s>\\n' *.txt missing-*.txt"],
    );

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).expect("UTF-8 output"),
        "<a.txt>\n<b.txt>\n<missing-*.txt>\n"
    );
}

#[test]
fn expands_command_substitution_and_status() {
    let output = osh(["-c", "printf '<%s>\\n' \"$(printf hello)\""]);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).expect("UTF-8 output"),
        "<hello>\n"
    );
}

#[test]
fn executes_if_for_and_while_structures() {
    let conditional = osh(["-c", "if true; then printf yes; else printf no; fi"]);
    assert_eq!(conditional.stdout, b"yes");

    let looping = osh(["-c", "for item in a b; do printf '<%s>' \"$item\"; done"]);
    assert_eq!(looping.stdout, b"<a><b>");

    let while_false = osh(["-c", "while false; do printf no; done"]);
    assert!(while_false.status.success());
    assert!(while_false.stdout.is_empty());
}

#[test]
fn builtins_in_unsupported_contexts_fail_explicitly() {
    for source in ["cd /tmp | cat", "pwd > output.txt"] {
        let output = osh(["--json", "-c", source]);

        assert_eq!(output.status.code(), Some(2), "{source}");
        let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
        assert_eq!(result["failure"]["code"], "unsupported_command_context");
    }
}

#[test]
fn redirects_stdin_and_stdout_relative_to_the_session_cwd() {
    let directory = TempDirectory::new("redirect");
    fs::write(directory.path().join("input.txt"), "hello\n").expect("write input");
    let output = osh_in(directory.path(), ["-c", "cat < input.txt > output.txt"]);

    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(
        fs::read_to_string(directory.path().join("output.txt")).expect("read output"),
        "hello\n"
    );
}

#[test]
fn appends_stdout_and_redirects_stderr_to_files() {
    let directory = TempDirectory::new("append-stderr");
    fs::write(directory.path().join("output.txt"), "old").expect("write output");
    let append = osh_in(directory.path(), ["-c", "printf new >> output.txt"]);

    assert!(append.status.success());
    assert_eq!(
        fs::read_to_string(directory.path().join("output.txt")).expect("read output"),
        "oldnew"
    );

    let stderr = osh_in(
        directory.path(),
        ["--json", "-c", "ls definitely-missing 2> errors.txt"],
    );
    assert!(!stderr.status.success());
    let result: Value = serde_json::from_slice(&stderr.stdout).expect("structured result");
    assert_eq!(result["stderr"]["text"], "");
    assert!(
        fs::read_to_string(directory.path().join("errors.txt"))
            .expect("read stderr redirect")
            .contains("No such file or directory")
    );

    fs::write(directory.path().join("errors.txt"), "old\n").expect("seed stderr redirect");
    let append_stderr = osh_in(
        directory.path(),
        ["--json", "-c", "ls definitely-missing 2>> errors.txt"],
    );
    assert!(!append_stderr.status.success());
    let appended =
        fs::read_to_string(directory.path().join("errors.txt")).expect("read appended stderr");
    assert!(appended.starts_with("old\n"));
    assert!(appended.contains("No such file or directory"));
}

#[test]
fn stderr_to_stdout_merges_streams_and_flows_into_pipelines() {
    let direct = osh(["--json", "-c", "ls definitely-missing 2>&1"]);
    let direct_result: Value =
        serde_json::from_slice(&direct.stdout).expect("direct merged result");
    assert_eq!(direct_result["stderr"]["text"], "");
    assert!(
        direct_result["stdout"]["text"]
            .as_str()
            .expect("merged stdout")
            .contains("No such file or directory")
    );

    let piped = osh(["--json", "-c", "ls definitely-missing 2>&1 | wc -l"]);
    let piped_result: Value = serde_json::from_slice(&piped.stdout).expect("piped merged result");
    assert!(piped.status.success());
    assert_eq!(
        piped_result["stdout"]["text"]
            .as_str()
            .expect("line count")
            .trim(),
        "1"
    );
}

#[test]
fn stderr_to_stdout_uses_the_same_output_file() {
    let directory = TempDirectory::new("merged-file");
    let output = osh_in(
        directory.path(),
        ["-c", "ls definitely-missing > combined.txt 2>&1"],
    );

    assert!(!output.status.success());
    assert!(
        fs::read_to_string(directory.path().join("combined.txt"))
            .expect("read combined output")
            .contains("No such file or directory")
    );
}

#[test]
fn heredoc_feeds_literal_input_and_can_start_a_pipeline() {
    let direct = osh(["-c", "cat <<EOF\nhello | world\nEOF\n"]);
    assert!(direct.status.success());
    assert_eq!(direct.stdout, b"hello | world\n");

    let piped = osh(["--json", "-c", "cat <<EOF\none\ntwo\nEOF\n| wc -l"]);
    assert!(piped.status.success());
    let result: Value = serde_json::from_slice(&piped.stdout).expect("heredoc result");
    assert_eq!(
        result["stdout"]["text"]
            .as_str()
            .expect("heredoc line count")
            .trim(),
        "2"
    );
}

#[test]
fn terminated_commands_report_timeout() {
    let output = osh(["--json", "--timeout-ms", "20", "-c", "sleep 1"]);

    assert_eq!(output.status.code(), Some(124));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["ok"], false);
    assert_eq!(result["failure"]["code"], "timeout");
}

#[test]
fn pipeline_timeout_returns_a_structured_error() {
    let output = osh(["--json", "--timeout-ms", "20", "-c", "sleep 1 | cat"]);

    assert_eq!(output.status.code(), Some(124));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["failure"]["code"], "timeout");
}

#[test]
fn redirection_failure_is_reported_without_hanging_the_pipeline() {
    let directory = TempDirectory::new("redirect-failure");
    let output = osh_in(
        directory.path(),
        [
            "--json",
            "--timeout-ms",
            "2000",
            "-c",
            "printf hello | cat > missing/output.txt",
        ],
    );

    assert_eq!(output.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["failure"]["code"], "redirection_error");
}

#[test]
fn stdio_server_keeps_running_after_command_and_request_errors() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start osh serve");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        let mut lines = v2_message_lines(&[
            (
                "one",
                serde_json::json!({"mode": "posix", "source": "printf first"}),
            ),
            (
                "two",
                serde_json::json!({"mode": "posix", "source": "false"}),
            ),
            (
                "three",
                serde_json::json!({"mode": "posix", "source": "printf third"}),
            ),
        ]);
        lines.insert(3, "not-json".to_owned());
        stdin
            .write_all(format!("{}\n", lines.join("\n")).as_bytes())
            .expect("write requests");
    }
    let output = child.wait_with_output().expect("wait for server");

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let values = v2_responses(&output.stdout);
    assert_eq!(values.len(), 4);

    let first = values
        .iter()
        .find(|value| value["id"] == "one")
        .expect("first response");
    assert_eq!(first["id"], "one");
    assert_eq!(first["result"]["stdout"]["text"], "first");

    let second = values
        .iter()
        .find(|value| value["id"] == "two")
        .expect("second response");
    assert_eq!(second["result"]["exit_code"], 1);

    let malformed = values
        .iter()
        .find(|value| value["type"] == "error" && value.get("id").is_none())
        .expect("malformed response");
    assert_eq!(malformed["error"]["code"], "invalid_request");

    let third = values
        .iter()
        .find(|value| value["id"] == "three")
        .expect("third response");
    assert_eq!(third["id"], "three");
    assert_eq!(third["result"]["stdout"]["text"], "third");
}

#[test]
fn structured_and_posix_builtins_share_one_persistent_session() {
    let directory = TempDirectory::new("session-builtins");
    let subdirectory = directory.path().join("sub");
    fs::create_dir(&subdirectory).expect("create session subdirectory");
    let canonical_subdirectory = fs::canonicalize(&subdirectory).expect("canonical subdirectory");

    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start osh serve");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        stdin
            .write_all(&v2_input(&[
                (
                    "cd",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {"op": "cd", "path": "sub"}
                    }),
                ),
                (
                    "pwd",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {"op": "pwd"}
                    }),
                ),
                (
                    "posix-export",
                    serde_json::json!({"mode": "posix", "source": "export MODE=test"}),
                ),
                (
                    "structured-export",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {"op": "export", "key": "OTHER", "value": "value"}
                    }),
                ),
                (
                    "read-env",
                    serde_json::json!({"mode": "posix", "source": "printenv MODE"}),
                ),
                (
                    "read-cwd",
                    serde_json::json!({"mode": "posix", "source": "/bin/pwd"}),
                ),
            ]))
            .expect("write session requests");
    }
    let output = child.wait_with_output().expect("wait for server");

    assert!(output.status.success());
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let values = v2_responses(&output.stdout);
    assert_eq!(values.len(), 6);

    assert_eq!(
        v2_response_by_id(&values, "cd")["result"]["cwd"],
        canonical_subdirectory.to_string_lossy().as_ref()
    );
    assert_eq!(
        v2_response_by_id(&values, "pwd")["result"]["data"]["cwd"],
        canonical_subdirectory.to_string_lossy().as_ref()
    );
    assert_eq!(
        v2_response_by_id(&values, "posix-export")["result"]["ok"],
        true
    );
    assert_eq!(
        v2_response_by_id(&values, "structured-export")["result"]["data"]["key"],
        "OTHER"
    );
    assert!(
        v2_response_by_id(&values, "structured-export")["result"]["data"]
            .get("value")
            .is_none()
    );
    assert_eq!(
        v2_response_by_id(&values, "read-env")["result"]["stdout"]["text"],
        "test\n"
    );
    assert_eq!(
        v2_response_by_id(&values, "read-cwd")["result"]["stdout"]["text"]
            .as_str()
            .expect("cwd output")
            .trim(),
        canonical_subdirectory.to_string_lossy()
    );
}

#[test]
fn structured_primitives_read_search_and_patch_files() {
    let directory = TempDirectory::new("structured-primitives");
    fs::write(
        directory.path().join("main.rs"),
        "fn main() {\n    let needle = 1;\n}\n",
    )
    .expect("write source file");
    fs::create_dir(directory.path().join(".git")).expect("create git marker");

    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start osh serve");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        stdin
            .write_all(&v2_input(&[
                (
                    "read",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {
                            "op": "fs_read",
                            "path": "main.rs",
                            "start_line": 2,
                            "max_lines": 1
                        }
                    }),
                ),
                (
                    "search",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {
                            "op": "code_search",
                            "pattern": "needle",
                            "path": ".",
                            "glob": "*.rs",
                            "context_lines": 0
                        }
                    }),
                ),
                (
                    "patch",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {
                            "op": "fs_patch",
                            "path": "main.rs",
                            "edits": [{"old_text": "needle", "new_text": "renamed"}]
                        }
                    }),
                ),
                (
                    "reread",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {"op": "fs_read", "path": "main.rs"}
                    }),
                ),
            ]))
            .expect("write primitive requests");
    }
    let output = child.wait_with_output().expect("wait for server");

    assert!(output.status.success());
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let values = v2_responses(&output.stdout);
    assert_eq!(values.len(), 4);

    assert_eq!(
        v2_response_by_id(&values, "read")["result"]["data"]["text"],
        "    let needle = 1;\n"
    );
    assert_eq!(
        v2_response_by_id(&values, "search")["result"]["data"]["matches"][0]["path"],
        "main.rs"
    );
    assert_eq!(
        v2_response_by_id(&values, "patch")["result"]["data"]["changed"],
        true
    );
    assert!(
        v2_response_by_id(&values, "reread")["result"]["data"]["text"]
            .as_str()
            .expect("reread text")
            .contains("renamed")
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("main.rs")).expect("read patched source"),
        "fn main() {\n    let renamed = 1;\n}\n"
    );
}

#[test]
fn transaction_rolls_back_native_patch_automatically() {
    let directory = TempDirectory::new("transaction");
    fs::write(directory.path().join("data.txt"), "before\n").expect("write transaction file");

    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start transaction server");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        stdin
            .write_all(&v2_input(&[
                (
                    "begin",
                    serde_json::json!({"mode": "posix", "source": "tx.begin"}),
                ),
                (
                    "patch",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {
                            "op": "fs_patch",
                            "path": "data.txt",
                            "edits": [{"old_text": "before", "new_text": "after"}]
                        }
                    }),
                ),
                (
                    "preview",
                    serde_json::json!({"mode": "posix", "source": "tx.preview"}),
                ),
                (
                    "rollback",
                    serde_json::json!({"mode": "posix", "source": "tx.rollback"}),
                ),
                (
                    "read",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {"op": "fs_read", "path": "data.txt"}
                    }),
                ),
                (
                    "begin-commit",
                    serde_json::json!({"mode": "posix", "source": "tx.begin"}),
                ),
                (
                    "patch-commit",
                    serde_json::json!({
                        "mode": "structured",
                        "operation": {
                            "op": "fs_patch",
                            "path": "data.txt",
                            "edits": [{"old_text": "before", "new_text": "after"}]
                        }
                    }),
                ),
                (
                    "commit",
                    serde_json::json!({"mode": "posix", "source": "tx.commit"}),
                ),
            ]))
            .expect("write transaction requests");
    }
    let output = child
        .wait_with_output()
        .expect("wait for transaction server");
    assert!(output.status.success());
    let values = v2_responses(&output.stdout);
    assert_eq!(values.len(), 8);

    assert_eq!(
        v2_response_by_id(&values, "begin")["result"]["data"]["transaction"],
        "active"
    );
    assert_eq!(
        v2_response_by_id(&values, "begin")["result"]["stdout"]["text"],
        "transaction active\n"
    );
    assert!(
        v2_response_by_id(&values, "preview")["result"]["stdout"]["text"]
            .as_str()
            .expect("preview output")
            .contains("+after")
    );
    assert_eq!(
        v2_response_by_id(&values, "rollback")["result"]["data"]["transaction"],
        "rolled_back"
    );
    assert_eq!(
        v2_response_by_id(&values, "rollback")["result"]["data"]["files"],
        1
    );
    assert_eq!(
        v2_response_by_id(&values, "read")["result"]["data"]["text"],
        "before\n"
    );
    assert_eq!(
        v2_response_by_id(&values, "commit")["result"]["data"]["transaction"],
        "committed"
    );
    assert_eq!(
        v2_response_by_id(&values, "commit")["result"]["stdout"]["text"],
        "committed 1 file(s)\n"
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("data.txt")).expect("read committed file"),
        "after\n"
    );
}

#[test]
fn mixed_pipelines_feed_primitive_bytes_into_external_commands() {
    let directory = TempDirectory::new("mixed-pipeline");
    fs::write(directory.path().join("input.txt"), "alpha\nbeta\ngamma\n").expect("write input");
    fs::write(
        directory.path().join("code.rs"),
        "let needle = 1;\nlet other = needle;\n",
    )
    .expect("write code");

    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start osh serve");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        stdin
            .write_all(&v2_input(&[
                (
                    "read-head",
                    serde_json::json!({
                        "mode": "pipeline",
                        "stages": [
                            {
                                "type": "primitive",
                                "operation": {"op": "fs_read", "path": "input.txt", "max_lines": 2}
                            },
                            {"type": "external", "executable": "head", "arguments": ["-n", "1"]},
                            {"type": "external", "executable": "tr", "arguments": ["-d", "\n"]}
                        ]
                    }),
                ),
                (
                    "search-count",
                    serde_json::json!({
                        "mode": "pipeline",
                        "stages": [
                            {
                                "type": "primitive",
                                "operation": {
                                    "op": "code_search",
                                    "pattern": "needle",
                                    "path": ".",
                                    "glob": "*.rs"
                                }
                            },
                            {"type": "external", "executable": "wc", "arguments": ["-l"]}
                        ]
                    }),
                ),
                (
                    "reject-patch",
                    serde_json::json!({
                        "mode": "pipeline",
                        "stages": [
                            {
                                "type": "primitive",
                                "operation": {
                                    "op": "fs_patch",
                                    "path": "input.txt",
                                    "edits": [{"old_text": "alpha", "new_text": "changed"}]
                                }
                            },
                            {"type": "external", "executable": "cat"}
                        ]
                    }),
                ),
                (
                    "reject-reverse",
                    serde_json::json!({
                        "mode": "pipeline",
                        "stages": [
                            {
                                "type": "external",
                                "executable": "cat",
                                "arguments": ["input.txt"]
                            },
                            {
                                "type": "primitive",
                                "operation": {"op": "fs_read", "path": "input.txt"}
                            }
                        ]
                    }),
                ),
            ]))
            .expect("write mixed pipeline requests");
    }
    let output = child.wait_with_output().expect("wait for server");

    assert!(output.status.success());
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let values = v2_responses(&output.stdout);
    assert_eq!(values.len(), 4);

    let read_head = v2_response_by_id(&values, "read-head");
    assert_eq!(read_head["result"]["stdout"]["text"], "alpha");
    assert!(read_head["result"].get("data").is_none());
    assert_eq!(
        v2_response_by_id(&values, "search-count")["result"]["stdout"]["text"]
            .as_str()
            .expect("count output")
            .trim(),
        "2"
    );
    assert_eq!(
        v2_response_by_id(&values, "reject-patch")["result"]["failure"]["code"],
        "unsupported_command_context"
    );
    assert_eq!(
        v2_response_by_id(&values, "reject-reverse")["result"]["failure"]["code"],
        "unsupported_command_context"
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("input.txt")).expect("read unchanged input"),
        "alpha\nbeta\ngamma\n"
    );
}

#[test]
fn managed_mode_fails_closed_without_capabilities() {
    let directory = TempDirectory::new("managed-denied");
    let output = Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(["--managed", "--workspace-root"])
        .arg(directory.path())
        .args(["--cwd"])
        .arg(directory.path())
        .args(["--json", "-c", "printf hello"])
        .output()
        .expect("run managed osh");

    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).expect("structured result");
    assert_eq!(result["failure"]["code"], "policy_denied");
}

#[test]
fn managed_primitives_and_redirections_cannot_escape_workspace() {
    let directory = TempDirectory::new("managed-boundary");
    let outside = directory
        .path()
        .parent()
        .expect("temp parent")
        .join(format!("outside-{}.txt", std::process::id()));
    fs::write(&outside, "secret").expect("write outside file");
    fs::create_dir(directory.path().join(".git")).expect("create git marker");

    let mut child = Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(["--managed", "--workspace-root"])
        .arg(directory.path())
        .args(["--allow-read", "--cwd"])
        .arg(directory.path())
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start managed osh serve");
    {
        let mut stdin = child.stdin.take().expect("server stdin");
        let request = v2_input(&[(
            "escape-read",
            serde_json::json!({
                "mode": "structured",
                "operation": {
                    "op": "fs_read",
                    "path": format!("../outside-{}.txt", std::process::id())
                }
            }),
        )]);
        stdin.write_all(&request).expect("write managed request");
    }
    let output = child.wait_with_output().expect("wait for managed server");
    let responses = v2_responses(&output.stdout);
    let response = &responses[0];
    assert_eq!(
        response["result"]["failure"]["code"],
        "path_outside_workspace"
    );

    let redirect = Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(["--managed", "--workspace-root"])
        .arg(directory.path())
        .args(["--allow-exec", "--allow-write", "--json", "--cwd"])
        .arg(directory.path())
        .args(["-c", "printf escaped > ../osh-outside.txt"])
        .output()
        .expect("run managed redirect");
    let redirect_result: Value = serde_json::from_slice(&redirect.stdout).expect("redirect result");
    assert_eq!(redirect_result["failure"]["code"], "path_outside_workspace");
    let _ = fs::remove_file(outside);
}

fn v2_message_lines(requests: &[(&str, Value)]) -> Vec<String> {
    let mut lines = vec![
        serde_json::json!({
            "protocol_version": 2,
            "type": "request",
            "id": "create",
            "method": "session.create",
            "params": {}
        })
        .to_string(),
    ];
    lines.extend(requests.iter().map(|(id, request)| {
        serde_json::json!({
            "protocol_version": 2,
            "type": "request",
            "id": id,
            "method": "execute",
            "params": {
                "session_id": "session-1",
                "request": request
            }
        })
        .to_string()
    }));
    lines
}

fn v2_input(requests: &[(&str, Value)]) -> Vec<u8> {
    format!("{}\n", v2_message_lines(requests).join("\n")).into_bytes()
}

fn v2_responses(output: &[u8]) -> Vec<Value> {
    String::from_utf8(output.to_vec())
        .expect("UTF-8 responses")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("response JSON"))
        .filter(|frame| frame["type"] != "event" && frame["id"] != "create")
        .collect()
}

fn v2_response_by_id<'a>(responses: &'a [Value], id: &str) -> &'a Value {
    responses
        .iter()
        .find(|frame| frame["id"] == id)
        .unwrap_or_else(|| panic!("missing response `{id}`"))
}

fn osh<const N: usize>(arguments: [&str; N]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_osh"))
        .args(arguments)
        .output()
        .expect("run osh")
}

fn osh_in<const N: usize>(cwd: &Path, arguments: [&str; N]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_osh"))
        .arg("--cwd")
        .arg(cwd)
        .args(arguments)
        .output()
        .expect("run osh")
}

fn run_in_pty(arguments: &[&str], input: Option<&str>) -> (bool, String) {
    run_in_pty_with_optional_history(arguments, input, None)
}

fn run_in_pty_with_history(
    arguments: &[&str],
    input: Option<&str>,
    history: &str,
) -> (bool, String) {
    run_in_pty_with_optional_history(arguments, input, Some(history))
}

fn run_in_pty_with_optional_history(
    arguments: &[&str],
    input: Option<&str>,
    history: Option<&str>,
) -> (bool, String) {
    run_in_pty_inner(arguments, input, history, None, false)
}

fn run_in_pty_with_sigwinch(arguments: &[&str], input: &str) -> (bool, String) {
    run_in_pty_inner(
        arguments,
        Some(input),
        None,
        Some("REPAINT-PROMPT \u{276f} "),
        true,
    )
}

fn run_in_pty_inner(
    arguments: &[&str],
    input: Option<&str>,
    history: Option<&str>,
    prompt: Option<&str>,
    send_sigwinch: bool,
) -> (bool, String) {
    let state_directory = TempDirectory::new("pty-state");
    if let Some(history) = history {
        fs::create_dir_all(state_directory.path().join("osh")).expect("history directory");
        fs::write(state_directory.path().join("osh/history"), history).expect("history file");
    }
    let system = native_pty_system();
    let pair = system
        .openpty(PtySize {
            rows: 24,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open test PTY");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_osh"));
    if let Some(prompt) = prompt {
        let config_path = state_directory.path().join("config.osh");
        fs::write(&config_path, format!("prompt '{prompt}'\n")).expect("test config");
        command.arg("--config");
        command.arg(config_path);
    }
    command.args(arguments);
    command.cwd(std::env::current_dir().expect("current directory"));
    command.env("TERM", "xterm-256color");
    command.env("XDG_STATE_HOME", state_directory.path());
    command.env_remove("NO_COLOR");
    command.env_remove("LS_COLORS");
    command.env_remove("LSCOLORS");
    let mut child = pair.slave.spawn_command(command).expect("spawn osh in PTY");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().expect("PTY reader");
    let mut writer = pair.master.take_writer().expect("PTY writer");
    let output_thread = std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = reader.read_to_end(&mut output);
        output
    });
    if let Some(input) = input {
        std::thread::sleep(Duration::from_millis(300));
        if send_sigwinch {
            let pid = child.process_id().expect("PTY child pid");
            nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid.cast_signed()),
                nix::sys::signal::Signal::SIGWINCH,
            )
            .expect("send SIGWINCH");
            std::thread::sleep(Duration::from_millis(300));
        }
        for line in input.as_bytes().split_inclusive(|byte| *byte == b'\r') {
            if let Err(error) = writer.write_all(line) {
                if error.raw_os_error() == Some(5) {
                    break;
                }
                panic!("write PTY input: {error}");
            }
            if let Err(error) = writer.flush() {
                if error.raw_os_error() == Some(5) {
                    break;
                }
                panic!("flush PTY input: {error}");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let status = child.wait().expect("wait for PTY child");
    drop(writer);
    drop(pair.master);
    let output = output_thread.join().expect("join PTY reader");
    (
        status.success(),
        String::from_utf8_lossy(&output).into_owned(),
    )
}

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("osh-{prefix}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).expect("create temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_executable(path: &Path, source: &str) {
    fs::write(path, source).expect("write executable");
    let mut permissions = fs::metadata(path)
        .expect("executable metadata")
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(path, permissions).expect("mark executable");
}
