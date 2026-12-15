// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! Windows 命令行参数规则（PRD §7.3-3）。
//!
//! `CreateProcess` / `CommandLineToArgvW` 的引号与反斜杠规则和 POSIX `argv` 完全不同，
//! macOS 版的 `AppLauncher.parseArguments` **不能照搬**，因此在这里重写并用单测覆盖
//! （带空格路径、带引号、带 `&` / `^`、带中文路径）。

use crate::model::TerminalKind;

/// 按 `CommandLineToArgvW` 规则把命令行串拆成参数数组。
///
/// 规则（Microsoft “Parsing C Command-Line Arguments”）：
/// - 空白（空格/制表）分隔参数；
/// - `"` 切换“引号内”状态，引号内的空白不分隔；
/// - `2n` 个反斜杠 + `"` → `n` 个反斜杠 + 引号起分隔作用；
/// - `2n+1` 个反斜杠 + `"` → `n` 个反斜杠 + 一个字面量 `"`；
/// - 不紧跟 `"` 的反斜杠原样保留；
/// - 引号内的 `""` 产生一个字面量 `"` 并保持在引号内。
pub fn parse_arguments(command_line: &str) -> Vec<String> {
    let chars: Vec<char> = command_line.chars().collect();
    let mut args: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_current = false;
    let mut in_quotes = false;
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' if !in_quotes => {
                if has_current {
                    args.push(std::mem::take(&mut current));
                    has_current = false;
                }
                i += 1;
            }
            '\\' => {
                let mut slashes = 0usize;
                while i < chars.len() && chars[i] == '\\' {
                    slashes += 1;
                    i += 1;
                }
                if i < chars.len() && chars[i] == '"' {
                    for _ in 0..slashes / 2 {
                        current.push('\\');
                    }
                    has_current = true;
                    if slashes % 2 == 1 {
                        current.push('"');
                        i += 1;
                    }
                    // 偶数个反斜杠：引号留给下一轮当分隔符处理
                } else {
                    for _ in 0..slashes {
                        current.push('\\');
                    }
                    has_current = true;
                }
            }
            '"' => {
                if in_quotes && i + 1 < chars.len() && chars[i + 1] == '"' {
                    // 引号内的 "" → 字面量 "
                    current.push('"');
                    has_current = true;
                    i += 2;
                } else {
                    in_quotes = !in_quotes;
                    has_current = true; // `""` 也能产生一个空参数
                    i += 1;
                }
            }
            other => {
                current.push(other);
                has_current = true;
                i += 1;
            }
        }
    }
    if has_current {
        args.push(current);
    }
    args
}

/// 把单个参数按 `CreateProcess` 规则加引号转义（`parse_arguments` 的逆运算）。
pub fn quote_argument(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '"'));
    if !needs_quotes {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 8);
    out.push('"');
    let chars: Vec<char> = arg.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let mut slashes = 0usize;
        while i < chars.len() && chars[i] == '\\' {
            slashes += 1;
            i += 1;
        }
        if i == chars.len() {
            // 结尾的反斜杠要翻倍，否则会转义掉收尾引号
            for _ in 0..slashes * 2 {
                out.push('\\');
            }
        } else if chars[i] == '"' {
            for _ in 0..slashes * 2 + 1 {
                out.push('\\');
            }
            out.push('"');
            i += 1;
        } else {
            for _ in 0..slashes {
                out.push('\\');
            }
            out.push(chars[i]);
            i += 1;
        }
    }
    out.push('"');
    out
}

/// 拼出完整命令行（`argv[0]` + 参数）。
pub fn build_command_line(program: &str, args: &[String]) -> String {
    let mut out = quote_argument(program);
    for a in args {
        out.push(' ');
        out.push_str(&quote_argument(a));
    }
    out
}

/// `cmd.exe` 的元字符转义（`^` 前缀）。传给 `cmd /C` 时需要。
pub fn escape_for_cmd(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        if matches!(c, '&' | '|' | '<' | '>' | '^' | '(' | ')' | '%' | '!' | '"') {
            out.push('^');
        }
        out.push(c);
    }
    out
}

