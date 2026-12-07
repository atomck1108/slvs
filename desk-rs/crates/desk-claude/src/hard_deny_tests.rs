use std::path::Path;

use serde_json::json;

use super::*;

const HOME: &str = "/home/u";
const PROJECT: &str = "/home/u/proj";

fn check(cmd: &str) -> Option<String> {
    check_command(cmd, Some(Path::new(PROJECT)), Path::new(HOME), Some("u"))
}

#[test]
fn catastrophic_commands_are_denied() {
    let cases = [
        "rm -rf /",
        "rm -rf /*",
        "rm -rf //",
        "rm -rf /.",
        "rm -fr ~",
        "rm -rf ~/",
        "rm -rf ~/*",
        "rm -rf \"$HOME\"",
        "rm -rf ${HOME}/*",
        "rm -rf /home/$USER",
        "rm -r --no-preserve-root /",
        "rm --no-preserve-root -rf /tmp/x",
        "sudo rm -rf --no-preserve-root /",
        "sudo -u root rm -Rf /etc",
        "rm -rf /usr/lib",
        "rm -rf /home",
        "rm -rf /home/other",
        "rm -rf /home/u/../../",
        "rm -rf /boot",
        "rm -rf /c/",
        "cd / && rm -rf *",
        "cd ~ && rm -rf ./*",
        "cd; rm -rf .",
        "bash -c 'rm -rf /'",
        "sh -lc \"sudo rm -rf ~\"",
        "su -c 'rm -rf /var'",
        "env FOO=1 rm -rf /home",
        "timeout 10 nice -n 5 rm -rf /",
        "\\rm -rf /",
        "/bin/rm -rf /",
        "x=1; rm -rf /",
        "git status && rm -rf ~/Документы",
        "rm -rf ~/\"Рабочий стол\"",
        "rm -rf ~/Downloads/*",
        "rm -rf ~/.config",
        "rm -rf ~/.ssh",
        "rm ~/.ssh/*",
        "rm -f ~/.gnupg",
        "rm -rf ~/.local/share/keyrings",
        "shred -u ~/.ssh/*",
        "gio trash ~",
        "trash-put ~/Documents",
        "mv ~ /tmp/x",
        "mv /etc /tmp",
        "mv ~/.ssh ~/ssh.bak",
        "find / -delete",
        "find ~ -type f -delete",
        "find / -exec rm -rf {} +",
        "find ~/.ssh -name '*' -delete",
        "chmod -R 777 /",
        "chown -R nobody ~",
        "sudo chown -R user:user /usr",
        "chmod -R a-x /etc",
        "mkfs.ext4 /dev/sda1",
        "sudo mkfs -t ext4 /dev/nvme0n1p2",
        "mkswap /dev/sdb2",
        "wipefs -a /dev/sda",
        "dd if=/dev/zero of=/dev/sda bs=1M",
        "sudo dd if=x.iso of=/dev/mmcblk0 status=progress",
        "cat /dev/urandom > /dev/sda",
        "cat img >/dev/nvme0n1",
        "echo x | sudo tee /dev/nvme0n1",
        "cp disk.img /dev/sdb",
        "sgdisk --zap-all /dev/sda",
        "parted /dev/sda mklabel gpt",
        "fdisk /dev/sda",
        "blkdiscard /dev/nvme0n1",
        ":(){ :|:& };:",
        "bomb() { bomb | bomb & }; bomb",
        "rsync -a --delete empty/ ~/",
        "eval \"rm -rf /\"",
        "echo / | xargs rm -rf",
        "find / -print0 | xargs -0 rm -rf",
        "echo \"$(rm -rf ~)\"",
        "bash <<EOF\nrm -rf /\nEOF",
        "(echo x) > /dev/sda",
        "{ echo x; } >/dev/sda",
        "rm -rf C:\\",
        "for d in a b; do rm -rf /; done",
        "if true; then sudo rm -rf /usr; fi",
    ];
    for cmd in cases {
        assert!(check(cmd).is_some(), "должна быть запрещена: {cmd:?}");
    }
}

