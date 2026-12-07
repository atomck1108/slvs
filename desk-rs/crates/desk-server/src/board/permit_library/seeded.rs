//! Встроенные записи библиотеки и их категории.

use super::{canonical, Entry, Risk};

// ---------- библиотека ----------

fn e(id: &str, category: &str, sub: &str, pattern: &str, description: &str, risk: Risk, source: &str) -> Entry {
    Entry { id: id.into(), category: category.into(), sub: sub.into(), pattern: pattern.into(), description: description.into(), risk, source: source.into() }
}

pub const CAT_READ: &str = "Чтение и поиск";
pub const CAT_FILES: &str = "Файлы";
pub const CAT_GIT: &str = "Git локально";
pub const CAT_PUBLISH: &str = "Git публикация";
pub const CAT_GH: &str = "GitHub (gh)";
pub const CAT_GLAB: &str = "GitLab (glab)";
pub const CAT_BUILD: &str = "Сборка и тесты";
pub const CAT_PKG: &str = "Пакеты";
pub const CAT_NET: &str = "Сеть";
pub const CAT_DOCKER: &str = "Docker";
pub const CAT_DB: &str = "Базы (только чтение)";
pub const CAT_MCP: &str = "MCP-серверы";
pub const CAT_WEB: &str = "Поиск и страницы в сети";
pub const CAT_DANGER: &str = "Опасное (только владелец)";

/// Порядок категорий на странице.
pub const CATEGORIES: [&str; 14] = [CAT_READ, CAT_FILES, CAT_GIT, CAT_PUBLISH, CAT_GH, CAT_GLAB, CAT_BUILD, CAT_PKG, CAT_NET, CAT_DOCKER, CAT_DB, CAT_MCP, CAT_WEB, CAT_DANGER];