/// 一条待执行的进程命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ProcessCommand {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        ProcessCommand {
            program: program.into(),
            args,
        }
    }

    /// 供 `ShellExecuteEx` 使用的参数串（已转义）。
    pub fn arguments_string(&self) -> String {
        self.args
            .iter()
            .map(|a| quote_argument(a))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// 供 `CreateProcess` 使用的完整命令行。
    pub fn command_line(&self) -> String {
        build_command_line(&self.program, &self.args)
    }
}

/// 脚本项目的启动方式（PRD §5.2.1-6）。
///
/// 脚本须遵守用户和组织的系统执行策略。
pub fn script_command(path: &str, extra_args: &[String]) -> ProcessCommand {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ps1") {
        let mut args = vec![
            "-NoProfile".to_string(),


            "-File".to_string(),
            path.to_string(),
        ];
        args.extend_from_slice(extra_args);
        return ProcessCommand::new("powershell.exe", args);
    }
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        let mut args = vec!["/C".to_string(), path.to_string()];
        args.extend_from_slice(extra_args);
        return ProcessCommand::new("cmd.exe", args);
    }
    if lower.ends_with(".vbs") || lower.ends_with(".js") {
        let mut args = vec![path.to_string()];
        args.extend_from_slice(extra_args);
        return ProcessCommand::new("wscript.exe", args);
    }
    ProcessCommand::new(path, extra_args.to_vec())
}

/// `>` 命令的终端调用（PRD §5.4.4）。
///
/// `available` 用于探测某个可执行文件是否存在，决定 wt → PowerShell → cmd 的降级。
pub fn terminal_command(
    kind: TerminalKind,
    command: &str,
    available: &dyn Fn(&str) -> bool,
) -> ProcessCommand {
    let resolved = match kind {
        TerminalKind::Auto => {
            if available("wt.exe") {
                TerminalKind::WindowsTerminal
            } else if available("powershell.exe") {
                TerminalKind::PowerShell
            } else {
                TerminalKind::Cmd
            }
        }
        other => other,
    };
    match resolved {
        TerminalKind::WindowsTerminal => ProcessCommand::new(
            "wt.exe",
            vec![
                "new-tab".to_string(),
                "--title".to_string(),
                "Rolan".to_string(),
                "--".to_string(),
                "powershell.exe".to_string(),
                "-NoExit".to_string(),
                "-NoProfile".to_string(),


                "-Command".to_string(),
                command.to_string(),
            ],
        ),
        TerminalKind::PowerShell => ProcessCommand::new(
            "powershell.exe",
            vec![
                "-NoExit".to_string(),
                "-NoProfile".to_string(),


                "-Command".to_string(),
                command.to_string(),
            ],
        ),
        TerminalKind::Cmd | TerminalKind::Auto => {
            ProcessCommand::new("cmd.exe", vec!["/K".to_string(), command.to_string()])
        }
    }
}

/// 在指定文件夹打开终端（PRD §5.2.7“在此处打开终端”）。
pub fn terminal_at_command(
    kind: TerminalKind,
    directory: &str,
    available: &dyn Fn(&str) -> bool,
) -> ProcessCommand {
    let resolved = match kind {
        TerminalKind::Auto => {
            if available("wt.exe") {
                TerminalKind::WindowsTerminal
            } else if available("powershell.exe") {
                TerminalKind::PowerShell
            } else {
                TerminalKind::Cmd
            }
        }
        other => other,
    };
    match resolved {
        TerminalKind::WindowsTerminal => ProcessCommand::new(
            "wt.exe",
            vec![
                "new-tab".to_string(),
                "-d".to_string(),
                directory.to_string(),
            ],
        ),
        TerminalKind::PowerShell => ProcessCommand::new(
            "powershell.exe",
            vec![
                "-NoExit".to_string(),
                "-NoProfile".to_string(),
                "-Command".to_string(),
                format!("Set-Location -LiteralPath {}", quote_powershell(directory)),
            ],
        ),
        TerminalKind::Cmd | TerminalKind::Auto => ProcessCommand::new(
            "cmd.exe",
            vec!["/K".to_string(), format!("cd /d {}", quote_argument(directory))],
        ),
    }
}