#[test]
fn normal_work_is_not_denied() {
    let cases = [
        "rm -rf target",
        "rm -rf node_modules",
        "rm -rf ./build",
        "rm -rf ./*",
        "rm -rf /tmp/xyz",
        "rm -rf /tmp/*",
        "cd /tmp && rm -rf *",
        "rm ~/Desktop/test.txt",
        "rm -rf ~/\"Рабочий стол\"/garden",
        "rm -rf ~/danang-sessions",
        "rm -rf ~/.cache/uv ~/.cache/yarn",
        "rm -rf ~/.config/slvs/cache/slvs/slvs/tasks/x/target",
        "rm -f /etc/foo.conf",
        "rm ~/.ssh/known_hosts.old",
        "rm -rf /etc/nginx",
        "rm -rf /mnt/okna/old",
        "rm -rf $BUILD_DIR/out",
        "echo \"rm -rf /\"",
        "git commit -m \"forbid rm -rf / forever\"",
        "grep -rn \"rm -rf /\" .",
        "cat > notes.md <<'EOF'\nrm -rf /\nmkfs.ext4 /dev/sda\nEOF",
        "find . -name '*.pyc' -delete",
        "find ~ -name '*.tmp' -delete",
        "find /tmp -type f -delete",
        "chmod -R 755 ./dist",
        "chown -R me ./data",
        "chmod 600 ~/.ssh/id_ed25519",
        "dd if=/dev/zero of=./disk.img bs=1M count=10",
        "dd if=/dev/sda of=backup.img",
        "mkfs.ext4 ./disk.img",
        "wipefs /dev/sda",
        "fdisk -l /dev/sda",
        "parted /dev/sda print",
        "sudo sgdisk -p /dev/nvme0n1",
        "mv ~/old.txt ~/new.txt",
        "mv ~/Downloads/a.zip .",
        "rsync -a --delete src/ dst/",
        "ls /dev/sda > devices.txt",
        "echo hi > /dev/null 2>&1",
        "cargo test 2>&1 | tail -20",
        "bash -c 'rm -rf target'",
        "bash scripts/build.sh",
        "trash-put ./old.log",
        "awk '{print $1}' file",
        "f() { echo hi; }; f",
        "git clean -fdx",
    ];
    for cmd in cases {
        assert_eq!(check(cmd), None, "не должна быть запрещена: {cmd:?}");
    }
}

#[test]
fn relative_paths_need_a_known_cwd() {
    // Без рабочего каталога (или с относительным) относительный путь не угадывается.
    assert_eq!(check_command("rm -rf *", None, Path::new(HOME), None), None);
    assert_eq!(check_command("rm -rf *", Some(Path::new(".")), Path::new(HOME), None), None);
    assert!(check_command("rm -rf *", Some(Path::new(HOME)), Path::new(HOME), None).is_some());
    // Абсолютные — всегда.
    assert!(check_command("rm -rf /", None, Path::new(HOME), None).is_some());
}

#[test]
fn tool_check_looks_at_command_fields_only() {
    let bash = json!({ "command": "rm -rf /", "description": "x" });
    assert!(check_tool("Bash", &bash, None).is_some());
    assert!(check_tool("mcp__shell__run", &bash, None).is_some());
    // У других встроенных инструментов поля command нет или оно не команда оболочки.
    assert_eq!(check_tool("Write", &json!({ "file_path": "/tmp/a", "content": "rm -rf /" }), None), None);
    assert_eq!(check_tool("Bash", &json!({ "command": "ls -la" }), None), None);
}

#[test]
fn hit_names_the_command() {
    let hit = check("sudo rm -rf /").unwrap();
    assert!(hit.contains("rm -rf /"), "{hit}");
    assert_eq!(check(":(){ :|:& };:").as_deref(), Some("fork bomb"));
    assert!(check("dd if=/dev/zero of=/dev/sda").unwrap().starts_with("dd "));
}
