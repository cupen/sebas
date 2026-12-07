/// 内置风险分类（默认策略的依据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RiskClass {
    ReadOnly,
    Destructive,
}

// ─── bash 只读启发式（design N1「只读 bash 静默」）────────────────────────────
//
// 保守判定：任何拿不准的情况都返回 false（→ ask）。它只决定"要不要弹卡"，
// 真实的写/网络边界由沙箱后端在内核层强制——误判只影响体验，不影响安全。

const READONLY_HEADS: &[&str] = &[
    "ls",
    "cat",
    "head",
    "tail",
    "grep",
    "rg",
    "find",
    "stat",
    "file",
    "du",
    "df",
    "wc",
    "pwd",
    "echo",
    "printf",
    "which",
    "command",
    "type",
    "readlink",
    "basename",
    "dirname",
    "realpath",
    "date",
    "uname",
    "whoami",
    "id",
    "hostname",
    "printenv",
    "sort",
    "uniq",
    "cut",
    "awk",
    "sed",
    "jq",
    "diff",
    "cmp",
    "tree",
    "ps",
    "true",
    "false",
    "test",
    "seq",
    "od",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "cksum",
    "tac",
    "rev",
    "column",
    "paste",
    "join",
    "comm",
    "iconv",
    "man",
    "tldr",
    "help",
];
const GIT_READONLY_SUBS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "branch",
    "tag",
    "remote",
    "rev-parse",
    "describe",
    "ls-files",
    "ls-remote",
    "blame",
    "shortlog",
    "reflog",
    "cat-file",
    "config",
    "help",
    "version",
    "grep",
];
const CARGO_READONLY_SUBS: &[&str] = &[
    "check",
    "test",
    "tree",
    "metadata",
    "locate-project",
    "read-manifest",
    "rustc",
    "--version",
    "yank",
];
/// 作为段首 token 出现即视为破坏面（无论参数）。
pub(crate) const DANGEROUS_HEADS: &[&str] = &[
    "mkfs",
    "mkfs.ext2",
    "mkfs.ext3",
    "mkfs.ext4",
    "mkfs.vfat",
    "dd",
    "shutdown",
    "reboot",
    "poweroff",
    "halt",
    "fdisk",
    "sfdisk",
    "wipefs",
    "sgdisk",
    "parted",
    "sudo",
    "doas",
    "su",
];
/// 全命令字面子串（fork 炸弹 / 整盘覆盖 / 设备直写）。
pub(crate) const DANGEROUS_PATTERNS: &[&str] = &[
    "rm -rf /",
    "rm -fr /",
    ":(){",
    "of=/dev/",
    ">/dev/sd",
    "> /dev/sd",
    ">>/dev/sd",
];

/// 判定 `command` 是否"疑似只读"。按 `; | && ||` 分段，每段首 token 必须在只读
/// 集合内，且段内不得出现写重定向 / 命令替换 / 写倾向 token。
pub fn bash_probably_readonly(command: &str) -> bool {
    let cmd = command.trim();
    if cmd.is_empty() || DANGEROUS_PATTERNS.iter().any(|p| cmd.contains(p)) {
        return false;
    }
    // 全命令级扫描：写重定向 / 命令替换。`>` 仅在 `>&`（fd 复制，如 2>&1）
    // 或 `>/dev/null` 时放行；`>>` 一律拒绝。必须发生在分段前——分段不能拆
    // 在 '&' 上，否则 2>&1 会被拆坏。
    let bytes = cmd.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'>' {
            continue;
        }
        // '>' 后跳过空白再判断：'&'（fd 复制）或 '/dev/null' 放行，其余拒绝。
        let mut j = i + 1;
        while bytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
            j += 1;
        }
        match bytes.get(j).copied() {
            Some(b'&') => {}
            Some(_) if cmd[j..].starts_with("/dev/null") => {}
            _ => return false,
        }
    }
    if cmd.contains(">>") || cmd.contains('`') || cmd.contains("$(") {
        return false;
    }
    // 分段：'&&' 预替换为 ';'；单 '&'（后台）保留在段内不拆。
    cmd.replace("&&", ";")
        .split([';', '|', '\n'])
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
        .all(segment_readonly)
}

fn segment_readonly(seg: &str) -> bool {
    let mut tokens = seg.split_whitespace().peekable();
    let mut head = String::new();
    // 跳过前置环境赋值（FOO=bar cmd → cmd）
    loop {
        match tokens.peek() {
            Some(t) if t.contains('=') && !t.starts_with('-') => head = t.to_string(),
            Some(t) => {
                head = t.to_string();
                tokens.next();
                break;
            }
            None => break,
        }
        tokens.next();
    }
    let head = head.as_str();
    // 取路径基名（/usr/bin/git → git）
    let base = head.rsplit('/').next().unwrap_or(head);
    if DANGEROUS_HEADS.contains(&base) {
        return false;
    }
    let rest: Vec<&str> = tokens.collect();
    let sub = rest.first().copied().unwrap_or("");
    let head_ok = if base == "git" {
        GIT_READONLY_SUBS.contains(&sub)
    } else if base == "cargo" {
        CARGO_READONLY_SUBS.contains(&sub)
    } else if base == "sed" {
        // sed -i 会写文件
        !rest
            .iter()
            .any(|t| *t == "-i" || t.starts_with("--in-place"))
    } else {
        READONLY_HEADS.contains(&base)
    };
    if !head_ok {
        return false;
    }
    // 段内其余 token 不得是写倾向命令（echo git 之类过度保守 → ask，可接受）。
    const WRITE_TOKENS: &[&str] = &[
        "rm",
        "rmdir",
        "mv",
        "cp",
        "dd",
        "chmod",
        "chown",
        "chgrp",
        "kill",
        "pkill",
        "killall",
        "tee",
        "truncate",
        "shred",
        "ln",
        "mkdir",
        "touch",
        "rsync",
        "scp",
        "curl",
        "wget",
        "nc",
        "ssh",
        "apt",
        "apt-get",
        "pacman",
        "dnf",
        "yum",
        "brew",
        "npm",
        "pnpm",
        "yarn",
        "pip",
        "pip3",
        "systemctl",
        "mount",
        "umount",
        "crontab",
        "useradd",
        "usermod",
        "groupadd",
        "passwd",
    ];
    !rest
        .iter()
        .any(|t| WRITE_TOKENS.contains(&t.trim_matches(|c: char| !c.is_alphanumeric() && c != '-')))
}
