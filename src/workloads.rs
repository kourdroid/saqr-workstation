//! Shared, read-only process grouping for Lab and Studio.
use std::{
    collections::BTreeMap,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Diagnostics::ToolHelp::*, ProcessStatus::*, Threading::*},
};
#[derive(Default, Clone)]
pub struct Group {
    pub count: usize,
    pub resident: u64,
    pub commit: u64,
    pub(crate) private: BTreeMap<(u32, u64), usize>,
    pub(crate) members: BTreeMap<(u32, u64), u64>,
}
impl Group {
    pub fn add(&mut self, ram: usize, commit: usize) {
        self.count += 1;
        self.resident += ram as u64;
        self.commit += commit as u64;
    }
}
#[derive(Default)]
pub struct Snapshot {
    pub groups: BTreeMap<String, Group>,
    pub skipped: usize,
    pub owners: BTreeMap<String, Group>,
}
// Infer the host from visible parent names, never from command lines.
fn owner(tree: &BTreeMap<u32, (u32, String)>, mut pid: u32) -> &'static str {
    let mut label = "unresolved";
    for _ in 0..64 {
        let Some((next, name)) = tree.get(&pid) else {
            break;
        };
        match name.as_str() {
            "t3 code (beta).exe" | "t3 code.exe" => return "T3 Code",
            "code.exe" => return "VS Code",
            "cursor.exe" => return "Cursor",
            "chatgpt.exe" => return "ChatGPT",
            "blender.exe" => return "Blender",
            "claude.exe" => label = "Claude",
            "codex.exe" if label == "unresolved" => label = "Codex",
            "windowsterminal.exe" if label == "unresolved" => label = "Windows Terminal",
            "explorer.exe" | "services.exe" | "sihost.exe" => break,
            _ => {}
        }
        pid = *next;
    }
    label
}
#[test]
fn nested_development_hosts() {
    let t = BTreeMap::from([
        (1, (0, "t3 code (beta).exe".into())),
        (2, (1, "codex.exe".into())),
        (3, (2, "node.exe".into())),
        (4, (4, "cmd.exe".into())),
    ]);
    assert_eq!(owner(&t, 3), "T3 Code");
    assert_eq!(owner(&t, 4), "unresolved");
    assert_eq!(owner(&t, 88), "unresolved");
}
pub fn snapshot() -> std::io::Result<Snapshot> {
    collect(false, None)
}
pub(crate) fn identified() -> std::io::Result<Snapshot> {
    collect(true, None)
}
pub(crate) type Writes = BTreeMap<(u32, u64), (String, u64)>;
pub(crate) fn writes() -> std::io::Result<(Writes, usize)> {
    let mut items = Writes::new();
    let snap = collect(false, Some(&mut items))?;
    Ok((items, snap.skipped))
}
fn collect(identity: bool, mut writes: Option<&mut Writes>) -> std::io::Result<Snapshot> {
    let mut tree = BTreeMap::new();
    let mut runtimes = Vec::new();
    let mut data = Snapshot::default();
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let snap = OwnedHandle::from_raw_handle(raw);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap.as_raw_handle(), &mut entry) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        loop {
            let exe = entry
                .szExeFile
                .split(|v| *v == 0)
                .next()
                .unwrap_or_default();
            let name = String::from_utf16_lossy(exe).to_lowercase();
            if writes.is_none() {
                tree.insert(
                    entry.th32ProcessID,
                    (entry.th32ParentProcessID, name.clone()),
                );
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if handle.is_null() {
                data.skipped += 1;
            } else {
                let process = OwnedHandle::from_raw_handle(handle);
                if let Some(rows) = writes.as_deref_mut() {
                    let mut counters = IO_COUNTERS::default();
                    if GetProcessIoCounters(handle, &mut counters) != 0
                        && let Some((born, _)) = crate::health::identity_and_ticks(&process)
                    {
                        rows.insert(
                            (entry.th32ProcessID, born),
                            (name, counters.WriteTransferCount),
                        );
                    } else {
                        data.skipped += 1;
                    }
                } else {
                    let mut m = PROCESS_MEMORY_COUNTERS_EX2 {
                        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
                        ..Default::default()
                    };
                    if K32GetProcessMemoryInfo(
                        process.as_raw_handle(),
                        (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
                        m.cb,
                    ) != 0
                    {
                        if matches!(
                            name.as_str(),
                            "node.exe"
                                | "python.exe"
                                | "pythonw.exe"
                                | "bun.exe"
                                | "deno.exe"
                                | "python3.exe"
                        ) || crate::workload::category(&name, false) == "Build tools"
                            || matches!(name.as_str(), "java.exe" | "dotnet.exe")
                        {
                            runtimes.push((
                                entry.th32ProcessID,
                                m.PrivateWorkingSetSize,
                                m.PrivateUsage,
                            ));
                        }
                        let g = data.groups.entry(name).or_default();
                        g.add(m.PrivateWorkingSetSize, m.PrivateUsage);
                        if identity
                            && let Some((born, cpu)) = crate::health::identity_and_ticks(&process)
                        {
                            g.members.insert((entry.th32ProcessID, born), cpu);
                            g.private
                                .insert((entry.th32ProcessID, born), m.PrivateWorkingSetSize);
                        }
                    } else {
                        data.skipped += 1;
                    }
                }
            }
            if Process32NextW(snap.as_raw_handle(), &mut entry) == 0 {
                if GetLastError() != ERROR_NO_MORE_FILES {
                    return Err(std::io::Error::last_os_error());
                }
                break;
            }
        }
    }
    for (pid, ram, commit) in runtimes {
        data.owners
            .entry(owner(&tree, pid).into())
            .or_default()
            .add(ram, commit);
    }
    Ok(data)
}
