#!/usr/bin/env python3
"""Проверка сборки для передачи: в дереве не должно быть личных данных владельца этой машины.

    python3 -I desk-rs/scripts/private_check.py <папка сборки> [<клон репозитория>]

Признаки не хранятся в репозитории (иначе они сами попали бы в архив). Они собираются на ходу из
этой машины: логин и домашняя папка, имя и почта в git, владелец репозитория на GitHub/GitLab,
а из живых конфигов панели — проекты (id и имена), адрес Redmine и необщие части путей.
Ещё в сборке не должно быть файлов моделей и движений аватаров (`MODEL_EXT`): компаньон работает
только с моделью, которую владелец загрузил сам, а лицензии моделей обычно запрещают распространение.
Факты о владельце, которые помнит компаньон (раздел «О хозяине» записок куратора в папке данных,
`companion/owner.rs`), тоже признаки: ни один не должен попасть в сборку, как и сами файлы записок
(`DATA_FILES`).
Код возврата 1 и список находок — если что-то нашлось.
"""
import json
import os
import re
import subprocess
import sys
from pathlib import Path

# Общие слова: имена встроенных проектов и папки, которые есть у всех.
COMMON = {
    'slvs', 's.l.v.s.', 'bothub', 'мой проект', 'main', 'master', 'home', 'user', 'users', 'documents', 'документы',
    'desktop', 'рабочий стол', 'projects', 'project', 'code', 'src', 'repos', 'work', 'obsidian vault', 'vault',
    'задачи', 'проекты', 'план работ.md', 'bugs.md', 'applications', '.config', 'slvs-desk', 'workspace',
    # Логины машин GitHub Actions (macOS/Linux — runner, Windows — runneradmin): не личные данные,
    # а «runner» ещё и обычное слово в коде.
    'runner', 'runneradmin',
}
# Модели и движения аватаров: в сборки не кладём ни одной (то же — в pack-macos.sh).
MODEL_EXT = ('.vrm', '.vrma', '.glb', '.fbx', '.pmx')
# Файлы папки данных панели (записки и память агентов): в сборку не попадают никогда.
DATA_FILES = ('curator-state.md', 'curator-memory.json')
# Раздел записок куратора с фактами о владельце (`companion/owner.rs`, TITLE).
OWNER_TITLE = 'О хозяине'
PATH_KEYS = {'reposRoot', 'vaultPath', 'harnessPath', 'cwd', 'path', 'bugsFile', 'repos', 'additionalDirectories', 'notesDir'}


def git(root, *args):
    try:
        return subprocess.run(['git', '-C', str(root), *args], capture_output=True, text=True, timeout=10).stdout.strip()
    except Exception:
        return ''


def walk_json(v, out, key=None):
    if isinstance(v, dict):
        for k, x in v.items():
            walk_json(x, out, k)
    elif isinstance(v, list):
        for x in v:
            walk_json(x, out, key)
    elif isinstance(v, str):
        out.append((key, v))


def data_dirs():
    """Папки данных панели на этой машине (как `config::data_dir`): DESK_DATA_DIR или <appData>/slvs."""
    home = Path.home()
    out = []
    if os.environ.get('DESK_DATA_DIR'):
        out.append(Path(os.environ['DESK_DATA_DIR']))
    out.append(Path(os.environ.get('XDG_CONFIG_HOME', home / '.config')) / 'slvs')
    out.append(home / 'Library' / 'Application Support' / 'slvs')
    if os.environ.get('APPDATA'):
        out.append(Path(os.environ['APPDATA']) / 'slvs')
    return out


def owner_facts(dirs):
    """Факты о владельце из записок кураторов (`projects/*/curator-state.md`, раздел «О хозяине»)."""
    facts = []
    for d in dirs:
        for f in sorted((d / 'projects').glob('*/curator-state.md')) if (d / 'projects').is_dir() else []:
            try:
                text = f.read_text(encoding='utf-8')
            except Exception:
                continue
            inside = False
            for line in text.splitlines():
                if line.startswith('## '):
                    inside = line[3:].strip().lower() == OWNER_TITLE.lower()
                elif inside:
                    fact = line.strip().lstrip('-*•–— ').strip()
                    if fact:
                        facts.append(' '.join(fact.split()))
    return facts


