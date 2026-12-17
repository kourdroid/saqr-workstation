//! One way to replace a state file. The controller is the only writer and is single-instance,
//! so a fixed temp name is reused and a killed run cannot leave a pile of leftovers.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
/// `durable` waits for the disk, so a power cut cannot leave an empty file under the final name.
pub fn replace(path: &Path, data: &[u8], durable: bool) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let result = File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(data)?;
            if durable { f.sync_all() } else { Ok(()) }
        })
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
#[test]
fn replaces_whole_files_and_reuses_a_leftover() {
    let dir = std::env::temp_dir().join(format!("saqr-files-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("state.csv");
    let tmp = dir.join("state.csv.tmp");
    fs::write(&tmp, "a much longer half-written leftover").unwrap();
    replace(&path, b"one", true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"one");
    assert!(!tmp.exists());
    // A blocked rename keeps the old contents and cleans up.
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap()
    };
    assert!(replace(&path, b"two", false).is_err());
    drop(held);
    assert_eq!(fs::read(&path).unwrap(), b"one");
    assert!(!tmp.exists());
    assert!(replace(&dir.join("missing/x"), b"x", false).is_err());
    fs::remove_dir_all(dir).unwrap();
}
