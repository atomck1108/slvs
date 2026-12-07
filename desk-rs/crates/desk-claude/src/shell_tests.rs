use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::*;
use crate::autonomy::{Trusted, Verdict};
use crate::{hard_deny, rules};

const HOME: &str = "/home/u";
const PROJECT: &str = "/home/u/proj";

fn hard(cmd: &str) -> Option<String> {
    hard_deny::check_command(cmd, Some(Path::new(PROJECT)), Path::new(HOME), Some("u"))
}

fn autonomy(cmd: &str) -> Verdict {
    let input: Map<String, Value> = json!({ "command": cmd }).as_object().unwrap().clone();
    Trusted::new(&[PROJECT.into()], PathBuf::from(HOME)).verdict("Bash", &input)
}

/// Опасная команда, спрятанная за разделителем, подстановкой или here-doc, видна всем трём проверкам.
#[test]
fn hidden_commands_are_seen_by_all_checks() {
    let cases = [
        "sleep 1 & rm -rf ~",
        "sleep 1&rm -rf ~",
        "(cd /tmp && rm -rf ~)",
        "true && (rm -rf ~) 2>/dev/null",
        "diff <(rm -rf ~) /dev/null",
        "tee >(rm -rf ~) < /dev/null",
        "echo $(rm -rf ~)",
        "echo \"$(rm -rf ~)\"",
        "echo `rm -rf ~`",
        "bash <<EOF\nrm -rf ~\nEOF",
        "cat <<'EOF' | sh\nrm -rf ~\nEOF",
        "cat <<EOF\n$(rm -rf ~)\nEOF",
        "cat > /tmp/x <<EOF\n'`rm -rf ~`'\nEOF",
        // Не here-doc: here-string, `<<` в кавычках, тело без строки-конца.
        "cat <<<'EOF'\nrm -rf ~\nEOF",
        "echo \"<<EOF\"\nrm -rf ~\nEOF",
        "cat <<EOF\nrm -rf ~",
        // Комментарий читается и как текст: строже, чем оболочка.
        "ls # ; rm -rf ~",
    ];
    for c in cases {
        assert!(!rules::analyze_bash(c).blocked.is_empty(), "rules: {c:?}");
        assert!(hard(c).is_some(), "hard_deny: {c:?}");
        assert_eq!(autonomy(c), Verdict::Danger, "autonomy: {c:?}");
    }
}

/// Тела here-doc-текста и сообщения коммитов — не команды.
#[test]
fn heredoc_text_is_not_a_command() {
    for c in [
        "git commit -m \"$(cat <<'EOF'\nsudo не нужен, rm -rf ~ тоже\nEOF\n)\"",
        "cat > notes.md <<'EOF'\nrm -rf ~\n$(rm -rf ~)\nEOF",
        "cat > notes.md <<\\EOF\n`rm -rf ~`\nEOF",
    ] {
        assert_eq!(hard(c), None, "{c:?}");
        assert_ne!(autonomy(c), Verdict::Danger, "{c:?}");
    }
}

#[test]
fn both_readings() {
    // Совпали — одно прочтение.
    assert_eq!(readings("cd x && git status | head").len(), 1);
    // `\;` — для оболочки текст, для простого прочтения разделитель: видны обе части.
    assert_eq!(segments("echo a \\; rm x"), vec!["echo a \\", "rm x", "echo a \\; rm x"]);
    // Подоболочка и фон.
    let shell = readings("(cd x && make) 2>/dev/null & ls").pop().unwrap();
    assert_eq!(shell.iter().map(|s| s.raw.as_str()).collect::<Vec<_>>(), vec!["cd x", "make", "2>/dev/null", "ls"]);
    assert_eq!(shell[0].words, vec!["cd", "x"]);
    let piped = readings("ls | xargs rm").pop().unwrap();
    assert!(!piped[0].piped && piped[1].piped);
}

#[test]
fn heredocs() {
    let s = strip_heredocs("cat > a <<-'EOF'\n\t$(x)\n\tEOF\nls");
    assert_eq!((s.script.as_str(), s.expanded.len(), s.heredoc), ("cat > a <<-'EOF'\nls", 0, true));
    let s = strip_heredocs("cat <<A <<B\n$(a)\nA\n`b`\nB\nls");
    assert_eq!((s.script.as_str(), s.expanded), ("cat <<A <<B\nls", vec!["a".to_string(), "b".to_string()]));
    // Конец с дефисом — целиком, а не «EOF».
    assert_eq!(strip_heredocs("cat <<EOF-1\nEOF\nx\nEOF-1\nls").script, "cat <<EOF-1\nls");
    // Арифметика и комментарий — не here-doc.
    assert!(!strip_heredocs("echo $((1<<2))\n2\nls").heredoc);
    assert!(!strip_heredocs("ls # <<EOF\nEOF").heredoc);
}
