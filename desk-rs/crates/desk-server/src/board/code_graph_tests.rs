use super::code_graph::*;

fn names(src: &str, lang: Lang) -> Vec<(String, &'static str, u32, u32, Option<String>)> {
    parse(src, lang).into_iter().map(|s| (s.name, s.kind, s.line, s.end, s.parent)).collect()
}

#[test]
fn rust_symbols_ranges_and_parents() {
    let src = r#"//! док
pub struct Foo { a: u8 }
pub struct Unit;
impl<T: Clone> Bar for Foo {
    fn go(&self) -> char {
        let s = "}{";
        let c = '}';
        let _l: &'static str = "x";
        c
    }
}
pub(crate) async fn route(x: [u8; 4],
    y: u8) -> u8 {
    x[0] + y
}
const LIMIT: usize = 3;
macro_rules! m { () => {} }
"#;
    let n = names(src, Lang::Rust);
    assert!(n.contains(&("Foo".into(), "struct", 2, 2, None)), "{n:?}");
    assert!(n.contains(&("Unit".into(), "struct", 3, 3, None)), "{n:?}");
    assert!(n.contains(&("Foo".into(), "impl", 4, 11, None)), "{n:?}");
    assert!(n.contains(&("go".into(), "method", 5, 10, Some("Foo".into()))), "{n:?}");
    assert!(n.contains(&("route".into(), "fn", 12, 15, None)), "{n:?}");
    assert!(n.contains(&("LIMIT".into(), "const", 16, 16, None)), "{n:?}");
    assert!(n.iter().any(|x| x.0 == "m" && x.1 == "macro"), "{n:?}");
    let sig = parse(src, Lang::Rust).into_iter().find(|s| s.name == "route").unwrap().sig;
    assert!(sig.contains("y: u8) -> u8"), "{sig}");
}

#[test]
fn ts_functions_classes_and_methods() {
    let src = "export function useApi<T>(url: string) {\n  const save = async () => {\n    return 1;\n  };\n  return save;\n}\nexport class Store {\n  private load(x: number): void {\n    if (x) {\n    }\n  }\n}\nexport interface View { a: string }\nexport type Id = string;\nconst LIMIT = 5;\nexport const Card = ({ a }: P) => {\n  return a;\n};\n";
    let n = names(src, Lang::Ts);
    assert!(n.contains(&("useApi".into(), "fn", 1, 6, None)), "{n:?}");
    assert!(n.contains(&("save".into(), "fn", 2, 4, None)), "{n:?}");
    assert!(n.contains(&("load".into(), "method", 8, 11, Some("Store".into()))), "{n:?}");
    assert!(!n.iter().any(|x| x.0 == "if"), "{n:?}");
    assert!(n.contains(&("View".into(), "interface", 13, 13, None)), "{n:?}");
    assert!(n.contains(&("Id".into(), "type", 14, 14, None)), "{n:?}");
    assert!(n.contains(&("LIMIT".into(), "const", 15, 15, None)), "{n:?}");
    assert!(n.contains(&("Card".into(), "fn", 16, 18, None)), "{n:?}");
}

#[test]
fn gdscript_and_python_use_indentation() {
    let gd = "class_name Player\nextends Node\nsignal died\nconst SPEED := 3.0\n@export var hp: int = 3\n\nfunc _ready() -> void:\n\tvar x := 1\n\tif x:\n\t\tpass\n\n# комментарий\nstatic func make() -> Player:\n\treturn null\n";
    let n = names(gd, Lang::Gd);
    assert!(n.contains(&("Player".into(), "class_name", 1, 1, None)), "{n:?}");
    assert!(n.contains(&("died".into(), "signal", 3, 3, None)), "{n:?}");
    assert!(n.contains(&("hp".into(), "var", 5, 5, None)), "{n:?}");
    assert!(n.contains(&("_ready".into(), "func", 7, 10, None)), "{n:?}");
    assert!(n.contains(&("make".into(), "func", 13, 14, None)), "{n:?}");
    assert!(!n.iter().any(|x| x.0 == "x"), "локальные var не символы: {n:?}");
    let py = "class A:\n    def f(self):\n        return 1\n\ndef g():\n    pass\n";
    let n = names(py, Lang::Py);
    assert!(n.contains(&("f".into(), "fn", 2, 3, Some("A".into()))), "{n:?}");
    assert!(n.contains(&("g".into(), "fn", 5, 6, None)), "{n:?}");
}

