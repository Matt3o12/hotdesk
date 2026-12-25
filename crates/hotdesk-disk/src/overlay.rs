//! Disks that only contain what a VM has changed, and read everything else from another file.
//!
//! Not every file system of Linux can clone files, and this works on all of them. The format is QCOW2, which
//! QEMU has introduced, and only as much of it as is needed here: a new disk without content, and reading what
//! the hypervisor has made of it.
//!
//!   disk        the changes
//!   disk.base   a second name of the file with the rest. It stays when the original is deleted or replaced.

use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    ops::Range,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{SeekFrom, copy_file_range, seek},
    io::Errno,
};

/// Everything in the file has this size, or a multiple of it.
const CLUSTER: u64 = 1 << CLUSTER_BITS;
const CLUSTER_BITS: u32 = 16;

/// How many clusters of the disk one table describes.
const TABLE: u64 = CLUSTER / 8;

const MAGIC: u32 = 0x5146_49fb;
const HEADER_LENGTH: u32 = 104;
/// The header continues with the format of the other file, and then its path.
const PATH_PLACE: u64 = 128;
const MAX_PATH: usize = 1023;

/// Where the header says how large the disk is, how many tables there can be, and where the list of them is.
const SIZE_FIELD: u64 = 24;
const LISTED_FIELD: u64 = 36;
const LIST_FIELD: u64 = 40;

/// In an entry for a table or a cluster
const PLACE: u64 = 0x00ff_ffff_ffff_fe00;
const COMPRESSED: u64 = 1 << 62;
const ZERO: u64 = 1;

/// The place of the file with the rest.
pub fn base(disk: &Path) -> PathBuf {
    with_suffix(disk, ".base")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// Creates a disk with the content of another one, which has to be on the same volume.
pub fn clone(original: &Path, disk: &Path) -> Result<()> {
    let base = base(disk);
    match fs::remove_file(&base) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    fs::hard_link(original, base)?;
    create(disk)
}

/// Creates a disk without changes. The file with the rest has to be there already.
pub fn create(disk: &Path) -> Result<()> {
    let base = std::path::absolute(base(disk))?;
    let size = base.metadata()?.len();
    let path = base.as_os_str().as_bytes();
    ensure!(path.len() <= MAX_PATH, "the path is too long");

    let listed = size.div_ceil(CLUSTER * TABLE);
    // The header, two levels of counters that say which clusters are in use, and the list of tables
    let (counters, counter, list) = (CLUSTER, 2 * CLUSTER, 3 * CLUSTER);
    let used = 3 + (listed * 8).div_ceil(CLUSTER).max(1);

    let mut header = Vec::new();
    let mut add = |bytes: &[u8]| header.extend_from_slice(bytes);
    add(&MAGIC.to_be_bytes());
    add(&3_u32.to_be_bytes()); // Version
    add(&PATH_PLACE.to_be_bytes());
    add(&u32::try_from(path.len())?.to_be_bytes());
    add(&CLUSTER_BITS.to_be_bytes());
    add(&size.to_be_bytes());
    add(&0_u32.to_be_bytes()); // No encryption
    add(&u32::try_from(listed)?.to_be_bytes());
    add(&list.to_be_bytes());
    add(&counters.to_be_bytes());
    add(&1_u32.to_be_bytes()); // Clusters for the first level of counters
    add(&[0; 12]); // No snapshots
    add(&[0; 24]); // No special features
    add(&4_u32.to_be_bytes()); // Counters have 16 bits
    add(&HEADER_LENGTH.to_be_bytes());
    // Without this, whoever reads the disk would guess the format of the other file from its content, which can
    // come from a VM. It could then name any file of the host.
    add(&0xe279_2aca_u32.to_be_bytes());
    add(&3_u32.to_be_bytes());
    add(b"raw\0\0\0\0\0");
    add(&[0; 8]); // The end of these additions
    add(path);

    let mut file = File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(disk)?;
    file.write_all(&header)?;
    file.write_all_at(&counter.to_be_bytes(), counters)?;
    for cluster in 0..used {
        file.write_all_at(&1_u16.to_be_bytes(), counter + cluster * 2)?;
    }
    file.set_len(used * CLUSTER)?;
    Ok(())
}

/// Turns the disk into one that does not need another file. Nobody may use it at the same time.
pub fn finish(disk: &Path) -> Result<()> {
    let base = base(disk);
    let changes = File::open(disk)?;
    let rest = File::open(&base)?;
    let size = u64::from_be_bytes(read(&changes, SIZE_FIELD)?);

    let new = with_suffix(disk, ".new");
    let whole = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&new)?;
    whole.set_len(size)?;
    let mut done = 0;
    for part in parts(&changes, size)? {
        copy_data(&rest, &whole, done..part.on_disk.start)?;
        if let Some(place) = part.place {
            let length = part.on_disk.end - part.on_disk.start;
            copy(&changes, place, &whole, part.on_disk.start, length)?;
        }
        done = part.on_disk.end;
    }
    copy_data(&rest, &whole, done..size)?;
    fs::rename(new, disk)?;
    fs::remove_file(base)?;
    Ok(())
}

