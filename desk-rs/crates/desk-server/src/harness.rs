//! Состояние харнеса: навыки, субагенты, уроки — порт `harness.ts`.

use std::path::Path;

use crate::types::HarnessStatus;

fn dir_names(dir: &Path, filter: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut names: Vec<String> =
        entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| filter(n)).collect();
    names.sort();
    names
}

/// Уроки из memory/LongTermMEMORY.md — строки «- …» после «## Lessons».
fn lesson_count(root: &Path) -> usize {
    let Ok(text) = std::fs::read_to_string(root.join("memory").join("LongTermMEMORY.md")) else { return 0 };
    let body = text.split("## Lessons").nth(1).unwrap_or("");
    body.split('\n').filter(|l| l.starts_with("- ")).count()
}

pub fn harness_status(harness_path: Option<&str>, home: &Path) -> HarnessStatus {
    let Some(root) = harness_path else {
        return HarnessStatus {
            ok: false,
            message: "Харнес не найден: Claude работает без AGENTS.md и навыков харнеса".into(),
            path: None,
            active: false,
            skills: vec![],
            agents: vec![],
            lessons: 0,
        };
    };
    let root_p = Path::new(root);
    let skills_dir = root_p.join(".claude").join("skills");
    let skills = dir_names(&skills_dir, |n| skills_dir.join(n).join("SKILL.md").exists());
    let agents: Vec<String> = dir_names(&root_p.join(".claude").join("agents"), |n| n.ends_with(".md"))
        .into_iter()
        .map(|n| n[..n.len() - 3].to_string())
        .collect();
    let lessons = lesson_count(root_p);
    let global = home.join(".claude").join("skills").join(skills.first().map(String::as_str).unwrap_or("-")).exists();
    HarnessStatus {
        ok: true,
        active: true,
        message: format!(
            "Харнес: правила в каждой сессии, {} навыка и {} субагента{}, уроков {}",
            skills.len(),
            agents.len(),
            if global { " (глобально)" } else { "" },
            lessons
        ),
        path: Some(root.to_string()),
        skills,
        agents,
        lessons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_harness() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        std::fs::create_dir_all(r.join(".claude/skills/verify")).unwrap();
        std::fs::write(r.join(".claude/skills/verify/SKILL.md"), "").unwrap();
        std::fs::create_dir_all(r.join(".claude/skills/empty")).unwrap();
        std::fs::create_dir_all(r.join(".claude/agents")).unwrap();
        std::fs::write(r.join(".claude/agents/reviewer.md"), "").unwrap();
        std::fs::create_dir_all(r.join("memory")).unwrap();
        std::fs::write(r.join("memory/LongTermMEMORY.md"), "# M\n## Lessons\n- a\n- b\ntext\n").unwrap();
        let s = harness_status(Some(&r.to_string_lossy()), &r.join("nohome"));
        assert_eq!(s.skills, vec!["verify"]);
        assert_eq!(s.agents, vec!["reviewer"]);
        assert_eq!(s.lessons, 2);
        assert_eq!(s.message, "Харнес: правила в каждой сессии, 1 навыка и 1 субагента, уроков 2");
        assert!(!harness_status(None, r).ok);
    }
}