#[test]
fn cpp_definitions_not_prototypes() {
    let src = "namespace vox {\nclass VoxelWorld : public Node {\npublic:\n    void build();\n};\nvoid VoxelWorld::build() {\n    for (int i = 0; i < 3; i++) {\n    }\n}\nstatic int helper(int a) {\n    return a;\n}\nint proto(int);\n}\n";
    let n = names(src, Lang::C);
    assert!(n.contains(&("VoxelWorld".into(), "class", 2, 5, Some("vox".into()))), "{n:?}");
    assert!(n.contains(&("build".into(), "fn", 6, 9, Some("VoxelWorld".into()))), "{n:?}");
    assert!(n.contains(&("helper".into(), "fn", 10, 12, Some("vox".into()))), "{n:?}");
    assert!(!n.iter().any(|x| x.0 == "proto" || x.0 == "for"), "{n:?}");
}

fn git_repo(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (p, s) in files {
        let path = dir.path().join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, s).unwrap();
    }
    let ok = desk_claude::command::std_command("git").arg("-C").arg(dir.path()).args(["init", "-q"]).status().unwrap().success();
    assert!(ok);
    dir
}

#[test]
fn queries_find_context_outline_and_incremental_refresh() {
    let dir = git_repo(&[
        ("src/permits.rs", "pub struct Route;\n\n/// Куда идёт запрос.\npub fn route(x: u8) -> Route {\n    let _ = helper(x);\n    Route\n}\n\nfn helper(x: u8) -> u8 {\n    x\n}\n"),
        ("src/engine.rs", "fn handle() {\n    let r = permits::route(1);\n    let again = route(2);\n}\n// route в комментарии не считается\n"),
        ("node_modules/x/index.js", "function route() {}\n"),
    ]);
    let idx = index(dir.path(), false).unwrap();
    assert_eq!(idx.lock().unwrap().stats.files, 2, "node_modules пропускается");
    let roots = vec![Root { name: "app".into(), index: idx.clone() }];
    let f = find_symbol(&roots, "route", None, 10);
    assert!(f.contains("fn route — src/permits.rs:4-7"), "{f}");
    let f = find_symbol(&roots, "Rou", Some("struct"), 10);
    assert!(f.contains("struct Route — src/permits.rs:1"), "{f}");
    let c = symbol_context(&roots, "route", 1000);
    assert!(c.contains("pub fn route(x: u8) -> Route {"), "{c}");
    assert!(c.contains("src/engine.rs:2 в handle: let r = permits::route(1);"), "{c}");
    assert!(!c.contains("engine.rs:3"), "одна строка на функцию: {c}");
    assert!(!c.contains("engine.rs:5"), "комментарии не ссылки: {c}");
    assert!(c.contains("helper (src/permits.rs:9)"), "{c}");
    let o = file_outline(&roots, "src/permits.rs");
    assert!(o.contains("4-7 fn pub fn route(x: u8) -> Route"), "{o}");
    // Инкрементально: перечитывается только изменённый файл.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.path().join("src/engine.rs"), "fn handle2() {}\n").unwrap();
    let idx = index(dir.path(), false).unwrap();
    let st = idx.lock().unwrap().stats.clone();
    assert_eq!(st.reparsed, 1, "{st:?}");
    let roots = vec![Root { name: "app".into(), index: idx }];
    assert!(find_symbol(&roots, "handle2", None, 5).contains("src/engine.rs:1"));
    assert!(symbol_context(&roots, "nope_nothing", 500).contains("не найден"));
}