/// A part of the disk that the VM has changed.
#[derive(Debug, PartialEq, Eq)]
struct Part {
    on_disk: Range<u64>,
    /// Where it is in the file. Otherwise it only consists of zeros.
    place: Option<u64>,
}

/// All changes, in the order of the disk.
fn parts(changes: &File, size: u64) -> Result<Vec<Part>> {
    let listed = u32::from_be_bytes(read(changes, LISTED_FIELD)?);
    let list = u64::from_be_bytes(read(changes, LIST_FIELD)?);
    let mut parts = Vec::<Part>::new();
    for number in 0..u64::from(listed) {
        let table = u64::from_be_bytes(read(changes, list + number * 8)?) & PLACE;
        if table == 0 {
            continue;
        }
        let mut entries = vec![0; usize::try_from(CLUSTER)?];
        changes.read_exact_at(&mut entries, table)?;
        let (entries, _) = entries.as_chunks::<8>();
        for (position, entry) in entries.iter().enumerate() {
            let entry = u64::from_be_bytes(*entry);
            ensure!(entry & COMPRESSED == 0, "the disk is compressed");
            let place = (entry & ZERO == 0).then_some(entry & PLACE);
            let start = (number * TABLE + position as u64) * CLUSTER;
            if place == Some(0) || start >= size {
                continue;
            }
            let end = (start + CLUSTER).min(size);
            // Fewer and larger parts are faster.
            if let Some(last) = parts.last_mut()
                && last.on_disk.end == start
                && last.place.map(|place| place + start - last.on_disk.start) == place
            {
                last.on_disk.end = end;
            } else {
                parts.push(Part {
                    on_disk: start..end,
                    place,
                });
            }
        }
    }
    Ok(parts)
}

fn read<const N: usize>(file: &File, place: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    file.read_exact_at(&mut bytes, place)
        .context("the disk is damaged")?;
    Ok(bytes)
}

/// Copies this part of a file to the same place in another one, and leaves out what uses no space.
fn copy_data(from: &File, to: &File, part: Range<u64>) -> Result<()> {
    let mut start = part.start;
    while start < part.end {
        let data = match seek(from, SeekFrom::Data(start)) {
            // Nothing more until the end of the file
            Err(Errno::NXIO) => return Ok(()),
            data => data?.min(part.end),
        };
        if data == part.end {
            return Ok(());
        }
        let hole = seek(from, SeekFrom::Hole(data))?.min(part.end);
        copy(from, data, to, data, hole - data)?;
        start = hole;
    }
    Ok(())
}