def markers(root):
    home = Path.home()
    found = {}

    def add(word, why):
        w = word.strip().strip('/').lower()
        if len(w) >= 4 and w not in COMMON:
            found.setdefault(w, why)

    found[str(home).lower()] = 'домашняя папка'
    add(os.environ.get('USER') or home.name, 'логин')
    for key in ('user.name', 'user.email'):
        add(git(root, 'config', key), f'git {key}')
    for url in git(root, 'remote', '-v').split():
        m = re.search(r'(?:github|gitlab)\.com[:/]([^/\s]+)/', url)
        if m:
            add(m.group(1), 'владелец репозитория')
    cfg_dirs = [root / 'workspaCE', Path(os.environ.get('XDG_CONFIG_HOME', home / '.config')) / 'slvs']
    # Из рабочего дерева (worktree ветки) — ещё и конфиг основного клона.
    common = git(root, 'rev-parse', '--path-format=absolute', '--git-common-dir')
    if common and Path(common).name == '.git' and Path(common).parent != root:
        cfg_dirs.append(Path(common).parent / 'workspaCE')
    files = [d / n for d in cfg_dirs for n in ('desk.config.json', 'desk.config.local.json', 'projects.json')]
    for f in files:
        try:
            data = json.loads(f.read_text(encoding='utf-8'))
        except Exception:
            continue
        if not isinstance(data, dict):
            continue
        projects = [p for p in data.get('projects') or [] if isinstance(p, dict)]
        for p in projects:
            for key in ('id', 'name'):
                if isinstance(p.get(key), str):
                    add(p[key], f'проект в {f.name}')
        vals = []
        walk_json(data, vals)
        for key, v in vals:
            if key == 'redmineUrl' and v:
                m = re.match(r'(?:https?://)?([^/:\s]+)', v)
                if m:
                    add(m.group(1), f'адрес Redmine в {f.name}')
            elif key in ('github', 'gitlab') and '/' in v:
                add(v.split('/')[0], f'аккаунт в {f.name}')
            elif key in PATH_KEYS and ('/' in v or v.startswith('~')):
                # Папки над репозиторием: имена самих репозиториев (client, api…) слишком общие.
                parts = [x for x in v.replace('~', '').split('/') if x]
                for part in parts[:-1] if key in ('path', 'repos') else parts:
                    add(part, f'путь в {f.name}')
    # Факт целиком (короткие — слишком общие слова); текст факта в отчёт не выводится (`scan`).
    date = re.compile(r'\d{4}-\d{2}-\d{2}|\b\d{1,2}\.\d{1,2}(?:\.\d{2,4})?\.?')
    for fact in owner_facts(data_dirs()):
        topic = date.sub(' ', fact).strip(' —–-:,.')
        for w in {fact, ' '.join(topic.split())}:
            if len(w) >= 8:
                found.setdefault(w.lower(), 'факт о владельце из записок куратора')
    return found


def scan(tree, found):
    pats = [(w, why, re.compile(r'(?<![\w.-])' + re.escape(w) + r'(?![\w])', re.I)) for w, why in found.items()]
    hits = []
    for dirpath, dirs, names in os.walk(tree):
        dirs[:] = [d for d in dirs if d not in ('.git', 'node_modules', 'target', 'dist')]
        for n in names:
            p = Path(dirpath) / n
            try:
                text = p.read_bytes().decode('utf-8')
            except Exception:
                continue
            for i, line in enumerate(text.splitlines(), 1):
                for w, why, rx in pats:
                    if rx.search(line):
                        shown = '…' if why.startswith('факт') else w
                        hits.append(f'{p.relative_to(tree)}:{i}: «{shown}» ({why})')
    return hits


def data_files(tree):
    """Файлы записок и памяти агентов (`DATA_FILES`) в дереве сборки."""
    out = []
    for dirpath, _dirs, names in os.walk(tree):
        out += [str((Path(dirpath) / n).relative_to(tree)) for n in names if n in DATA_FILES]
    return sorted(out)


def model_files(tree):
    """Файлы моделей аватаров в дереве сборки (все папки, и node_modules, и dist)."""
    out = []
    for dirpath, _dirs, names in os.walk(tree):
        out += [str((Path(dirpath) / n).relative_to(tree)) for n in names if n.lower().endswith(MODEL_EXT)]
    return sorted(out)


def main():
    if len(sys.argv) < 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    tree = Path(sys.argv[1]).resolve()
    root = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path(__file__).resolve().parents[2]
    models = model_files(tree)
    if models:
        print(f'В сборке файлы моделей аватаров ({len(models)}) — в сборки они не входят:', file=sys.stderr)
        for m in models[:80]:
            print('  ' + m, file=sys.stderr)
        return 1
    data = data_files(tree)
    if data:
        print(f'В сборке файлы записок агентов ({len(data)}) — это личные данные из папки данных:', file=sys.stderr)
        for m in data[:80]:
            print('  ' + m, file=sys.stderr)
        return 1
    found = markers(root)
    hits = scan(tree, found)
    if hits:
        print(f'В сборке личные данные ({len(hits)}):', file=sys.stderr)
        for h in hits[:80]:
            print('  ' + h, file=sys.stderr)
        return 1
    print(f'Личных данных нет (проверено признаков: {len(found)})')
    return 0


if __name__ == '__main__':
    sys.exit(main())