/// Замер на этом репозитории: `cargo test -p desk-server --lib code_graph_measure -- --ignored --nocapture`.
#[test]
#[ignore]
fn code_graph_measure() {
    let repo = std::env::var("CG_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let t = std::time::Instant::now();
    let idx = index(&repo, true).unwrap();
    println!("индекс: {:?} за {:?}", idx.lock().unwrap().stats, t.elapsed());
    println!("описания инструментов: {} токенов", crate::board::code_graph_desk::tool_tokens());
    let roots = vec![Root { name: "repo".into(), index: idx }];
    for q in std::env::var("CG_QUERIES").unwrap_or_default().split('|').filter(|s| !s.is_empty()) {
        let (tool, arg) = q.split_once(':').unwrap();
        let out = match tool {
            "find" => find_symbol(&roots, arg, None, 20),
            "ctx" => symbol_context(&roots, arg, 2000),
            _ => file_outline(&roots, arg),
        };
        println!("=== {tool} {arg}: {} токенов\n{out}", tokens(&out));
    }
}

// ---------- в панели: настройка, MCP доски, статус ----------

mod desk {
    use serde_json::{json, Value};

    use crate::board::code_graph_desk as cgd;
    use crate::board::tests::{env_board, Env};
    use crate::board::{mcp, Caller, Role};

    fn settings(e: &Env, graph: Value) {
        let dir = &e.desk.paths.data_dir;
        std::fs::create_dir_all(dir).unwrap();
        let p = json!({ "id": "mega", "name": "Mega", "codeGraph": graph });
        std::fs::write(crate::project_store::store_file(dir), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
    }

    async fn tool_names(e: &Env, caller: &Caller) -> Vec<String> {
        let r = mcp::handle(&e.desk, caller, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap();
        r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    #[tokio::test]
    async fn off_by_default_on_per_project_and_per_model() {
        let e = env_board("merge", 1, json!({}), json!({}), json!({ "autoComplete": false }));
        std::fs::write(e.repo.join("lib.rs"), "pub fn permit_route(x: u8) -> u8 {\n    x\n}\nfn caller() {\n    permit_route(1);\n}\n").unwrap();
        let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
        // Нет ключа — как было: инструментов нет, вызов отказывает, цена slvs не меняется.
        assert!(!tool_names(&e, &curator).await.contains(&"find_symbol".to_string()));
        assert!(mcp::call(&e.desk, &curator, "find_symbol", &json!({ "query": "permit_route" })).await.is_err());
        let before = crate::board::mcp_pick::view(&e.desk, "mega")["board"]["tokens"].as_u64().unwrap();
        assert_eq!(cgd::view(&e.desk, "mega")["enabled"], false);

        settings(&e, json!({ "enabled": true }));
        let names = tool_names(&e, &curator).await;
        for t in cgd::TOOLS {
            assert!(names.contains(&t.to_string()), "{t}: {names:?}");
        }
        let after = crate::board::mcp_pick::view(&e.desk, "mega")["board"]["tokens"].as_u64().unwrap();
        assert_eq!(after - before, cgd::tool_tokens() as u64);
        let out = mcp::call(&e.desk, &curator, "find_symbol", &json!({ "query": "permit_route" })).await.unwrap();
        assert!(out.as_str().unwrap().contains("lib.rs:1-3"), "{out}");
        let ctx = mcp::call(&e.desk, &curator, "symbol_context", &json!({ "name": "permit_route", "budget": 500 })).await.unwrap();
        assert!(ctx.as_str().unwrap().contains("lib.rs:5 в caller"), "{ctx}");
        // Чат проекта графа не получает.
        let chat = Caller { project: "mega".into(), role: Role::Chat, chat: None };
        assert!(!tool_names(&e, &chat).await.contains(&"find_symbol".to_string()));

        // Только для моделей не Claude: куратор на модели по умолчанию (Claude) — без графа,
        // задача на модели CLIProxy — с графом и подсказкой в промпте.
        settings(&e, json!({ "enabled": true, "models": "nonClaude" }));
        assert!(!tool_names(&e, &curator).await.contains(&"find_symbol".to_string()));
        let t = crate::board::engine::create_task(&e.desk, "mega", crate::board::tests::new_task("x")).await.unwrap();
        assert!(cgd::start_task(&e.desk, "mega", &t.id, Some("gpt-5.5")));
        let task = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
        assert!(tool_names(&e, &task).await.contains(&"symbol_context".to_string()));
        assert!(!cgd::start_task(&e.desk, "mega", &t.id, Some("claude-opus-5-5")));
        assert!(!tool_names(&e, &task).await.contains(&"symbol_context".to_string()));

        // Пересборка пишет статус по репозиториям.
        let st = cgd::rebuild(&e.desk, "mega", true);
        let repo = st.as_object().unwrap().values().next().unwrap();
        assert_eq!(repo["files"], 1, "{st}");
        let v = cgd::view(&e.desk, "mega");
        assert_eq!(v["repos"][0]["stats"]["symbols"], 2, "{v}");
        assert!(v["toolTokens"].as_u64().unwrap() > 100);
    }
}