/// File systems that can clone files do not copy anything here.
fn copy(from: &File, mut start: u64, to: &File, mut target: u64, length: u64) -> Result<()> {
    let end = start + length;
    while start < end {
        let left = usize::try_from(end - start)?;
        // Moves both places forward.
        let copied = copy_file_range(from, Some(&mut start), to, Some(&mut target), left)?;
        // The file can end before its last cluster does. The rest is zeros.
        if copied == 0 {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    const MIB: u64 = 1 << 20;

    struct Disk {
        _folder: tempfile::TempDir,
        path: PathBuf,
        /// The hypervisor's part: the next free cluster
        end: u64,
    }

    impl Disk {
        /// The original has an `a` at the start of each cluster in its first megabyte, and is empty otherwise.
        fn new(size: u64) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let original = folder.path().join("original");
            let file = File::create(&original).unwrap();
            for cluster in 0..16 {
                file.write_all_at(b"a", cluster * CLUSTER).unwrap();
            }
            file.set_len(size).unwrap();
            let path = folder.path().join("disk");
            clone(&original, &path).unwrap();
            // The disk does not depend on it.
            fs::remove_file(original).unwrap();
            let end = path.metadata().unwrap().len();
            Self {
                _folder: folder,
                path,
                end,
            }
        }

        fn append(&mut self, content: &[u8]) -> u64 {
            let place = self.end;
            let file = File::options().write(true).open(&self.path).unwrap();
            file.write_all_at(content, place).unwrap();
            file.set_len(place + CLUSTER).unwrap();
            self.end += CLUSTER;
            place
        }

        /// Sets the entry for a cluster of the disk, as a hypervisor does.
        fn enter(&mut self, cluster: u64, entry: u64) {
            let file = File::open(&self.path).unwrap();
            let list = u64::from_be_bytes(read(&file, LIST_FIELD).unwrap());
            let in_list = list + cluster / TABLE * 8;
            let mut table = u64::from_be_bytes(read(&file, in_list).unwrap()) & PLACE;
            let file = File::options().write(true).open(&self.path).unwrap();
            if table == 0 {
                table = self.append(&[]);
                let entry = table | 1 << 63;
                file.write_all_at(&entry.to_be_bytes(), in_list).unwrap();
            }
            file.write_all_at(&entry.to_be_bytes(), table + cluster % TABLE * 8)
                .unwrap();
        }

        fn write(&mut self, cluster: u64, content: &[u8]) {
            let place = self.append(content);
            self.enter(cluster, place | 1 << 63);
        }

        /// The first byte of a cluster once the disk is finished
        fn first(&self, cluster: u64) -> u8 {
            read::<1>(&File::open(&self.path).unwrap(), cluster * CLUSTER).unwrap()[0]
        }
    }

    #[test]
    fn a_finished_disk_has_the_changes_and_the_rest() {
        let size = 1024 * MIB;
        let mut disk = Disk::new(size);
        disk.write(1, b"b");
        disk.write(2, b"c");
        disk.enter(3, ZERO);
        // The place is kept, but does not count.
        let place = disk.append(b"old");
        disk.enter(4, place | ZERO);
        // In other tables, and at the very end
        disk.write(100, b"d");
        disk.write(TABLE + 1, b"e");
        disk.write(size / CLUSTER - 1, &vec![b'f'; 1 << CLUSTER_BITS]);
        finish(&disk.path).unwrap();

        let found: Vec<_> = (0..6).map(|cluster| disk.first(cluster)).collect();
        assert_eq!(found, b"abc\0\0a");
        assert_eq!(disk.first(100), b'd');
        assert_eq!(disk.first(101), 0);
        assert_eq!(disk.first(TABLE + 1), b'e');
        let file = File::open(&disk.path).unwrap();
        assert_eq!(read(&file, size - 1).unwrap(), [b'f']);
        let metadata = file.metadata().unwrap();
        assert_eq!(metadata.len(), size);
        assert_eq!(metadata.mode() & 0o777, 0o600);
        assert!(metadata.blocks() * 512 < 4 * MIB, "{}", metadata.blocks());
        // Nothing is left beside it.
        let folder = disk.path.parent().unwrap();
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }

    #[test]
    fn neighbours_are_copied_at_once() {
        let mut disk = Disk::new(MIB);
        // The first one also creates the table.
        for cluster in 1..5 {
            disk.write(cluster, b"x");
        }
        disk.enter(5, ZERO);
        disk.enter(6, ZERO);
        let parts = parts(&File::open(&disk.path).unwrap(), MIB).unwrap();
        let clusters: Vec<_> = parts
            .iter()
            .map(|part| (part.on_disk.start / CLUSTER, part.on_disk.end / CLUSTER))
            .collect();
        assert_eq!(clusters, [(1, 2), (2, 5), (5, 7)]);
    }

    #[test]
    fn a_disk_without_changes_is_the_original() {
        for size in [MIB, MIB + 512, 3] {
            let disk = Disk::new(size);
            finish(&disk.path).unwrap();
            assert_eq!(disk.path.metadata().unwrap().len(), size);
            assert_eq!(disk.first(0), b'a');
        }
    }

    #[test]
    fn the_original_never_changes() {
        let folder = tempfile::tempdir().unwrap();
        let original = folder.path().join("original");
        fs::write(&original, "a").unwrap();
        for name in ["one", "two"] {
            clone(&original, &folder.path().join(name)).unwrap();
        }
        finish(&folder.path().join("one")).unwrap();
        fs::write(folder.path().join("one"), "b").unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"a");
        finish(&folder.path().join("two")).unwrap();
        assert_eq!(fs::read(folder.path().join("two")).unwrap(), b"a");
    }
}