/// PowerShell 单引号字符串转义。
pub fn quote_powershell(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_arguments() {
        assert_eq!(parse_arguments("a b c"), vec!["a", "b", "c"]);
        assert_eq!(parse_arguments("  a\t b  "), vec!["a", "b"]);
        assert_eq!(parse_arguments(""), Vec::<String>::new());
    }

    #[test]
    fn quoted_path_with_spaces() {
        assert_eq!(
            parse_arguments(r#""C:\Program Files\App\app.exe" --flag"#),
            vec![r"C:\Program Files\App\app.exe", "--flag"]
        );
    }

    #[test]
    fn backslash_rules_from_microsoft_doc() {
        // 2n 反斜杠 + " → n 反斜杠 + 分隔引号
        assert_eq!(parse_arguments(r#"a\\"b c"d"#), vec![r"a\b cd"]);
        // 2n+1 反斜杠 + " → n 反斜杠 + 字面引号
        assert_eq!(parse_arguments(r#"a\\\"b"#), vec![r#"a\"b"#]);
        // 不跟引号的反斜杠原样
        assert_eq!(parse_arguments(r"C:\dir\file"), vec![r"C:\dir\file"]);
        assert_eq!(parse_arguments(r#""a\\" b"#), vec![r"a\", "b"]);
    }

    #[test]
    fn double_quote_inside_quotes_is_literal() {
        assert_eq!(parse_arguments(r#""say ""hi""" done"#), vec![r#"say "hi""#, "done"]);
    }

    #[test]
    fn empty_quoted_argument_is_preserved() {
        assert_eq!(parse_arguments(r#"a "" b"#), vec!["a", "", "b"]);
    }

    #[test]
    fn ampersand_and_caret_are_ordinary_to_createprocess() {
        // CreateProcess 不解释 shell 元字符，它们只是普通字符
        assert_eq!(parse_arguments("a&b c^d"), vec!["a&b", "c^d"]);
        assert_eq!(
            parse_arguments(r#""a & b" "c ^ d""#),
            vec!["a & b", "c ^ d"]
        );
    }

    #[test]
    fn chinese_path_round_trip() {
        let path = r"C:\用户\文档 与 资料\报告.docx";
        let quoted = quote_argument(path);
        assert_eq!(quoted, format!("\"{path}\""));
        assert_eq!(parse_arguments(&quoted), vec![path]);
    }

    #[test]
    fn quote_argument_round_trips_hard_cases() {
        let cases = [
            "simple",
            "with space",
            r"C:\Program Files\x\y.exe",
            r#"has"quote"#,
            r"trailing\\",
            r#"\"leading"#,
            "",
            "tab\there",
            r"C:\路径 带空格\文件.txt",
            r#"a\\"b"#,
        ];
        for c in cases {
            let quoted = quote_argument(c);
            let parsed = parse_arguments(&quoted);
            assert_eq!(parsed, vec![c.to_string()], "quoted={quoted}");
        }
    }

    #[test]
    fn build_command_line_round_trips_multiple_args() {
        let program = r"C:\Program Files\App\app.exe";
        let args = vec![
            "--path".to_string(),
            r"C:\某个 目录\a.txt".to_string(),
            r#"--msg=he said "hi""#.to_string(),
            r"ends\with\slash\".to_string(),
        ];
        let line = build_command_line(program, &args);
        let parsed = parse_arguments(&line);
        assert_eq!(parsed[0], program);
        assert_eq!(&parsed[1..], &args[..]);
    }

    #[test]
    fn cmd_escaping_covers_metacharacters() {
        assert_eq!(escape_for_cmd("a&b"), "a^&b");
        assert_eq!(escape_for_cmd("a|b>c"), "a^|b^>c");
        assert_eq!(escape_for_cmd("100%"), "100^%");
        assert_eq!(escape_for_cmd("plain"), "plain");
    }

    #[test]
    fn ps1_script_respects_system_policy() {
        let cmd = script_command(r"D:\tools\backup.ps1", &[]);
        assert_eq!(cmd.program, "powershell.exe");
        assert!(!cmd.args.contains(&"-ExecutionPolicy".to_string()));
        assert!(!cmd.args.contains(&"Bypass".to_string()));
        assert!(cmd.args.contains(&"-File".to_string()));
        assert!(cmd.args.contains(&r"D:\tools\backup.ps1".to_string()));
    }

    #[test]
    fn bat_and_vbs_scripts_use_right_host() {
        assert_eq!(script_command(r"D:\a.bat", &[]).program, "cmd.exe");
        assert_eq!(script_command(r"D:\a.CMD", &[]).program, "cmd.exe");
        assert_eq!(script_command(r"D:\a.vbs", &[]).program, "wscript.exe");
        assert_eq!(script_command(r"D:\a.exe", &[]).program, r"D:\a.exe");
    }

    #[test]
    fn terminal_priority_is_wt_then_powershell_then_cmd() {
        let all = |_: &str| true;
        let none = |_: &str| false;
        let only_ps = |p: &str| p == "powershell.exe";

        assert_eq!(
            terminal_command(TerminalKind::Auto, "ipconfig /all", &all).program,
            "wt.exe"
        );
        assert_eq!(
            terminal_command(TerminalKind::Auto, "ipconfig /all", &only_ps).program,
            "powershell.exe"
        );
        assert_eq!(
            terminal_command(TerminalKind::Auto, "ipconfig /all", &none).program,
            "cmd.exe"
        );
    }

    #[test]
    fn explicit_terminal_choice_is_respected() {
        let all = |_: &str| true;
        assert_eq!(
            terminal_command(TerminalKind::Cmd, "dir", &all).program,
            "cmd.exe"
        );
        assert_eq!(
            terminal_command(TerminalKind::PowerShell, "dir", &all).program,
            "powershell.exe"
        );
    }

    #[test]
    fn terminal_command_with_pipe_and_chinese_path_survives_quoting() {
        // PRD §5.4 验收：`>` 命令带引号/带中文路径/带管道均能正确执行
        let all = |_: &str| true;
        let command = r#"Get-ChildItem "C:\我的 文档" | Select-Object -First 5"#;
        let cmd = terminal_command(TerminalKind::PowerShell, command, &all);
        let line = cmd.command_line();
        let parsed = parse_arguments(&line);
        assert_eq!(parsed[0], "powershell.exe");
        assert_eq!(parsed.last().unwrap(), command);
    }

    #[test]
    fn open_terminal_here_sets_directory() {
        let all = |_: &str| true;
        let none = |_: &str| false;
        let wt = terminal_at_command(TerminalKind::Auto, r"D:\proj 1", &all);
        assert_eq!(wt.program, "wt.exe");
        assert!(wt.args.contains(&r"D:\proj 1".to_string()));

        let cmd = terminal_at_command(TerminalKind::Auto, r"D:\proj 1", &none);
        assert_eq!(cmd.program, "cmd.exe");
        assert_eq!(cmd.args[1], r#"cd /d "D:\proj 1""#);
    }

    #[test]
    fn powershell_single_quote_escaping() {
        assert_eq!(quote_powershell(r"C:\a"), r"'C:\a'");
        assert_eq!(quote_powershell("it's"), "'it''s'");
    }

    #[test]
    fn arguments_string_is_reparseable() {
        let cmd = ProcessCommand::new(
            "app.exe",
            vec!["--dir".into(), r"C:\a b\c".into(), "--flag".into()],
        );
        assert_eq!(parse_arguments(&cmd.arguments_string()), cmd.args);
    }
}
