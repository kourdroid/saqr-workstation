//! Evidence-based process grouping and permission verdicts.
//!
//! Grouping explains observed parentage for people to read; it never grants
//! permission. Only the approved executable path list can do that, and every
//! other rule can only take permission away.

use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    pub pid: u32,
    pub born: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub id: Id,
    pub parent: u32,
    pub image: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Host,
    Game,
    Launcher,
    Shell,
    Build,
    Runtime,
    Service,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Link {
    Root,
    Child,
    ParentGone,
    ParentReused,
    Cycle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: Id,
    pub role: Role,
    pub link: Link,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workload {
    pub root: Id,
    pub app: String,
    pub label: String,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Wish {
    Protect,
    Background,
    Finish,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rules {
    apps: BTreeMap<String, Wish>,
    instances: BTreeMap<Id, Wish>,
}

const HEADER: &str = "saqr-rules 1";
const MAX_RULES: usize = 256;
const MAX_PATH_CHARS: usize = 1024;

impl Rules {
    pub fn set_app(&mut self, app: &str, wish: Wish) {
        self.apps.insert(app.to_ascii_lowercase(), wish);
    }

    pub fn clear_app(&mut self, app: &str) {
        self.apps.remove(&app.to_ascii_lowercase());
    }

    pub fn get_app(&self, app: &str) -> Option<Wish> {
        self.apps.get(&app.to_ascii_lowercase()).copied()
    }

    pub fn set_instance(&mut self, root: Id, wish: Wish) {
        self.instances.insert(root, wish);
    }

    pub fn clear_instance(&mut self, root: Id) {
        self.instances.remove(&root);
    }

    pub fn get_instance(&self, root: Id) -> Option<Wish> {
        self.instances.get(&root).copied()
    }

    pub fn encode(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        for (path, wish) in &self.apps {
            out.push_str(wish_word(*wish));
            out.push('\t');
            out.push_str(path);
            out.push('\n');
        }
        out
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut rules = Self::default();
        let mut count = 0usize;
        for line in lines {
            count += 1;
            if count > MAX_RULES {
                return None;
            }
            let (word, path) = line.split_once('\t')?;
            if path.is_empty() || path.contains('\t') || path.chars().count() > MAX_PATH_CHARS {
                return None;
            }
            let key = path.to_ascii_lowercase();
            if rules.apps.contains_key(&key) {
                return None;
            }
            rules.apps.insert(key, wish_from_word(word)?);
        }
        Some(rules)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    Approved,
    NotApproved,
    UnknownIdentity,
    IsGame,
    Protected,
    WantsToFinish,
    InUse,
    RecentlyUsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Verdict {
    pub id: Id,
    pub lower: bool,
    pub reason: Reason,
}

const BOUNDARIES: &[&str] = &[
    "explorer.exe",
    "services.exe",
    "svchost.exe",
    "sihost.exe",
    "userinit.exe",
    "winlogon.exe",
    "wininit.exe",
    "csrss.exe",
    "smss.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
];

const DEV_HOSTS: &[&str] = &[
    "code.exe",
    "cursor.exe",
    "devenv.exe",
    "zed.exe",
    "rustrover64.exe",
    "idea64.exe",
    "webstorm64.exe",
    "pycharm64.exe",
    "studio64.exe",
    "t3 code (beta).exe",
    "t3 code.exe",
    "codex.exe",
    "claude.exe",
];

const TERMINAL_HOSTS: &[&str] = &["windowsterminal.exe", "wezterm-gui.exe", "conhost.exe"];
const SHELL_STEMS: &[&str] = &["cmd", "powershell", "pwsh", "bash", "sh", "wsl", "nu"];
const BUILD_STEMS: &[&str] = &[
    "cargo", "rustc", "cl", "clang", "clang++", "gcc", "g++", "ninja", "msbuild", "cmake",
    "gradle", "link", "tsc",
];
const RUNTIME_STEMS: &[&str] = &[
    "node", "python", "pythonw", "python3", "bun", "deno", "java", "dotnet",
];

fn file_name(image: &str) -> &str {
    image.rsplit(|c| c == '\\' || c == '/').next().unwrap_or("")
}

fn stem_lower(name_lower: &str) -> &str {
    name_lower.strip_suffix(".exe").unwrap_or(name_lower)
}

fn matches_stem(name_lower: &str, stems: &[&str]) -> bool {
    let stem = stem_lower(name_lower);
    stems.iter().any(|candidate| *candidate == stem)
}

fn is_shell_name(name_lower: &str) -> bool {
    matches_stem(name_lower, SHELL_STEMS)
}

fn is_build_name(name_lower: &str) -> bool {
    matches_stem(name_lower, BUILD_STEMS)
}

fn is_runtime_name(name_lower: &str) -> bool {
    matches_stem(name_lower, RUNTIME_STEMS)
}

fn is_shell_or_runtime(name_lower: &str) -> bool {
    is_shell_name(name_lower) || is_runtime_name(name_lower)
}

fn is_boundary_name(name_lower: &str) -> bool {
    BOUNDARIES.contains(&name_lower)
}

fn is_dev_host_name(name_lower: &str) -> bool {
    DEV_HOSTS.contains(&name_lower)
}

fn is_terminal_host_name(name_lower: &str) -> bool {
    TERMINAL_HOSTS.contains(&name_lower)
}

fn is_host_name(name_lower: &str) -> bool {
    is_dev_host_name(name_lower) || is_terminal_host_name(name_lower)
}

fn display_label(name_lower: &str) -> String {
    let mapped = match name_lower {
        "" => "Unknown",
        "code.exe" => "VS Code",
        "cursor.exe" => "Cursor",
        "devenv.exe" => "Visual Studio",
        "zed.exe" => "Zed",
        "rustrover64.exe" => "RustRover",
        "idea64.exe" => "IntelliJ IDEA",
        "webstorm64.exe" => "WebStorm",
        "pycharm64.exe" => "PyCharm",
        "studio64.exe" => "Android Studio",
        "t3 code (beta).exe" | "t3 code.exe" => "T3 Code",
        "codex.exe" => "Codex",
        "claude.exe" => "Claude",
        "windowsterminal.exe" => "Windows Terminal",
        "wezterm-gui.exe" => "WezTerm",
        "conhost.exe" => "Console Host",
        "chrome.exe" => "Google Chrome",
        "msedge.exe" => "Microsoft Edge",
        "firefox.exe" => "Firefox",
        "brave.exe" => "Brave",
        "opera.exe" => "Opera",
        _ => {
            let stem = stem_lower(name_lower);
            return if stem.is_empty() {
                "Unknown".to_string()
            } else {
                stem.to_string()
            };
        }
    };
    mapped.to_string()
}

fn wish_word(wish: Wish) -> &'static str {
    match wish {
        Wish::Protect => "protect",
        Wish::Background => "background",
        Wish::Finish => "finish",
    }
}

fn wish_from_word(word: &str) -> Option<Wish> {
    match word {
        "protect" => Some(Wish::Protect),
        "background" => Some(Wish::Background),
        "finish" => Some(Wish::Finish),
        _ => None,
    }
}

fn nonempty_lower_set(items: &[String]) -> HashSet<String> {
    items
        .iter()
        .filter(|item| !item.is_empty())
        .map(|item| item.to_ascii_lowercase())
        .collect()
}

fn dedup_sorted(procs: &[Proc]) -> Vec<&Proc> {
    let mut refs: Vec<&Proc> = procs.iter().collect();
    refs.sort_by(|a, b| {
        a.id.pid
            .cmp(&b.id.pid)
            .then(a.id.born.cmp(&b.id.born))
            .then(a.parent.cmp(&b.parent))
            .then(a.image.cmp(&b.image))
    });
    let mut unique: Vec<&Proc> = Vec::new();
    for p in refs {
        match unique.last_mut() {
            Some(previous) if previous.id.pid == p.id.pid => *previous = p,
            _ => unique.push(p),
        }
    }
    unique
}

struct Node {
    id: Id,
    parent_pid: u32,
    image_empty: bool,
    path: String,
    name: String,
    name_lower: String,
}

pub fn group(procs: &[Proc], games: &[String]) -> Vec<Workload> {
    let unique = dedup_sorted(procs);
    let n = unique.len();
    let mut nodes: Vec<Node> = Vec::with_capacity(n);
    for p in unique {
        let name = file_name(&p.image).to_string();
        let name_lower = name.to_ascii_lowercase();
        nodes.push(Node {
            id: p.id,
            parent_pid: p.parent,
            image_empty: p.image.is_empty(),
            path: p.image.to_ascii_lowercase(),
            name,
            name_lower,
        });
    }
    if n == 0 {
        return Vec::new();
    }
    let games_lower = nonempty_lower_set(games);

    let mut by_pid: HashMap<u32, usize> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        by_pid.insert(node.id.pid, i);
    }
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut link: Vec<Link> = vec![Link::Root; n];
    let mut child_count = vec![0usize; n];
    for i in 0..n {
        let node = &nodes[i];
        if node.parent_pid == node.id.pid {
            link[i] = Link::Cycle;
            continue;
        }
        let Some(&p) = by_pid.get(&node.parent_pid) else {
            link[i] = Link::ParentGone;
            continue;
        };
        if node.id.born == 0 || nodes[p].id.born == 0 {
            link[i] = Link::ParentGone;
            continue;
        }
        if nodes[p].id.born > node.id.born {
            link[i] = Link::ParentReused;
            continue;
        }
        parent[i] = Some(p);
        child_count[p] += 1;
    }

    // Peeling childless nodes from the child -> parent graph leaves only cycle members.
    let mut queue: Vec<usize> = (0..n).filter(|&i| child_count[i] == 0).collect();
    let mut head = 0usize;
    let mut peeled = vec![false; n];
    while head < queue.len() {
        let i = queue[head];
        head += 1;
        peeled[i] = true;
        if let Some(p) = parent[i] {
            child_count[p] -= 1;
            if child_count[p] == 0 {
                queue.push(p);
            }
        }
    }
    for i in 0..n {
        if !peeled[i] {
            link[i] = Link::Cycle;
            parent[i] = None;
        }
    }

    let mut first_child: Vec<Option<usize>> = vec![None; n];
    let mut next_sibling: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if let Some(p) = parent[i] {
            next_sibling[i] = first_child[p];
            first_child[p] = Some(i);
        }
    }
    let mut order: Vec<usize> = Vec::with_capacity(n);
    for i in 0..n {
        if parent[i].is_none() {
            order.push(i);
        }
    }
    let mut head = 0usize;
    while head < order.len() {
        let i = order[head];
        head += 1;
        let mut child = first_child[i];
        while let Some(c) = child {
            order.push(c);
            child = next_sibling[c];
        }
    }

    let mut is_game = vec![false; n];
    for i in 0..n {
        is_game[i] = !nodes[i].path.is_empty() && games_lower.contains(nodes[i].path.as_str());
    }
    let mut subtree_shell_runtime: Vec<bool> = (0..n)
        .map(|i| is_shell_or_runtime(&nodes[i].name_lower))
        .collect();
    for &i in order.iter().rev() {
        if let Some(p) = parent[i] {
            subtree_shell_runtime[p] |= subtree_shell_runtime[i];
        }
    }

    let mut workload_root = vec![0usize; n];
    let mut job_host: Vec<Option<usize>> = vec![None; n];
    let mut is_dev_host_process = vec![false; n];
    let mut strict_dev_host_ancestor = vec![false; n];
    // Editors run terminals from helper copies of themselves, so those copies count as the host.
    let mut host_core = vec![false; n];
    for &i in &order {
        let own_dev_host = !is_game[i] && is_dev_host_name(&nodes[i].name_lower);
        is_dev_host_process[i] = own_dev_host;
        let Some(p) = parent[i] else {
            workload_root[i] = i;
            host_core[i] = own_dev_host;
            continue;
        };
        strict_dev_host_ancestor[i] = is_dev_host_process[p] || strict_dev_host_ancestor[p];
        let active_host_i = own_dev_host && !strict_dev_host_ancestor[i];
        host_core[i] = active_host_i || host_core[p] && nodes[i].path == nodes[p].path;
        let parent_boundary = is_boundary_name(&nodes[p].name_lower);
        let terminal_shell =
            is_terminal_host_name(&nodes[p].name_lower) && is_shell_name(&nodes[i].name_lower);
        let terminal_root = matches!(
            nodes[i].name_lower.as_str(),
            "windowsterminal.exe" | "wezterm-gui.exe"
        );
        let force_cut =
            parent_boundary || is_game[i] || terminal_shell || terminal_root || active_host_i;
        let host_job = host_core[p] && !host_core[i] && subtree_shell_runtime[i];
        if force_cut || host_job {
            workload_root[i] = i;
            link[i] = Link::Root;
            if !force_cut {
                job_host[i] = Some(p);
            }
        } else {
            workload_root[i] = workload_root[p];
            link[i] = Link::Child;
        }
    }

    let mut root_indices: Vec<usize> = (0..n).filter(|&i| workload_root[i] == i).collect();
    root_indices.sort_by_key(|&i| nodes[i].id);
    let mut is_launcher = vec![false; n];
    for &r in &root_indices {
        let mut child = first_child[r];
        while let Some(c) = child {
            if !is_game[r] && is_game[c] {
                is_launcher[r] = true;
                break;
            }
            child = next_sibling[c];
        }
    }

    let mut root_member_counts = vec![0usize; n];
    for &root in &workload_root {
        root_member_counts[root] += 1;
    }
    let mut members_by_root: Vec<Vec<Member>> = (0..n)
        .map(|i| {
            if workload_root[i] == i {
                Vec::with_capacity(root_member_counts[i])
            } else {
                Vec::new()
            }
        })
        .collect();
    for i in 0..n {
        let role = if nodes[i].image_empty {
            Role::Unknown
        } else if is_game[i] {
            Role::Game
        } else if is_launcher[i] {
            Role::Launcher
        } else if is_host_name(&nodes[i].name_lower) {
            Role::Host
        } else if is_shell_name(&nodes[i].name_lower) {
            Role::Shell
        } else if is_build_name(&nodes[i].name_lower) {
            Role::Build
        } else if is_runtime_name(&nodes[i].name_lower) {
            Role::Runtime
        } else if parent[i]
            .is_some_and(|p| matches!(nodes[p].name_lower.as_str(), "services.exe" | "svchost.exe"))
        {
            Role::Service
        } else {
            Role::Other
        };
        let root = workload_root[i];
        let member = Member {
            id: nodes[i].id,
            role,
            link: link[i],
            name: std::mem::take(&mut nodes[i].name),
        };
        members_by_root[root].push(member);
    }

    let mut workloads = Vec::with_capacity(root_indices.len());
    for &r in &root_indices {
        let label = match job_host[r] {
            Some(host) => format!("{} job", display_label(&nodes[host].name_lower)),
            None => display_label(&nodes[r].name_lower),
        };
        workloads.push(Workload {
            root: nodes[r].id,
            app: nodes[r].path.clone(),
            label,
            members: std::mem::take(&mut members_by_root[r]),
        });
    }
    workloads
}

pub fn verdicts(
    workloads: &[Workload],
    procs: &[Proc],
    rules: &Rules,
    approved: &[String],
    games: &[String],
    front: Option<Id>,
    recent: &[Id],
) -> Vec<Verdict> {
    let unique = dedup_sorted(procs);
    if unique.is_empty() {
        return Vec::new();
    }
    let approved_lower = nonempty_lower_set(approved);
    let games_lower = nonempty_lower_set(games);
    let mut workload_of: HashMap<Id, usize> = HashMap::new();
    for (wi, workload) in workloads.iter().enumerate() {
        for member in &workload.members {
            workload_of.entry(member.id).or_insert(wi);
        }
    }
    let mut has_front = vec![false; workloads.len()];
    let mut front_located = false;
    if let Some(fid) = front
        && let Some(&wi) = workload_of.get(&fid)
    {
        has_front[wi] = true;
        front_located = true;
    }
    let mut has_recent = vec![false; workloads.len()];
    for rid in recent {
        if let Some(&wi) = workload_of.get(rid) {
            has_recent[wi] = true;
        }
    }
    let mut root_is_game = Vec::with_capacity(workloads.len());
    let mut wishes = Vec::with_capacity(workloads.len());
    for workload in workloads {
        let app = workload.app.to_ascii_lowercase();
        root_is_game.push(!app.is_empty() && games_lower.contains(app.as_str()));
        wishes.push(
            rules
                .get_instance(workload.root)
                .or_else(|| rules.apps.get(&app).copied()),
        );
    }

    let mut out = Vec::with_capacity(unique.len());
    for p in unique {
        let id = p.id;
        let make = |reason: Reason| Verdict {
            id,
            lower: reason == Reason::Approved,
            reason,
        };
        if p.image.is_empty() || p.id.born == 0 {
            out.push(make(Reason::UnknownIdentity));
            continue;
        }
        let image_path = p.image.to_ascii_lowercase();
        let Some(wi) = workload_of.get(&id).copied() else {
            out.push(make(Reason::UnknownIdentity));
            continue;
        };
        let image_is_game = games_lower.contains(image_path.as_str());
        if image_is_game || root_is_game[wi] {
            out.push(make(Reason::IsGame));
            continue;
        }
        if !approved_lower.contains(image_path.as_str()) {
            out.push(make(Reason::NotApproved));
            continue;
        }
        let front_unknown = front.is_some() && !front_located;
        out.push(make(match wishes[wi] {
            Some(Wish::Protect) => Reason::Protected,
            Some(Wish::Finish) => Reason::WantsToFinish,
            _ if front_unknown => Reason::InUse,
            Some(Wish::Background) => Reason::Approved,
            None if has_front[wi] => Reason::InUse,
            None if has_recent[wi] => Reason::RecentlyUsed,
            None => Reason::Approved,
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    const CODE: &str = r"C:\Users\Mehdi\AppData\Local\Programs\Microsoft VS Code\Code.exe";
    const PWSH: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    const CMD: &str = r"C:\Windows\System32\cmd.exe";
    const NODE: &str = r"C:\Program Files\nodejs\node.exe";
    const CODEX: &str = r"C:\Users\Mehdi\AppData\Local\Programs\codex\codex.exe";
    const CRASHPAD: &str = r"C:\Program Files\Microsoft VS Code\bin\crashpad_handler.exe";
    const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    const STEAM: &str = r"C:\Program Files (x86)\Steam\steam.exe";
    const STEAM_HELPER: &str = r"C:\Program Files (x86)\Steam\bin\steamwebhelper.exe";
    const GAME: &str = r"D:\Games\Wuthering Waves\Client-Win64-Shipping.exe";
    const OVERLAY: &str = r"C:\Program Files\NVIDIA Corporation\NVIDIA app\overlay\NvOverlay.exe";
    const CARGO: &str = r"C:\Tools\build\cargo.exe";

    fn id(pid: u32, born: u64) -> Id {
        Id { pid, born }
    }

    fn proc(pid: u32, born: u64, parent: u32, image: &str) -> Proc {
        Proc {
            id: id(pid, born),
            parent,
            image: image.to_string(),
        }
    }

    fn pids(w: &Workload) -> Vec<u32> {
        w.members.iter().map(|m| m.id.pid).collect()
    }

    fn at<'a>(ws: &'a [Workload], root: Id) -> &'a Workload {
        ws.iter().find(|w| w.root == root).expect("workload root")
    }

    fn verdict(vs: &[Verdict], pid: u32) -> Verdict {
        *vs.iter().find(|v| v.id.pid == pid).expect("verdict pid")
    }

    fn lower_ids(vs: &[Verdict]) -> BTreeSet<Id> {
        vs.iter().filter(|v| v.lower).map(|v| v.id).collect()
    }

    fn lcg_shuffle<T>(items: &mut [T], seed: u64) {
        let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
        for i in (1..items.len()).rev() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let j = ((state >> 33) as usize) % (i + 1);
            items.swap(i, j);
        }
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn below(&mut self, n: u32) -> u32 {
            (self.next() % n as u64) as u32
        }
    }

    #[test]
    fn two_projects_in_one_editor_are_separate_and_protected_independently() {
        let ps = vec![
            proc(100, 1000, 9999, CODE),
            proc(101, 1010, 100, CODE),
            proc(102, 1011, 100, CODE),
            proc(103, 1050, 100, CRASHPAD),
            proc(110, 1100, 100, PWSH),
            proc(111, 1110, 110, NODE),
            proc(112, 1120, 111, CODEX),
            proc(113, 1130, 112, NODE),
            proc(120, 1200, 100, CMD),
            proc(121, 1210, 120, NODE),
            proc(130, 1300, 100, NODE),
        ];
        let ws = group(&ps, &[]);
        let expected_roots = [id(100, 1000), id(110, 1100), id(120, 1200), id(130, 1300)];
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            expected_roots
        );

        let host = at(&ws, id(100, 1000));
        assert_eq!(host.app, CODE.to_ascii_lowercase());
        assert_eq!(host.label, "VS Code");
        assert_eq!(pids(host), vec![100, 101, 102, 103]);
        assert_eq!(host.members[0].role, Role::Host);
        assert_eq!(host.members[0].link, Link::ParentGone);
        assert_eq!(host.members[0].name, "Code.exe");
        assert_eq!(host.members[1].role, Role::Host);
        assert_eq!(host.members[1].link, Link::Child);
        assert_eq!(host.members[3].role, Role::Other);
        assert_eq!(host.members[3].link, Link::Child);

        let first = at(&ws, id(110, 1100));
        assert_eq!(first.label, "VS Code job");
        assert_eq!(pids(first), vec![110, 111, 112, 113]);
        assert_eq!(first.members[0].role, Role::Shell);
        assert_eq!(first.members[0].link, Link::Root);
        assert_eq!(first.members[0].name, "powershell.exe");
        assert_eq!(first.members[1].role, Role::Runtime);
        assert_eq!(first.members[1].link, Link::Child);
        assert_eq!(first.members[2].role, Role::Host);
        assert_eq!(first.members[2].link, Link::Child);
        assert_eq!(first.members[3].role, Role::Runtime);
        assert_eq!(first.members[3].link, Link::Child);

        let second = at(&ws, id(120, 1200));
        assert_eq!(second.label, "VS Code job");
        assert_eq!(pids(second), vec![120, 121]);
        assert_eq!(second.members[0].role, Role::Shell);
        assert_eq!(second.members[0].link, Link::Root);
        assert_eq!(second.members[1].link, Link::Child);

        let direct = at(&ws, id(130, 1300));
        assert_eq!(direct.label, "VS Code job");
        assert_eq!(pids(direct), vec![130]);
        assert_eq!(direct.members[0].role, Role::Runtime);
        assert_eq!(direct.members[0].link, Link::Root);

        let approved: Vec<String> = [CODE, PWSH, CMD, NODE, CODEX, CRASHPAD]
            .iter()
            .map(|p| p.to_ascii_uppercase())
            .collect();
        let mut rules = Rules::default();
        rules.set_instance(id(110, 1100), Wish::Protect);
        let vs = verdicts(&ws, &ps, &rules, &approved, &[], None, &[]);
        assert_eq!(vs.len(), ps.len());
        for (pid, born) in [(110, 1100), (111, 1110), (112, 1120), (113, 1130)] {
            assert_eq!(
                verdict(&vs, pid),
                Verdict {
                    id: id(pid, born),
                    lower: false,
                    reason: Reason::Protected,
                }
            );
        }
        for pid in [120, 121, 130] {
            let v = verdict(&vs, pid);
            assert!(v.lower);
            assert_eq!(v.reason, Reason::Approved);
        }
        let host_v = verdict(&vs, 100);
        assert!(host_v.lower);
        assert_eq!(host_v.reason, Reason::Approved);

        let mut app_rules = Rules::default();
        app_rules.set_app(CMD, Wish::Protect);
        let app_vs = verdicts(&ws, &ps, &app_rules, &approved, &[], None, &[]);
        for pid in [120, 121] {
            assert_eq!(verdict(&app_vs, pid).reason, Reason::Protected);
            assert!(!verdict(&app_vs, pid).lower);
        }
        assert!(verdict(&app_vs, 130).lower);
        assert!(verdict(&app_vs, 110).lower);
    }

    #[test]
    fn projects_under_an_editor_helper_process_stay_separate() {
        let ps = vec![
            proc(100, 1000, 9999, CODE),
            proc(101, 1010, 100, CODE),
            proc(102, 1020, 101, CODE),
            proc(110, 1100, 102, PWSH),
            proc(111, 1110, 110, NODE),
            proc(120, 1200, 102, PWSH),
            proc(121, 1210, 120, NODE),
        ];
        let ws = group(&ps, &[]);
        let groups: Vec<_> = ws.iter().map(|w| (w.label.as_str(), pids(w))).collect();
        assert_eq!(
            groups,
            [
                ("VS Code", vec![100, 101, 102]),
                ("VS Code job", vec![110, 111]),
                ("VS Code job", vec![120, 121]),
            ]
        );
        let mut rules = Rules::default();
        rules.set_instance(id(110, 1100), Wish::Protect);
        let front = Some(id(100, 1000));
        let vs = verdicts(&ws, &ps, &rules, &[NODE.to_string()], &[], front, &[]);
        assert_eq!(lower_ids(&vs), BTreeSet::from([id(121, 1210)]));
    }

    #[test]
    fn uncertainty_beats_a_background_wish() {
        let ps = vec![proc(10, 100, 9999, PWSH), proc(11, 110, 10, NODE)];
        let ws = group(&ps, &[]);
        let mut rules = Rules::default();
        rules.set_instance(id(10, 100), Wish::Background);
        let judge = |ws: &[Workload], front| {
            verdict(
                &verdicts(ws, &ps, &rules, &[NODE.to_string()], &[], front, &[]),
                11,
            )
            .reason
        };
        assert_eq!(judge(&ws, Some(id(10, 100))), Reason::Approved);
        assert_eq!(judge(&ws, Some(id(77, 1))), Reason::InUse);
        assert_eq!(judge(&[], None), Reason::UnknownIdentity);
    }

    #[test]
    fn browser_with_thirty_renderers_is_one_workload() {
        let mut ps = vec![proc(200, 5000, 4, CHROME)];
        for i in 1..=30u32 {
            ps.push(proc(200 + i, 5000 + i as u64, 200, CHROME));
        }
        ps.push(proc(
            231,
            5100,
            201,
            r"C:\Program Files\Google\Chrome\Application\chrome_proxy.exe",
        ));
        let ws = group(&ps, &[]);
        assert_eq!(ws.len(), 1);
        let w = &ws[0];
        assert_eq!(w.root, id(200, 5000));
        assert_eq!(w.app, CHROME.to_ascii_lowercase());
        assert_eq!(w.label, "Google Chrome");
        assert_eq!(w.members.len(), 32);
        assert_eq!(pids(w), (200..=231).collect::<Vec<_>>());
        assert_eq!(w.members[0].link, Link::ParentGone);
        assert!(w.members[1..].iter().all(|m| m.link == Link::Child));
        assert!(w.members.iter().all(|m| m.role == Role::Other));
    }

    #[test]
    fn launcher_game_and_overlay_helper_keep_game_alone_and_unlowerable() {
        let ps = vec![
            proc(300, 1000, 4, STEAM),
            proc(301, 2000, 300, GAME),
            proc(302, 2100, 301, OVERLAY),
            proc(303, 1500, 300, STEAM_HELPER),
        ];
        let games = vec![GAME.to_ascii_uppercase()];
        let ws = group(&ps, &games);
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            vec![id(300, 1000), id(301, 2000)]
        );

        let launcher = at(&ws, id(300, 1000));
        assert_eq!(launcher.label, "steam");
        assert_eq!(launcher.app, STEAM.to_ascii_lowercase());
        assert_eq!(pids(launcher), vec![300, 303]);
        assert_eq!(launcher.members[0].role, Role::Launcher);
        assert_eq!(launcher.members[0].link, Link::ParentGone);
        assert_eq!(launcher.members[1].role, Role::Other);
        assert_eq!(launcher.members[1].link, Link::Child);

        let game = at(&ws, id(301, 2000));
        assert_eq!(game.app, GAME.to_ascii_lowercase());
        assert_eq!(pids(game), vec![301, 302]);
        assert_eq!(game.members[0].role, Role::Game);
        assert_eq!(game.members[0].link, Link::Root);
        assert_eq!(game.members[0].name, "Client-Win64-Shipping.exe");
        assert_eq!(game.members[1].role, Role::Other);
        assert_eq!(game.members[1].link, Link::Child);

        let approved: Vec<String> = [STEAM, STEAM_HELPER, GAME, OVERLAY]
            .iter()
            .map(|p| p.to_ascii_uppercase())
            .collect();
        let vs = verdicts(&ws, &ps, &Rules::default(), &approved, &games, None, &[]);
        for pid in [300, 303] {
            assert!(verdict(&vs, pid).lower);
            assert_eq!(verdict(&vs, pid).reason, Reason::Approved);
        }
        for pid in [301, 302] {
            assert_eq!(verdict(&vs, pid).reason, Reason::IsGame);
            assert!(!verdict(&vs, pid).lower);
        }
    }

    #[test]
    fn restarted_worker_does_not_inherit_the_old_instance_wish() {
        let old_ps = vec![proc(401, 6000, 9999, NODE)];
        let old_ws = group(&old_ps, &[]);
        assert_eq!(old_ws[0].root, id(401, 6000));
        let mut rules = Rules::default();
        rules.set_instance(id(401, 6000), Wish::Protect);
        let approved = vec![NODE.to_string()];
        let old_vs = verdicts(&old_ws, &old_ps, &rules, &approved, &[], None, &[]);
        assert_eq!(verdict(&old_vs, 401).reason, Reason::Protected);

        let new_ps = vec![proc(401, 7000, 9999, NODE)];
        let new_ws = group(&new_ps, &[]);
        assert_eq!(new_ws[0].root, id(401, 7000));
        let stale_recent = vec![id(401, 6000)];
        let new_vs = verdicts(
            &new_ws,
            &new_ps,
            &rules,
            &approved,
            &[],
            None,
            &stale_recent,
        );
        assert_eq!(
            verdict(&new_vs, 401),
            Verdict {
                id: id(401, 7000),
                lower: true,
                reason: Reason::Approved,
            }
        );

        rules.set_app(NODE, Wish::Protect);
        let app_vs = verdicts(&new_ws, &new_ps, &rules, &approved, &[], None, &[]);
        assert_eq!(verdict(&app_vs, 401).reason, Reason::Protected);
        assert!(!verdict(&app_vs, 401).lower);

        rules.set_instance(id(401, 7000), Wish::Background);
        let bg_vs = verdicts(
            &new_ws,
            &new_ps,
            &rules,
            &approved,
            &[],
            Some(id(401, 7000)),
            &[],
        );
        assert!(verdict(&bg_vs, 401).lower);
        assert_eq!(verdict(&bg_vs, 401).reason, Reason::Approved);

        rules.clear_instance(id(401, 7000));
        assert_eq!(rules.get_instance(id(401, 7000)), None);
        let fallback_vs = verdicts(&new_ws, &new_ps, &rules, &approved, &[], None, &[]);
        assert_eq!(verdict(&fallback_vs, 401).reason, Reason::Protected);
    }

    #[test]
    fn denied_process_and_unknown_born_are_never_lowerable_and_never_link() {
        let ps = vec![
            proc(500, 5000, 9999, ""),
            proc(510, 0, 9999, NODE),
            proc(511, 20, 510, NODE),
        ];
        let ws = group(&ps, &[]);
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            vec![id(500, 5000), id(510, 0), id(511, 20)]
        );
        let denied = at(&ws, id(500, 5000));
        assert_eq!(denied.app, "");
        assert_eq!(denied.label, "Unknown");
        assert_eq!(denied.members[0].role, Role::Unknown);
        assert_eq!(denied.members[0].link, Link::ParentGone);
        assert_eq!(denied.members[0].name, "");
        assert_eq!(pids(denied), vec![500]);

        let unknown_born = at(&ws, id(510, 0));
        assert_eq!(pids(unknown_born), vec![510]);
        assert_eq!(unknown_born.members[0].link, Link::ParentGone);
        let child = at(&ws, id(511, 20));
        assert_eq!(pids(child), vec![511]);
        assert_eq!(child.members[0].link, Link::ParentGone);

        let approved = vec![NODE.to_string(), String::new()];
        let vs = verdicts(&ws, &ps, &Rules::default(), &approved, &[], None, &[]);
        for pid in [500, 510] {
            assert_eq!(verdict(&vs, pid).reason, Reason::UnknownIdentity);
            assert!(!verdict(&vs, pid).lower);
        }
        assert_eq!(verdict(&vs, 511).reason, Reason::Approved);
        assert!(verdict(&vs, 511).lower);
    }

    #[test]
    fn pid_reuse_self_parent_and_short_cycles_are_classified() {
        let ps = vec![
            proc(600, 2000, 9999, r"C:\Reused\parent.exe"),
            proc(601, 1000, 600, r"C:\Reused\child.exe"),
            proc(602, 1500, 601, r"C:\Reused\grandchild.exe"),
            proc(610, 1000, 610, r"C:\Reused\self.exe"),
            proc(620, 1000, 621, r"C:\Reused\two-a.exe"),
            proc(621, 1000, 620, r"C:\Reused\two-b.exe"),
            proc(622, 1100, 620, r"C:\Reused\tail.exe"),
        ];
        let ws = group(&ps, &[]);
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            vec![
                id(600, 2000),
                id(601, 1000),
                id(610, 1000),
                id(620, 1000),
                id(621, 1000)
            ]
        );

        let reused_parent = at(&ws, id(600, 2000));
        assert_eq!(pids(reused_parent), vec![600]);
        assert_eq!(reused_parent.members[0].link, Link::ParentGone);

        let reused_child = at(&ws, id(601, 1000));
        assert_eq!(pids(reused_child), vec![601, 602]);
        assert_eq!(reused_child.members[0].link, Link::ParentReused);
        assert_eq!(reused_child.members[1].link, Link::Child);

        let self_parent = at(&ws, id(610, 1000));
        assert_eq!(pids(self_parent), vec![610]);
        assert_eq!(self_parent.members[0].link, Link::Cycle);

        let cycle_a = at(&ws, id(620, 1000));
        assert_eq!(pids(cycle_a), vec![620, 622]);
        assert_eq!(cycle_a.members[0].link, Link::Cycle);
        assert_eq!(cycle_a.members[1].link, Link::Child);

        let cycle_b = at(&ws, id(621, 1000));
        assert_eq!(pids(cycle_b), vec![621]);
        assert_eq!(cycle_b.members[0].link, Link::Cycle);
    }

    #[test]
    fn long_cycle_does_not_hang_or_recurse() {
        let n = 5000u32;
        let base = 10_000u32;
        let ps: Vec<Proc> = (0..n)
            .map(|i| {
                let parent = base + (i + 1) % n;
                proc(base + i, 1000, parent, r"C:\Cycle\worker.exe")
            })
            .collect();
        let ws = group(&ps, &[]);
        assert_eq!(ws.len(), n as usize);
        assert!(ws.iter().all(|w| w.members.len() == 1));
        assert!(ws.iter().all(|w| w.members[0].link == Link::Cycle));
        assert!(ws.iter().all(|w| w.members[0].role == Role::Other));
        assert!(
            ws.iter()
                .all(|w| w.root == w.members[0].id && w.app == r"c:\cycle\worker.exe")
        );
    }

    #[test]
    fn twenty_thousand_deep_chain_is_iterative() {
        let n = 20_000u32;
        let base = 100_000u32;
        let first_born = 1_000_000u64;
        let ps: Vec<Proc> = (0..n)
            .map(|i| {
                let pid = base + i;
                let parent = if i == 0 { 0 } else { pid - 1 };
                proc(pid, first_born + i as u64, parent, r"C:\Chain\worker.exe")
            })
            .collect();
        let ws = group(&ps, &[]);
        assert_eq!(ws.len(), 1);
        let w = &ws[0];
        assert_eq!(w.root, id(base, first_born));
        assert_eq!(w.members.len(), n as usize);
        assert_eq!(w.members[0].link, Link::ParentGone);
        assert!(w.members[1..].iter().all(|m| m.link == Link::Child));
        assert!(
            w.members
                .iter()
                .enumerate()
                .all(|(i, m)| m.id == id(base + i as u32, first_born + i as u64))
        );
        assert!(w.members.iter().all(|m| m.role == Role::Other));
        assert_eq!(w.label, "worker");
        assert_eq!(w.app, r"c:\chain\worker.exe");
    }

    #[test]
    fn shuffled_input_gives_identical_workloads_and_verdicts() {
        let explorer = r"C:\Windows\explorer.exe";
        let wt = r"C:\Program Files\Windows Terminal\WindowsTerminal.exe";
        let ps = vec![
            proc(1000, 100, 4, explorer),
            proc(1001, 110, 1000, CHROME),
            proc(1002, 120, 1001, CHROME),
            proc(1003, 130, 1001, CARGO),
            proc(1010, 200, 4, wt),
            proc(1011, 210, 1010, PWSH),
            proc(1012, 220, 1011, NODE),
            proc(1013, 230, 1010, CMD),
            proc(1014, 240, 1013, CARGO),
            proc(1020, 300, 4, STEAM),
            proc(1021, 310, 1020, GAME),
            proc(1022, 320, 1021, OVERLAY),
            proc(1023, 305, 1020, STEAM_HELPER),
            proc(1030, 400, 4, CODE),
            proc(1031, 420, 1030, NODE),
            proc(1031, 410, 1030, NODE),
            proc(1032, 430, 1030, PWSH),
            proc(1033, 440, 1030, CARGO),
            proc(1001, 105, 4, explorer),
        ];
        let games = vec![GAME.to_string()];
        let approved: Vec<String> = [
            explorer,
            CHROME,
            CARGO,
            wt,
            PWSH,
            NODE,
            CMD,
            STEAM,
            GAME,
            OVERLAY,
            STEAM_HELPER,
            CODE,
        ]
        .iter()
        .map(|p| p.to_ascii_uppercase())
        .collect();
        let mut rules = Rules::default();
        rules.set_instance(id(1011, 210), Wish::Finish);
        rules.set_app(CODE, Wish::Background);
        let front = Some(id(1002, 120));
        let recent = vec![id(1031, 420), id(1021, 310)];

        let base_ws = group(&ps, &games);
        let base_vs = verdicts(&base_ws, &ps, &rules, &approved, &games, front, &recent);
        assert_eq!(base_vs.len(), 17);
        assert_eq!(lower_ids(&base_vs).len(), 9);

        for seed in 1..=8u64 {
            let mut shuffled = ps.clone();
            lcg_shuffle(&mut shuffled, seed);
            assert_ne!(
                shuffled.iter().map(|p| p.id).collect::<Vec<_>>(),
                ps.iter().map(|p| p.id).collect::<Vec<_>>()
            );
            let ws = group(&shuffled, &games);
            assert_eq!(ws, base_ws);
            let vs = verdicts(&ws, &shuffled, &rules, &approved, &games, front, &recent);
            assert_eq!(vs, base_vs);
        }
    }

    #[test]
    fn random_forests_are_partitioned_and_permission_is_monotone() {
        const IMAGES: &[&str] = &[
            "",
            r"C:\Windows\explorer.exe",
            r"C:\Windows\System32\services.exe",
            r"C:\Windows\System32\svchost.exe",
            r"C:\Program Files\Windows Terminal\WindowsTerminal.exe",
            NODE,
            r"C:\Program Files\Git\bin\bash.exe",
            CODE,
            CHROME,
            GAME,
            OVERLAY,
            CARGO,
        ];
        let games = vec![GAME.to_ascii_uppercase()];
        let game_lower = GAME.to_ascii_lowercase();
        let approved: Vec<String> = [
            r"C:\Program Files\Windows Terminal\WindowsTerminal.exe",
            NODE,
            r"C:\Program Files\Git\bin\bash.exe",
            CODE,
            CHROME,
            GAME,
            CARGO,
            r"C:\Windows\System32\svchost.exe",
        ]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if i % 2 == 0 {
                p.to_ascii_uppercase()
            } else {
                p.to_string()
            }
        })
        .collect();
        let approved_lower: BTreeSet<String> =
            approved.iter().map(|p| p.to_ascii_lowercase()).collect();
        let mut base_rules = Rules::default();
        base_rules.set_app(NODE, Wish::Background);
        let born_choices = [0u64, 10, 20, 30, 40, 50, 60, 70, 80];

        for seed in 1..=200u64 {
            let mut rng = Rng(seed.wrapping_mul(0x1234_5678_9abc_def1) ^ 0xfeed_face);
            let count = 1 + rng.below(18) as usize;
            let mut ps = Vec::with_capacity(count);
            for _ in 0..count {
                let pid = 1 + rng.below(24);
                let born = born_choices[rng.below(born_choices.len() as u32) as usize];
                let parent = rng.below(26);
                let image = IMAGES[rng.below(IMAGES.len() as u32) as usize];
                ps.push(proc(pid, born, parent, image));
            }

            let ws = group(&ps, &games);
            let mut expected: BTreeMap<u32, u64> = BTreeMap::new();
            for p in &ps {
                expected
                    .entry(p.id.pid)
                    .and_modify(|b| *b = (*b).max(p.id.born))
                    .or_insert(p.id.born);
            }
            let mut seen: BTreeSet<u32> = BTreeSet::new();
            let mut prev_root: Option<Id> = None;
            for w in &ws {
                assert!(!w.members.is_empty(), "seed {seed}");
                if let Some(prev) = prev_root {
                    assert!(prev < w.root, "seed {seed}");
                }
                prev_root = Some(w.root);
                assert!(
                    w.members.windows(2).all(|pair| pair[0].id < pair[1].id),
                    "seed {seed}"
                );
                assert!(w.members.iter().any(|m| m.id == w.root), "seed {seed}");
                for m in &w.members {
                    assert!(seen.insert(m.id.pid), "seed {seed}");
                    assert_eq!(Some(&m.id.born), expected.get(&m.id.pid), "seed {seed}");
                }
            }
            assert_eq!(seen.len(), expected.len(), "seed {seed}");

            let vs = verdicts(&ws, &ps, &base_rules, &approved, &games, None, &[]);
            assert_eq!(vs.len(), expected.len(), "seed {seed}");
            let source: BTreeMap<Id, &Proc> =
                dedup_sorted(&ps).into_iter().map(|p| (p.id, p)).collect();
            let mut prev_id: Option<Id> = None;
            let mut base_lower: BTreeSet<Id> = BTreeSet::new();
            for v in &vs {
                if let Some(prev) = prev_id {
                    assert!(prev < v.id, "seed {seed}");
                }
                prev_id = Some(v.id);
                assert_eq!(v.lower, v.reason == Reason::Approved, "seed {seed}");
                if v.lower {
                    let p = source.get(&v.id).expect("source proc");
                    assert!(!p.image.is_empty(), "seed {seed}");
                    assert!(
                        approved_lower.contains(&p.image.to_ascii_lowercase()),
                        "seed {seed}"
                    );
                    assert_ne!(p.image.to_ascii_lowercase(), game_lower, "seed {seed}");
                    base_lower.insert(v.id);
                }
            }

            for w in &ws {
                for wish in [Wish::Protect, Wish::Finish] {
                    let mut by_instance = base_rules.clone();
                    by_instance.set_instance(w.root, wish);
                    let nv = verdicts(&ws, &ps, &by_instance, &approved, &games, None, &[]);
                    assert!(
                        lower_ids(&nv).is_subset(&base_lower),
                        "instance wish seed {seed}"
                    );
                    let mut by_app = base_rules.clone();
                    by_app.set_app(&w.app, wish);
                    let nv = verdicts(&ws, &ps, &by_app, &approved, &games, None, &[]);
                    assert!(
                        lower_ids(&nv).is_subset(&base_lower),
                        "app wish seed {seed}"
                    );
                }
            }
        }
    }

    #[test]
    fn rules_round_trip_and_reject_every_malformed_shape() {
        let mut rules = Rules::default();
        assert_eq!(rules.get_app(r"C:\Apps\Zed.exe"), None);
        assert_eq!(rules.get_instance(id(7, 70)), None);
        rules.set_app(r"C:\Apps\Zed.EXE", Wish::Protect);
        rules.set_app(r"C:\Apps\Alpha.exe", Wish::Finish);
        rules.set_app(r"C:\Apps\Mid.exe", Wish::Background);
        assert_eq!(rules.get_app(r"C:\Apps\Zed.exe"), Some(Wish::Protect));
        assert_eq!(
            rules.get_app(&r"C:\Apps\Zed.exe".to_ascii_lowercase()),
            Some(Wish::Protect)
        );
        rules.set_instance(id(7, 70), Wish::Finish);
        assert_eq!(rules.get_instance(id(7, 70)), Some(Wish::Finish));
        rules.clear_app(r"C:\Apps\Mid.EXE");
        assert_eq!(rules.get_app(r"C:\Apps\Mid.exe"), None);
        let encoded = rules.encode();
        assert_eq!(
            encoded,
            "saqr-rules 1\nfinish\tc:\\apps\\alpha.exe\nprotect\tc:\\apps\\zed.exe\n"
        );
        rules.clear_instance(id(7, 70));
        assert_eq!(rules.get_instance(id(7, 70)), None);
        assert_eq!(rules.encode(), encoded);
        let parsed = Rules::parse(&encoded).expect("round trip");
        assert_eq!(parsed, rules);
        assert_eq!(parsed.get_instance(id(7, 70)), None);
        assert_eq!(parsed.get_app(r"C:\Apps\Alpha.exe"), Some(Wish::Finish));
        let crlf = Rules::parse(&encoded.replace('\n', "\r\n")).expect("crlf");
        assert_eq!(crlf, rules);

        rules.set_app(r"C:\Apps\Mid.exe", Wish::Background);
        rules.set_app(r"C:\Apps\Mid.exe", Wish::Finish);
        assert_eq!(rules.get_app(r"C:\Apps\Mid.exe"), Some(Wish::Finish));

        let empty = Rules::default();
        assert_eq!(Rules::parse(&empty.encode()), Some(empty));
        assert_eq!(Rules::parse("saqr-rules 1"), Some(Rules::default()));

        let bad = [
            "",
            "saqr-rules 2\nprotect\tC:\\a\n",
            "saqr-rules 1 extra\n",
            "junk",
            "\nsaqr-rules 1\n",
            "saqr-rules 1\nhello\n",
            "saqr-rules 1\nprotect C:\\a\n",
            "saqr-rules 1\nprotect\tC:\\a\tC:\\b\n",
            "saqr-rules 1\nprotect\t\n",
            "saqr-rules 1\nprotect\tc:\\a\n\n",
            "saqr-rules 1\npause\tC:\\a\n",
            "saqr-rules 1\nProtect\tC:\\a\n",
            "saqr-rules 1\nprotect\tC:\\a\nprotectx\tC:\\b\n",
            "saqr-rules 1\nprotect\tC:\\A\nfinish\tc:\\a\n",
            "saqr-rules 1\nprotect\tC:\\a\nprotect\tC:\\a\n",
        ];
        for text in bad {
            assert_eq!(Rules::parse(text), None, "accepted {text:?}");
        }

        let ok_1024 = format!("saqr-rules 1\nprotect\t{}\n", "a".repeat(1024));
        assert!(Rules::parse(&ok_1024).is_some());
        let long_1025 = format!("saqr-rules 1\nprotect\t{}\n", "a".repeat(1025));
        assert_eq!(Rules::parse(&long_1025), None);

        let mut many = String::from("saqr-rules 1\n");
        for i in 0..256 {
            many.push_str(&format!("protect\tc:\\p{i:03}\n"));
        }
        let parsed = Rules::parse(&many).expect("256 entries accepted");
        assert_eq!(parsed.encode(), many);
        many.push_str("protect\tC:\\overflow\n");
        assert_eq!(Rules::parse(&many), None);
    }

    #[test]
    fn usage_checks_front_recent_and_missing_front() {
        let unknown = r"C:\Tools\unknown.exe";
        let ps = vec![
            proc(700, 100, 4, CHROME),
            proc(701, 110, 700, CHROME),
            proc(710, 200, 9999, PWSH),
            proc(711, 210, 710, NODE),
            proc(720, 300, 9999, ""),
            proc(730, 400, 4, unknown),
            proc(740, 500, 4, GAME),
        ];
        let games = vec![GAME.to_string()];
        let approved: Vec<String> = [CHROME, PWSH, NODE, GAME]
            .iter()
            .map(|p| p.to_ascii_lowercase())
            .collect();
        let ws = group(&ps, &games);

        let none = verdicts(&ws, &ps, &Rules::default(), &approved, &games, None, &[]);
        for pid in [700, 701, 710, 711] {
            assert!(verdict(&none, pid).lower);
            assert_eq!(verdict(&none, pid).reason, Reason::Approved);
        }
        assert_eq!(verdict(&none, 720).reason, Reason::UnknownIdentity);
        assert_eq!(verdict(&none, 730).reason, Reason::NotApproved);
        assert_eq!(verdict(&none, 740).reason, Reason::IsGame);

        for missing_front in [id(9999, 1), id(700, 9999)] {
            let vs = verdicts(
                &ws,
                &ps,
                &Rules::default(),
                &approved,
                &games,
                Some(missing_front),
                &[],
            );
            assert_eq!(lower_ids(&vs).len(), 0);
            for pid in [700, 701, 710, 711] {
                assert_eq!(verdict(&vs, pid).reason, Reason::InUse);
                assert!(!verdict(&vs, pid).lower);
            }
            assert_eq!(verdict(&vs, 720).reason, Reason::UnknownIdentity);
            assert_eq!(verdict(&vs, 730).reason, Reason::NotApproved);
            assert_eq!(verdict(&vs, 740).reason, Reason::IsGame);
        }

        let front_present = verdicts(
            &ws,
            &ps,
            &Rules::default(),
            &approved,
            &games,
            Some(id(700, 100)),
            &[],
        );
        for pid in [700, 701] {
            assert_eq!(verdict(&front_present, pid).reason, Reason::InUse);
            assert!(!verdict(&front_present, pid).lower);
        }
        for pid in [710, 711] {
            assert!(verdict(&front_present, pid).lower);
            assert_eq!(verdict(&front_present, pid).reason, Reason::Approved);
        }

        let recent = verdicts(
            &ws,
            &ps,
            &Rules::default(),
            &approved,
            &games,
            None,
            &[id(711, 210)],
        );
        for pid in [710, 711] {
            assert_eq!(verdict(&recent, pid).reason, Reason::RecentlyUsed);
            assert!(!verdict(&recent, pid).lower);
        }
        for pid in [700, 701] {
            assert!(verdict(&recent, pid).lower);
        }

        let stale_recent = verdicts(
            &ws,
            &ps,
            &Rules::default(),
            &approved,
            &games,
            None,
            &[id(710, 999), id(700, 999)],
        );
        for pid in [700, 701, 710, 711] {
            assert!(verdict(&stale_recent, pid).lower);
            assert_eq!(verdict(&stale_recent, pid).reason, Reason::Approved);
        }

        let both = verdicts(
            &ws,
            &ps,
            &Rules::default(),
            &approved,
            &games,
            Some(id(700, 100)),
            &[id(710, 200)],
        );
        for pid in [700, 701] {
            assert_eq!(verdict(&both, pid).reason, Reason::InUse);
        }
        for pid in [710, 711] {
            assert_eq!(verdict(&both, pid).reason, Reason::RecentlyUsed);
        }

        let mut background = Rules::default();
        background.set_app(PWSH, Wish::Background);
        let vs = verdicts(
            &ws,
            &ps,
            &background,
            &approved,
            &games,
            Some(id(711, 210)),
            &[id(710, 200)],
        );
        for pid in [710, 711] {
            assert!(verdict(&vs, pid).lower);
            assert_eq!(verdict(&vs, pid).reason, Reason::Approved);
        }
    }

    #[test]
    fn verdict_reasons_follow_the_fixed_order() {
        let unapproved = r"C:\Tools\browser.exe";
        let ps = vec![
            proc(800, 0, 9999, NODE),
            proc(801, 10, 9999, ""),
            proc(802, 20, 4, GAME),
            proc(803, 30, 802, NODE),
            proc(804, 40, 9999, unapproved),
            proc(805, 50, 9999, NODE),
            proc(806, 60, 9999, NODE),
            proc(807, 70, 9999, NODE),
        ];
        let games = vec![GAME.to_string()];
        let approved = vec![NODE.to_string(), GAME.to_string()];
        let mut rules = Rules::default();
        rules.set_app(NODE, Wish::Background);
        rules.set_instance(id(804, 40), Wish::Protect);
        rules.set_instance(id(805, 50), Wish::Protect);
        rules.set_instance(id(806, 60), Wish::Finish);
        let ws = group(&ps, &games);
        let vs = verdicts(&ws, &ps, &rules, &approved, &games, Some(id(807, 70)), &[]);
        let expect = [
            (800, Reason::UnknownIdentity, false),
            (801, Reason::UnknownIdentity, false),
            (802, Reason::IsGame, false),
            (803, Reason::IsGame, false),
            (804, Reason::NotApproved, false),
            (805, Reason::Protected, false),
            (806, Reason::WantsToFinish, false),
            (807, Reason::Approved, true),
        ];
        for (pid, reason, lower) in expect {
            let v = verdict(&vs, pid);
            assert_eq!(v.reason, reason, "pid {pid}");
            assert_eq!(v.lower, lower, "pid {pid}");
        }
        assert_eq!(lower_ids(&vs).len(), 1);
    }

    #[test]
    fn roles_cover_names_and_service_links() {
        const BUILD: &[&str] = &[
            "cargo", "rustc", "cl", "clang", "clang++", "gcc", "g++", "ninja", "msbuild", "cmake",
            "gradle", "link", "tsc",
        ];
        const RUNTIME: &[&str] = &[
            "node", "python", "pythonw", "python3", "bun", "deno", "java", "dotnet",
        ];
        const SHELL: &[&str] = &["cmd", "powershell", "pwsh", "bash", "sh", "wsl", "nu"];
        const HOSTS: &[&str] = &[
            "Code.exe",
            "Cursor.exe",
            "devenv.exe",
            "zed.exe",
            "RustRover64.exe",
            "idea64.exe",
            "webstorm64.exe",
            "pycharm64.exe",
            "studio64.exe",
            "T3 Code (Beta).exe",
            "T3 Code.exe",
            "Codex.exe",
            "Claude.exe",
            "WindowsTerminal.exe",
            "wezterm-gui.exe",
            "conhost.exe",
        ];

        let single = |image: &str| -> (Role, Link, String) {
            let ps = vec![proc(1, 100, 4, image)];
            let ws = group(&ps, &[]);
            assert_eq!(ws.len(), 1);
            let m = &ws[0].members[0];
            (m.role, m.link, m.name.clone())
        };

        for (names, role) in [
            (BUILD, Role::Build),
            (RUNTIME, Role::Runtime),
            (SHELL, Role::Shell),
        ] {
            for stem in names {
                let upper = stem.to_ascii_uppercase();
                let image = format!(r"C:\Tools\{upper}.EXE");
                let (got, link, name) = single(&image);
                assert_eq!(got, role, "{stem}");
                assert_eq!(link, Link::ParentGone);
                assert_eq!(name, format!("{upper}.EXE"));
            }
        }
        for name in HOSTS {
            let image = format!(r"C:\Program Files\Tools\{name}");
            let (got, _, _) = single(&image);
            assert_eq!(got, Role::Host, "{name}");
        }
        let (other, link, name) = single(r"C:\Tools\mystery.exe");
        assert_eq!((other, link), (Role::Other, Link::ParentGone));
        assert_eq!(name, "mystery.exe");
        let (unknown, _, _) = single("");
        assert_eq!(unknown, Role::Unknown);

        let ps = vec![
            proc(9000, 100, 4, r"C:\Windows\System32\services.exe"),
            proc(9001, 110, 9000, r"C:\Windows\System32\svchost.exe"),
            proc(9002, 120, 9001, r"C:\Services\daemon.exe"),
            proc(9003, 130, 4, r"C:\Apps\daemon.exe"),
        ];
        let ws = group(&ps, &[]);
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            vec![id(9000, 100), id(9001, 110), id(9002, 120), id(9003, 130)]
        );
        assert_eq!(at(&ws, id(9000, 100)).members[0].role, Role::Other);
        for (root, born) in [(9001, 110), (9002, 120)] {
            let w = at(&ws, id(root, born));
            assert_eq!(pids(w), vec![root]);
            assert_eq!(w.members[0].link, Link::Root);
            assert_eq!(w.members[0].role, Role::Service);
        }
        assert_eq!(at(&ws, id(9003, 130)).members[0].role, Role::Other);
    }

    #[test]
    fn terminal_hosts_split_direct_shell_tabs_only() {
        let wt = r"C:\Program Files\Windows Terminal\WindowsTerminal.exe";
        let open_console = r"C:\Program Files\Windows Terminal\OpenConsole.exe";
        let conhost = r"C:\Windows\System32\conhost.exe";
        let wsl = r"C:\Windows\System32\wsl.exe";
        let ps = vec![
            proc(9500, 100, 4, wt),
            proc(9501, 110, 9500, PWSH),
            proc(9502, 120, 9501, NODE),
            proc(9513, 130, 9501, conhost),
            proc(9514, 140, 9513, CMD),
            proc(9503, 150, 9500, CMD),
            proc(9504, 160, 9500, open_console),
            proc(9520, 200, 4, r"C:\Program Files\WezTerm\wezterm-gui.exe"),
            proc(9521, 210, 9520, wsl),
        ];
        let ws = group(&ps, &[]);
        assert_eq!(
            ws.iter().map(|w| w.root).collect::<Vec<_>>(),
            vec![
                id(9500, 100),
                id(9501, 110),
                id(9503, 150),
                id(9514, 140),
                id(9520, 200),
                id(9521, 210)
            ]
        );
        let terminal = at(&ws, id(9500, 100));
        assert_eq!(terminal.label, "Windows Terminal");
        assert_eq!(pids(terminal), vec![9500, 9504]);
        assert_eq!(terminal.members[0].role, Role::Host);
        assert_eq!(terminal.members[0].link, Link::ParentGone);
        assert_eq!(terminal.members[1].role, Role::Other);
        assert_eq!(terminal.members[1].link, Link::Child);

        let tab = at(&ws, id(9501, 110));
        assert_eq!(tab.label, "powershell");
        assert_eq!(pids(tab), vec![9501, 9502, 9513]);
        assert_eq!(tab.members[0].role, Role::Shell);
        assert_eq!(tab.members[0].link, Link::Root);
        assert_eq!(tab.members[1].role, Role::Runtime);
        assert_eq!(tab.members[1].link, Link::Child);
        assert_eq!(tab.members[2].role, Role::Host);
        assert_eq!(tab.members[2].link, Link::Child);

        for (pid, born) in [(9503, 150), (9514, 140), (9521, 210)] {
            let w = at(&ws, id(pid, born));
            assert_eq!(pids(w), vec![pid]);
            assert_eq!(w.members[0].role, Role::Shell);
            assert_eq!(w.members[0].link, Link::Root);
        }
        let wez = at(&ws, id(9520, 200));
        assert_eq!(pids(wez), vec![9520]);
        assert_eq!(wez.label, "WezTerm");
        assert_eq!(wez.members[0].role, Role::Host);
    }

    #[test]
    #[ignore]
    fn perf_2000_processes_group_and_judge_under_20ms() {
        use std::time::{Duration, Instant};

        let explorer = r"C:\Windows\explorer.exe";
        let wt = r"C:\Program Files\Windows Terminal\WindowsTerminal.exe";
        let bash = r"C:\Program Files\Git\bin\bash.exe";
        let services = r"C:\Windows\System32\services.exe";
        let svchost = r"C:\Windows\System32\svchost.exe";
        let daemon = r"C:\Windows\System32\daemon.exe";

        let mut ps: Vec<Proc> = Vec::with_capacity(2000);
        let mut next_pid = 0u32;
        let mut tick = 100_000u64;
        let mut add = |ps: &mut Vec<Proc>, parent: u32, image: &str| -> Id {
            next_pid += 1;
            tick += 1;
            let id = Id {
                pid: next_pid,
                born: tick,
            };
            ps.push(Proc {
                id,
                parent,
                image: image.to_string(),
            });
            id
        };

        let explorer_id = add(&mut ps, 4, explorer);

        for _ in 0..8 {
            let root = add(&mut ps, explorer_id.pid, CHROME);
            for _ in 0..120 {
                add(&mut ps, root.pid, CHROME);
            }
        }

        for _ in 0..4 {
            let host = add(&mut ps, explorer_id.pid, CODE);
            add(&mut ps, host.pid, CODE);
            add(&mut ps, host.pid, CODE);
            for job in 0..15 {
                let shell = add(&mut ps, host.pid, if job % 2 == 0 { PWSH } else { CMD });
                let runtime = add(&mut ps, shell.pid, NODE);
                add(&mut ps, runtime.pid, CARGO);
            }
        }

        for _ in 0..10 {
            let launcher = add(&mut ps, 4, STEAM);
            add(&mut ps, launcher.pid, STEAM_HELPER);
            let game = add(&mut ps, launcher.pid, GAME);
            add(&mut ps, game.pid, OVERLAY);
            add(&mut ps, game.pid, OVERLAY);
        }

        for _ in 0..12 {
            let terminal = add(&mut ps, 4, wt);
            for tab in 0..8 {
                let shell = add(&mut ps, terminal.pid, if tab % 2 == 0 { PWSH } else { CMD });
                let a = add(&mut ps, shell.pid, NODE);
                let b = add(&mut ps, a.pid, CARGO);
                let c = add(&mut ps, b.pid, NODE);
                add(&mut ps, c.pid, CARGO);
            }
        }

        let services_id = add(&mut ps, 4, services);
        for _ in 0..40 {
            let host = add(&mut ps, services_id.pid, svchost);
            add(&mut ps, host.pid, daemon);
        }

        for _ in 0..54 {
            let root = add(&mut ps, 4, NODE);
            let a = add(&mut ps, root.pid, CARGO);
            let b = add(&mut ps, a.pid, NODE);
            add(&mut ps, b.pid, if b.pid % 2 == 0 { bash } else { NODE });
        }
        assert_eq!(ps.len(), 2000);

        let games = vec![GAME.to_string()];
        let approved: Vec<String> = [
            explorer,
            CHROME,
            CODE,
            PWSH,
            CMD,
            NODE,
            CARGO,
            STEAM,
            STEAM_HELPER,
            GAME,
            OVERLAY,
            wt,
            services,
            svchost,
            daemon,
            bash,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut rules = Rules::default();
        rules.set_instance(ps[90].id, Wish::Protect);
        rules.set_app(PWSH, Wish::Finish);
        rules.set_app(CODE, Wish::Background);
        let front = Some(ps[3].id);
        let recent = vec![ps[10].id, ps[900].id];

        let start = Instant::now();
        let ws = group(&ps, &games);
        let vs = verdicts(&ws, &ps, &rules, &approved, &games, front, &recent);
        let warm = start.elapsed();
        assert_eq!(vs.len(), 2000);
        assert_eq!(ws.iter().map(|w| w.members.len()).sum::<usize>(), 2000);
        drop((ws, vs));

        let runs = 40u32;
        let mut total = Duration::ZERO;
        let mut group_total = Duration::ZERO;
        let mut verdict_total = Duration::ZERO;
        let mut min = Duration::from_secs(1);
        for _ in 0..runs {
            let start = Instant::now();
            let ws = group(&ps, &games);
            let grouped = Instant::now();
            let vs = verdicts(&ws, &ps, &rules, &approved, &games, front, &recent);
            let elapsed = start.elapsed();
            let verdict_elapsed = grouped.elapsed();
            assert_eq!(vs.len(), 2000);
            assert_eq!(ws.iter().map(|w| w.members.len()).sum::<usize>(), 2000);
            total += elapsed;
            group_total += grouped - start;
            verdict_total += verdict_elapsed;
            if elapsed < min {
                min = elapsed;
            }
        }
        let avg_ms = total.as_secs_f64() * 1000.0 / f64::from(runs);
        let min_ms = min.as_secs_f64() * 1000.0;
        let group_avg_ms = group_total.as_secs_f64() * 1000.0 / f64::from(runs);
        let verdict_avg_ms = verdict_total.as_secs_f64() * 1000.0 / f64::from(runs);
        println!(
            "2000 processes: group+verdicts avg {avg_ms:.3} ms, min {min_ms:.3} ms over {runs} runs (group avg {group_avg_ms:.3} ms, verdicts avg {verdict_avg_ms:.3} ms, warmup {:.3} ms, {} workloads)",
            warm.as_secs_f64() * 1000.0,
            group(&ps, &games).len()
        );
        assert!(avg_ms < 20.0);
    }
}