/// Встроенные записи. Источник: `autonomy` — правила «в рамках проекта», `git-merge` — пресет git `merge`
/// (`projects.rs`), `task` — инструменты агентов задач доски (`board/session/`), `slvs` — добавлено панелью.
pub fn seeded() -> Vec<Entry> {
    use Risk::*;
    let mut v = vec![
        e("read.ls", CAT_READ, "", "Bash(ls:*)", "Список файлов", Read, "autonomy"),
        e("read.cat", CAT_READ, "", "Bash(cat:*)", "Показать файл", Read, "autonomy"),
        e("read.head", CAT_READ, "", "Bash(head:*)", "Начало файла", Read, "autonomy"),
        e("read.tail", CAT_READ, "", "Bash(tail:*)", "Конец файла", Read, "autonomy"),
        e("read.wc", CAT_READ, "", "Bash(wc:*)", "Посчитать строки", Read, "autonomy"),
        e("read.rg", CAT_READ, "", "Bash(rg:*)", "Поиск ripgrep", Read, "autonomy"),
        e("read.grep", CAT_READ, "", "Bash(grep:*)", "Поиск grep", Read, "autonomy"),
        e("read.find", CAT_READ, "", "Bash(find:*)", "Поиск файлов (find с -delete/-exec вне проекта — опасно и не пройдёт)", Read, "autonomy"),
        e("read.tree", CAT_READ, "", "Bash(tree:*)", "Дерево папок", Read, "slvs"),
        e("read.du", CAT_READ, "", "Bash(du:*)", "Размер папок", Read, "slvs"),
        e("read.pwd", CAT_READ, "", "Bash(pwd)", "Текущая папка", Read, "autonomy"),
        e("read.git-status", CAT_READ, "git", "Bash(git status:*)", "git status", Read, "task"),
        e("read.git-log", CAT_READ, "git", "Bash(git log:*)", "git log", Read, "task"),
        e("read.git-diff", CAT_READ, "git", "Bash(git diff:*)", "git diff", Read, "task"),
        e("read.git-show", CAT_READ, "git", "Bash(git show:*)", "git show", Read, "task"),
        e("read.git-blame", CAT_READ, "git", "Bash(git blame:*)", "git blame", Read, "slvs"),
        e("read.files", CAT_READ, "", "Read(<project>/**)", "Читать файлы в папках проекта", Read, "autonomy"),
        e("read.grep-tool", CAT_READ, "", "Grep(<project>/**)", "Поиск по папкам проекта", Read, "autonomy"),
        e("read.glob-tool", CAT_READ, "", "Glob(<project>/**)", "Поиск файлов в папках проекта", Read, "autonomy"),
        e("files.edit-wt", CAT_FILES, "", "Edit(<worktree>/**)", "Правки в своём worktree (у чата — в рабочей папке)", Write, "autonomy"),
        e("files.write-wt", CAT_FILES, "", "Write(<worktree>/**)", "Новые файлы в своём worktree", Write, "autonomy"),
        e("files.edit-project", CAT_FILES, "", "Edit(<project>/**)", "Правки в любых папках проекта (у агента задачи — и в основном дереве)", Write, "autonomy"),
        e("files.write-project", CAT_FILES, "", "Write(<project>/**)", "Новые файлы в папках проекта", Write, "autonomy"),
        e("files.mkdir", CAT_FILES, "", "Bash(mkdir:*)", "Создать папку", Write, "autonomy"),
        e("files.touch", CAT_FILES, "", "Bash(touch:*)", "Создать пустой файл", Write, "autonomy"),
        e("files.cp", CAT_FILES, "", "Bash(cp:*)", "Копировать (наружу проекта не пройдёт)", Write, "autonomy"),
        e("files.mv", CAT_FILES, "", "Bash(mv:*)", "Переместить (наружу проекта не пройдёт)", Write, "autonomy"),
        e("files.rm", CAT_FILES, "", "Bash(rm:*)", "Удалить внутри worktree (вне проекта — опасно, всегда владельцу)", Delete, "autonomy"),
        e("git.add", CAT_GIT, "", "Bash(git add:*)", "git add", Write, "task"),
        e("git.commit", CAT_GIT, "", "Bash(git commit:*)", "git commit", Write, "task"),
        e("git.merge", CAT_GIT, "", "Bash(git merge:*)", "Влить базу в свою ветку", Write, "task"),
        e("git.branch", CAT_GIT, "", "Bash(git branch:*)", "Ветки (удаление -D — нет)", Write, "slvs"),
        e("git.checkout-b", CAT_GIT, "", "Bash(git checkout -b:*)", "Новая ветка", Write, "slvs"),
        e("git.stash", CAT_GIT, "", "Bash(git stash:*)", "git stash", Write, "slvs"),
        e("git.fetch", CAT_GIT, "", "Bash(git fetch:*)", "git fetch", Network, "git-merge"),
        e("git.pull", CAT_GIT, "", "Bash(git pull:*)", "git pull", Write, "git-merge"),
        e("git.checkout", CAT_GIT, "", "Bash(git checkout:*)", "Переключить ветку", Write, "git-merge"),
        e("git.switch", CAT_GIT, "", "Bash(git switch:*)", "Переключить ветку", Write, "git-merge"),
        e("pub.push", CAT_PUBLISH, "", "Bash(git push:*)", "git push (force-push запрещён всегда)", Publish, "git-merge"),
        e("pub.gh-pr", CAT_PUBLISH, "", "Bash(gh pr:*)", "Любые gh pr, включая create и merge", Publish, "git-merge"),
        e("pub.glab-mr", CAT_PUBLISH, "", "Bash(glab mr:*)", "Любые glab mr, включая create и merge", Publish, "git-merge"),
        e("pub.gh-pr-create", CAT_PUBLISH, "", "Bash(gh pr create:*)", "Открыть PR", Publish, "slvs"),
        e("pub.gh-pr-merge", CAT_PUBLISH, "", "Bash(gh pr merge:*)", "Влить PR", Publish, "slvs"),
        e("pub.glab-mr-create", CAT_PUBLISH, "", "Bash(glab mr create:*)", "Открыть MR", Publish, "slvs"),
        e("pub.glab-mr-merge", CAT_PUBLISH, "", "Bash(glab mr merge:*)", "Влить MR", Publish, "slvs"),
        e("gh.pr-view", CAT_GH, "", "Bash(gh pr view:*)", "Посмотреть PR", Read, "task"),
        e("gh.pr-list", CAT_GH, "", "Bash(gh pr list:*)", "Список PR", Read, "slvs"),
        e("gh.pr-checks", CAT_GH, "", "Bash(gh pr checks:*)", "Проверки PR", Read, "slvs"),
        e("gh.pr-diff", CAT_GH, "", "Bash(gh pr diff:*)", "Дифф PR", Read, "slvs"),
        e("gh.issue-view", CAT_GH, "", "Bash(gh issue view:*)", "Посмотреть issue", Read, "slvs"),
        e("gh.issue-list", CAT_GH, "", "Bash(gh issue list:*)", "Список issues", Read, "slvs"),
        e("gh.run", CAT_GH, "", "Bash(gh run view:*)", "Прогон CI", Read, "slvs"),
        e("gh.run-list", CAT_GH, "", "Bash(gh run list:*)", "Список прогонов CI", Read, "slvs"),
        e("gh.pr-comment", CAT_GH, "", "Bash(gh pr comment:*)", "Комментарий к PR", Write, "slvs"),
        e("gh.issue-comment", CAT_GH, "", "Bash(gh issue comment:*)", "Комментарий к issue", Write, "slvs"),
        e("glab.mr-view", CAT_GLAB, "", "Bash(glab mr view:*)", "Посмотреть MR", Read, "slvs"),
        e("glab.mr-list", CAT_GLAB, "", "Bash(glab mr list:*)", "Список MR", Read, "slvs"),
        e("glab.mr-diff", CAT_GLAB, "", "Bash(glab mr diff:*)", "Дифф MR", Read, "slvs"),
        e("glab.ci", CAT_GLAB, "", "Bash(glab ci status:*)", "Статус CI", Read, "slvs"),
        e("glab.ci-view", CAT_GLAB, "", "Bash(glab ci view:*)", "Пайплайн CI", Read, "slvs"),
        e("glab.issue-view", CAT_GLAB, "", "Bash(glab issue view:*)", "Посмотреть issue", Read, "slvs"),
        e("glab.issue-list", CAT_GLAB, "", "Bash(glab issue list:*)", "Список issues", Read, "slvs"),
        e("glab.mr-note", CAT_GLAB, "", "Bash(glab mr note:*)", "Комментарий к MR", Write, "slvs"),
        e("build.cargo-build", CAT_BUILD, "cargo", "Bash(cargo build:*)", "cargo build", Write, "autonomy"),
        e("build.cargo-check", CAT_BUILD, "cargo", "Bash(cargo check:*)", "cargo check", Write, "autonomy"),
        e("build.cargo-test", CAT_BUILD, "cargo", "Bash(cargo test:*)", "cargo test", Write, "autonomy"),
        e("build.cargo-clippy", CAT_BUILD, "cargo", "Bash(cargo clippy:*)", "cargo clippy", Write, "autonomy"),
        e("build.cargo-fmt", CAT_BUILD, "cargo", "Bash(cargo fmt:*)", "cargo fmt", Write, "autonomy"),
        e("build.cargo-run", CAT_BUILD, "cargo", "Bash(cargo run:*)", "cargo run (запускает код проекта)", Write, "autonomy"),
        e("build.cargo-tree", CAT_BUILD, "cargo", "Bash(cargo tree:*)", "cargo tree", Read, "autonomy"),
        e("build.npm-test", CAT_BUILD, "Node", "Bash(npm test:*)", "npm test", Write, "autonomy"),
        e("build.npm-run", CAT_BUILD, "Node", "Bash(npm run:*)", "Скрипты package.json через npm", Write, "autonomy"),
        e("build.yarn-test", CAT_BUILD, "Node", "Bash(yarn test:*)", "yarn test", Write, "autonomy"),
        e("build.yarn-build", CAT_BUILD, "Node", "Bash(yarn build:*)", "yarn build", Write, "autonomy"),
        e("build.yarn-typecheck", CAT_BUILD, "Node", "Bash(yarn typecheck:*)", "yarn typecheck", Write, "autonomy"),
        e("build.yarn-lint", CAT_BUILD, "Node", "Bash(yarn lint:*)", "yarn lint", Write, "autonomy"),
        e("build.yarn-run", CAT_BUILD, "Node", "Bash(yarn run:*)", "Скрипты package.json через yarn", Write, "autonomy"),
        e("build.pnpm-test", CAT_BUILD, "Node", "Bash(pnpm test:*)", "pnpm test", Write, "autonomy"),
        e("build.pnpm-run", CAT_BUILD, "Node", "Bash(pnpm run:*)", "Скрипты package.json через pnpm", Write, "autonomy"),
        e("build.tsc", CAT_BUILD, "Node", "Bash(npx tsc:*)", "Проверка типов TypeScript", Write, "autonomy"),
        e("build.vitest", CAT_BUILD, "Node", "Bash(npx vitest:*)", "Тесты vitest", Write, "autonomy"),
        e("build.godot", CAT_BUILD, "Godot", "Bash(godot --headless:*)", "Godot без окна: импорт, тесты", Write, "autonomy"),
        e("build.pytest", CAT_BUILD, "Python", "Bash(pytest:*)", "pytest", Write, "autonomy"),
        e("build.py-pytest", CAT_BUILD, "Python", "Bash(python -m pytest:*)", "python -m pytest", Write, "autonomy"),
        e("build.py3-pytest", CAT_BUILD, "Python", "Bash(python3 -m pytest:*)", "python3 -m pytest", Write, "autonomy"),
        e("build.ruff", CAT_BUILD, "Python", "Bash(ruff:*)", "ruff", Write, "autonomy"),
        e("build.mypy", CAT_BUILD, "Python", "Bash(mypy:*)", "mypy", Read, "autonomy"),
        e("build.make", CAT_BUILD, "make", "Bash(make:*)", "make (цели Makefile проекта)", Write, "autonomy"),
        e("pkg.npm-install", CAT_PKG, "в проекте", "Bash(npm install:*)", "npm install в проекте (-g спросит)", Write, "autonomy"),
        e("pkg.npm-ci", CAT_PKG, "в проекте", "Bash(npm ci:*)", "npm ci", Write, "autonomy"),
        e("pkg.yarn-install", CAT_PKG, "в проекте", "Bash(yarn install:*)", "yarn install", Write, "autonomy"),
        e("pkg.yarn-add", CAT_PKG, "в проекте", "Bash(yarn add:*)", "yarn add", Write, "autonomy"),
        e("pkg.pnpm-install", CAT_PKG, "в проекте", "Bash(pnpm install:*)", "pnpm install", Write, "autonomy"),
        e("pkg.cargo-add", CAT_PKG, "в проекте", "Bash(cargo add:*)", "cargo add", Write, "autonomy"),
        e("pkg.uv-sync", CAT_PKG, "в проекте", "Bash(uv sync:*)", "uv sync", Write, "autonomy"),
        e("pkg.npm-global", CAT_PKG, "глобально", "Bash(npm install -g:*)", "Глобальная установка npm", Write, "slvs"),
        e("pkg.cargo-install", CAT_PKG, "глобально", "Bash(cargo install:*)", "Глобальная установка cargo", Write, "slvs"),
        e("pkg.pip-user", CAT_PKG, "глобально", "Bash(pip install --user:*)", "pip install --user", Write, "slvs"),
        e("net.curl", CAT_NET, "", "Bash(curl:*)", "Скачать curl (curl | sh — опасно, всегда владельцу)", Network, "slvs"),
        e("net.wget", CAT_NET, "", "Bash(wget:*)", "Скачать wget", Network, "slvs"),
        e("docker.ps", CAT_DOCKER, "", "Bash(docker ps:*)", "Список контейнеров", Read, "slvs"),
        e("docker.images", CAT_DOCKER, "", "Bash(docker images:*)", "Список образов", Read, "slvs"),
        e("docker.logs", CAT_DOCKER, "", "Bash(docker logs:*)", "Логи контейнера", Read, "slvs"),
        e("docker.build", CAT_DOCKER, "", "Bash(docker build:*)", "Собрать образ", Write, "slvs"),
        e("docker.compose", CAT_DOCKER, "", "Bash(docker compose:*)", "docker compose", Write, "slvs"),
        e("docker.run", CAT_DOCKER, "", "Bash(docker run:*)", "Запустить контейнер", Write, "slvs"),
        e("db.clickhouse", CAT_DB, "", "mcp__clickhouse", "ClickHouse прода (MCP только чтение)", Read, "slvs"),
        e("db.postgres", CAT_DB, "", "mcp__postgres", "Postgres прода (MCP только чтение)", Read, "slvs"),
        e("db.grafana", CAT_DB, "", "mcp__grafana", "Grafana (MCP только чтение)", Read, "slvs"),
        e("db.sqlite-ro", CAT_DB, "", "Bash(sqlite3 -readonly:*)", "sqlite3 только чтение", Read, "slvs"),
        e("mcp.slvs", CAT_MCP, "", "mcp__slvs", "MCP панели: доска, картинки и файлы владельцу", Write, "slvs"),
        e("web.search", CAT_WEB, "", "WebSearch", "Поиск в интернете", Network, "autonomy"),
        e("web.fetch", CAT_WEB, "", "WebFetch", "Читать любые страницы", Network, "autonomy"),
        e("web.docs-rs", CAT_WEB, "", "WebFetch(domain:docs.rs)", "docs.rs", Network, "slvs"),
        e("web.github", CAT_WEB, "", "WebFetch(domain:github.com)", "github.com", Network, "slvs"),
        e("web.godot-docs", CAT_WEB, "", "WebFetch(domain:docs.godotengine.org)", "Документация Godot", Network, "slvs"),
        e("web.mdn", CAT_WEB, "", "WebFetch(domain:developer.mozilla.org)", "MDN", Network, "slvs"),
        e("danger.sudo", CAT_DANGER, "", "Bash(sudo:*)", "sudo", Danger, "autonomy"),
        e("danger.reset-hard", CAT_DANGER, "", "Bash(git reset --hard:*)", "Сбросить правки (вне worktree задачи)", Danger, "autonomy"),
        e("danger.force-push", CAT_DANGER, "", "Bash(git push --force:*)", "Переписать историю на сервере", Danger, "autonomy"),
        e("danger.clean", CAT_DANGER, "", "Bash(git clean:*)", "Удалить неотслеживаемое", Danger, "autonomy"),
        e("danger.dd", CAT_DANGER, "", "Bash(dd:*)", "Запись на диск", Danger, "autonomy"),
        e("danger.chmod-r", CAT_DANGER, "", "Bash(chmod -R:*)", "Права рекурсивно", Danger, "autonomy"),
        e("danger.ssh", CAT_DANGER, "", "Read(~/.ssh/**)", "Ключи SSH", Danger, "autonomy"),
        e("danger.bashrc", CAT_DANGER, "", "Edit(~/.bashrc)", "Настройки оболочки", Danger, "autonomy"),
    ];
    v.iter_mut().for_each(|x| x.pattern = canonical(&x.pattern));
    v
}
