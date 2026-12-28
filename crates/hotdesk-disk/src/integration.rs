//! Runs `mke2fs` and `resize2fs`, on files in a temporary folder.

use std::{
    fs::{self, File},
    io,
    os::unix::fs::{FileExt, MetadataExt, PermissionsExt},
    path::Path,
};

use crate::{Progress, Template, create, finish, is_clean};

/// A number in the superblock of a file system
fn superblock(disk: &Path, place: u64) -> io::Result<u32> {
    let mut number = [0; 4];
    File::open(disk)?.read_exact_at(&mut number, 1024 + place)?;
    Ok(u32::from_le_bytes(number))
}

#[test]
fn a_new_disk_is_large_and_clean() {
    let folder = tempfile::tempdir().unwrap();
    let disk = folder.path().join("disk");
    let mke2fs = Path::new("mke2fs");
    create(&disk, 64 << 30, mke2fs).unwrap();
    // It never replaces another one.
    assert!(create(&disk, 64 << 30, mke2fs).is_err());
    finish(&disk).unwrap();
    assert!(is_clean(&disk).unwrap());
    let metadata = disk.metadata().unwrap();
    assert_eq!(metadata.len(), 64 << 30);
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert!(metadata.blocks() * 512 < 16 << 20, "{}", metadata.blocks());
    // The first feature is the journal.
    assert_eq!(superblock(&disk, 0x5c).unwrap() & 4, 0);

    let error = create(&folder.path().join("small"), 1, mke2fs).unwrap_err();
    assert!(format!("{error:#}").contains("mke2fs failed"), "{error:#}");
}

#[test]
fn a_template_is_as_large_as_its_disk() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    let clone = |image: &str, target: &str| {
        let template = Template {
            folder: path("templates"),
            image: path(image),
            size: 64 << 20,
            resize2fs: Path::new("resize2fs"),
        };
        let progress = Progress {
            preparing: &|| {},
            waiting: &|| {},
            stopped: &|| false,
        };
        template.clone_to(&path(target), &progress)
    };
    create(&path("image"), 16 << 20, Path::new("mke2fs")).unwrap();
    finish(&path("image")).unwrap();
    clone("image", "disk").unwrap();
    finish(&path("disk")).unwrap();
    let size = |disk: &str| {
        // The number of blocks, and how often 1024 has to be doubled for the size of one
        let count = superblock(&path(disk), 4).unwrap();
        let doubled = superblock(&path(disk), 0x18).unwrap();
        (u64::from(count) * 1024) << doubled
    };
    assert_eq!((size("image"), size("disk")), (16 << 20, 64 << 20));

    fs::write(path("damaged"), "no file system").unwrap();
    let error = format!("{:#}", clone("damaged", "other").unwrap_err());
    assert!(error.contains("resize2fs failed: "), "{error}");
    assert!(!path("other").exists());
}
