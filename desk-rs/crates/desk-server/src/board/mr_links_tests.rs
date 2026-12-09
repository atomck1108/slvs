//! MR/PR в проекте: при `mrLinks: false` (S.L.V.S., где слияние делает сама панель) ссылок на
//! создание MR/PR нет ни куратору, ни агенту задачи; у остальных проектов правило как раньше.

use serde_json::json;

use super::tests::{env_full, new_task};
use super::{engine, prompts};

#[tokio::test]
async fn project_without_mr_gives_no_pr_links() {
    let e = env_full("merge", 3, json!({}), json!({ "mrLinks": false }));
    let ctx = engine::ctx(&e.desk, "mega").unwrap();
    assert!(!ctx.work.mr_links);
    let cur = prompts::curator_prompt(&ctx, "", "");
    assert!(!cur.contains("merge_requests/new") && !cur.contains("expand=1"), "куратору не дают ссылку на MR: {cur}");
    assert!(cur.contains("This project has no MR/PR"), "{cur}");
    let t = engine::create_task(&e.desk, "mega", new_task("без PR")).await.unwrap();
    let task = prompts::task_prompt(&ctx, &t, "main", "", "", crate::board::prompt_tier::Tier::Detailed);
    assert!(task.contains("this project has no PR/MR") && !task.contains("opens PRs"), "{task}");
}
