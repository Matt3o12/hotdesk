use super::*;
use std::{
    fs::{File, FileTimes},
    os::unix::fs::symlink,
    process::Command,
};
use tempfile::TempDir;

const LARGE: usize = 1 << 20;

struct Host {
    root: TempDir,
    builds: Builds,
}

fn host() -> Host {
    let root = tempfile::tempdir().unwrap();
    let builds = Builds::new(root.path().join("builds"));
    builds.open().unwrap();
    Host { root, builds }
}

/// The hash of a store path that starts with this letter
fn hash_of(letter: char) -> String {
    format!("{letter}{}", "0".repeat(31))
}

impl Host {
    fn write(&self, name: &str, size: usize, day: u64) {
        let file = File::create(self.builds.folder().join(name)).unwrap();
        std::io::Write::write_all(&mut &file, &vec![1; size]).unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(day * 86400);
        file.set_times(FileTimes::new().set_modified(time)).unwrap();
    }

    /// A result that was used on this day
    fn save(&self, letter: char, size: usize, day: u64) {
        let hash = hash_of(letter);
        self.write(&format!("{hash}-x_Y+z.nar.zst"), size, 1);
        self.write(&format!("{hash}.narinfo"), 100, day);
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(self.builds.folder()).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The first letters of all complete results
    fn results(&self) -> String {
        let names = self.names();
        let results = names.iter().filter(|name| name.ends_with(".narinfo"));
        results.map(|name| name.chars().next().unwrap()).collect()
    }

    fn shrink(&self, megabytes: usize) {
        let limit = (megabytes * LARGE) as u64;
        self.builds.shrink(limit, &|| false).unwrap();
    }
}

#[test]
fn what_was_not_used_for_the_longest_time_goes_first() {
    let host = host();
    for (letter, day) in [('a', 3), ('b', 1), ('c', 4), ('d', 2)] {
        host.save(letter, LARGE, day);
    }
    let space = host.builds.space().unwrap().unwrap();
    assert!(
        (4 << 20..5 << 20).contains(&space),
        "{space} for four results"
    );
    host.shrink(5);
    assert_eq!(host.results(), "abcd");
    host.shrink(3);
    assert_eq!(host.results(), "ac");
    // With everything that belongs to it
    assert_eq!(host.names().len(), 4);
    // A result that is too large does not remove all the others.
    host.save('f', 4 * LARGE, 9);
    host.shrink(3);
    assert_eq!(host.results(), "ac");
}

#[test]
fn many_small_files_count_as_more() {
    let host = host();
    for letter in "0123456789abcdfg".chars() {
        host.save(letter, 1, 1);
    }
    host.save('z', 1, 2);
    assert!(host.builds.space().unwrap().unwrap() < LARGE as u64);
    host.shrink(1);
    let results = host.results();
    assert!(results.len() == 8 && results.ends_with('z'), "{results}");
}

#[test]
fn incomplete_files_go_like_others() {
    let host = host();
    host.save('a', LARGE, 5);
    host.write(&format!(".{}.1", hash_of('a')), LARGE, 2);
    host.write(&format!(".{}.2", hash_of('a')), LARGE, 9);
    host.shrink(3);
    assert_eq!(host.names().len(), 3);
    assert_eq!(host.results(), "a");
    assert_eq!(host.names()[0], format!(".{}.2", hash_of('a')));
}

#[test]
fn only_what_belongs_there_stays() {
    let host = host();
    let outside = host.root.path().join("outside");
    fs::create_dir_all(outside.join("folder")).unwrap();
    fs::write(outside.join("file"), "mine").unwrap();
    host.save('a', 1, 1);
    host.write("nix-cache-info", 1, 1);
    let folder = host.builds.folder();
    for name in ["file", "folder"] {
        symlink(outside.join(name), folder.join(name)).unwrap();
        let hash = hash_of(if name == "file" { 'b' } else { 'c' });
        symlink(outside.join(name), folder.join(format!("{hash}.narinfo"))).unwrap();
    }
    fs::create_dir_all(folder.join(format!("{}.narinfo/a/b", hash_of('d')))).unwrap();
    symlink(
        &outside,
        folder.join(format!("{}.narinfo/a/link", hash_of('d'))),
    )
    .unwrap();
    // Not a letter of such a hash, too short, and names that others may be confused by
    for name in [
        &hash_of('e'),
        "a.narinfo",
        "-rf",
        "*",
        "\n",
        "log",
        "x.nar.zst",
    ] {
        host.write(name, 1, 1);
    }
    let fifo = folder.join(format!("{}.narinfo", hash_of('f')));
    assert!(Command::new("mkfifo").arg(fifo).status().unwrap().success());
    // Nobody can read, change or move it.
    let closed = folder.join("closed/inner");
    fs::create_dir_all(closed.join("more")).unwrap();
    for path in [
        closed.join("more").as_path(),
        &closed,
        &folder.join("closed"),
    ] {
        fs::set_permissions(path, Permissions::from_mode(0o0)).unwrap();
    }

    host.shrink(100);
    let hash = hash_of('a');
    assert_eq!(
        host.names(),
        [
            format!("{hash}-x_Y+z.nar.zst"),
            format!("{hash}.narinfo"),
            "nix-cache-info".to_owned()
        ]
    );
    assert_eq!(fs::read(outside.join("file")).unwrap(), b"mine");
    assert!(outside.join("folder").exists());
}

#[test]
fn any_depth_can_be_deleted() {
    let host = host();
    let mut folder = open_folder(host.builds.folder()).unwrap();
    let name = "x".repeat(200);
    // Longer than any path can be, and more folders than can be open at once
    for _ in 0..600 {
        rustix::fs::mkdirat(&folder, &name, rustix::fs::Mode::RWXU).unwrap();
        folder = rustix::fs::openat(
            &folder,
            &name,
            rustix::fs::OFlags::DIRECTORY,
            rustix::fs::Mode::empty(),
        )
        .unwrap();
    }
    host.save('a', 1, 1);
    host.builds.clear().unwrap();
    assert_eq!(host.names(), [""; 0]);
    host.builds.clear().unwrap();
    assert_eq!(host.builds.space().unwrap(), None);
}

#[test]
fn deleting_ends_early() {
    let host = host();
    host.save('a', LARGE, 1);
    fs::create_dir_all(host.builds.folder().join("folder/inner")).unwrap();
    host.builds.shrink(0, &|| true).unwrap();
    assert_eq!(host.names().len(), 3);
    host.shrink(0);
    assert_eq!(host.names().len(), 0);
}

#[test]
fn opening_repairs_what_nix_needs() {
    let host = host();
    let folder = host.builds.folder();
    let info = folder.join("nix-cache-info");
    host.save('a', 1, 1);
    fs::create_dir_all(info.join("folder")).unwrap();
    fs::set_permissions(folder, Permissions::from_mode(0o0)).unwrap();
    let state = host.builds.open().unwrap();
    assert!(!info.exists());
    assert_eq!(host.results(), "a");
    // Deleting the folder can take long, so that comes at the end, also if nothing else has changed.
    assert_eq!(host.names().len(), 3);
    assert_ne!(host.builds.state().unwrap(), state);
    host.shrink(100);
    assert_eq!(host.names().len(), 2);
    let state = host.builds.open().unwrap();

    // Only new names count as a change.
    assert_eq!(host.builds.state().unwrap(), state);
    assert_eq!(host.builds.open().unwrap(), host.builds.state().unwrap());
    let state = host.builds.state().unwrap();
    // Some file systems only look at the clock now and then.
    std::thread::sleep(Duration::from_millis(20));
    host.save('b', 1, 1);
    File::open(folder)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    assert_ne!(host.builds.state().unwrap(), state);
}

#[test]
fn a_vm_cannot_lock_the_host_out() {
    let host = host();
    let lock = || fs::set_permissions(host.builds.folder(), Permissions::from_mode(0o0)).unwrap();
    host.save('a', 1, 1);
    lock();
    assert!(host.builds.space().unwrap().is_some());
    host.write("other", 1, 1);
    lock();
    host.shrink(1);
    assert_eq!(host.names().len(), 2);
    lock();
    host.builds.clear().unwrap();
    assert_eq!(host.names().len(), 0);
}

#[test]
fn a_missing_folder_is_empty() {
    let root = tempfile::tempdir().unwrap();
    let builds = Builds::new(root.path().join("a/b"));
    assert_eq!(builds.space().unwrap(), None);
    builds.clear().unwrap();
    assert!(!builds.folder().exists());
}
