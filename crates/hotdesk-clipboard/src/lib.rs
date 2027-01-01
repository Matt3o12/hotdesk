//! Takes a copy of what the user has copied: an image or files, never text.
//!
//! This is a program of its own, because it can hang: macOS may ask the user for permission first, and a file may still
//! have to be downloaded. Whoever runs it does not have to wait. It writes one [`Message`] per line, as JSON.
//!
//! Some terminals let programs change the clipboard, so a file in it may be the choice of an agent. The caller decides
//! about the files before anything is read from them.

mod files;
mod image;

use std::{
    borrow::Cow,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Error, Result, ensure};
use serde::{Deserialize, Serialize};

pub use crate::image::Kind;
use crate::{
    files::{Source, real},
    image::is_convertible,
};

/// For everything that is pasted at once. The keyboard waits for the copy, which takes less than a second then. Agents
/// refuse larger files anyway.
pub const MAX_SIZE: u64 = 100 << 20;
const TOO_LARGE: &str = "cannot be pasted, because the limit is 100MB";

/// The name of the file with the copy, in the folder that the program is told
pub const CONTENT: &str = "content";

/// The answer to [`Message::Files`] and [`Message::Open`], as a line on standard input. Without it, nothing is copied.
pub const COPY: &str = "copy";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Message {
    /// There seems to be something that can be pasted. If nothing comes after this, the program could not run in its
    /// sandbox.
    Found,
    /// Comes before a file is read, which can take long.
    Reading(String),
    /// The paths in the clipboard, before anything is opened. This needs an answer.
    Files(Vec<String>),
    /// The files are open, and nothing was read yet. This also needs an answer. What is copied is exactly them, whatever
    /// happens to their paths.
    Open(Vec<OpenFile>),
    /// Comes before an image is converted. From then on, nothing waits for the user or the network, only for the work.
    Converting,
    /// The last message
    Done(Outcome),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFile {
    /// Really the one of the file, without links
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Neither an image nor a file. This includes text.
    Nothing,
    Image(Kind),
    /// One after the other in the same copy
    Files(Vec<Copied>),
    /// There is something that cannot be pasted, for this reason.
    Refused {
        /// The file that is the reason, if it is one. As on the host, so it can contain anything.
        name: Option<String>,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copied {
    /// As on the host, so it can contain anything
    pub name: String,
    pub size: u64,
}

/// What a platform has to provide
pub trait Clipboard {
    /// The files that the user has copied, not text that looks like a path
    fn files(&self) -> Vec<PathBuf>;
    /// Any format
    fn image(&self) -> Option<Vec<u8>>;
    fn to_png(&self, image: &[u8]) -> Result<Vec<u8>, NoImage>;
}

/// The program that has started this one
pub trait Caller {
    fn say(&mut self, message: &Message) -> Result<()>;
    /// The answer to a message, or nothing if the caller is gone
    fn listen(&mut self) -> Result<String>;
}

/// Why an image cannot be converted
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoImage {
    Unreadable,
    /// Too many pixels, or a result above [`MAX_SIZE`]
    TooLarge,
}

/// What to say if [`copy`] fails, for example because the disk is full. Without it, the caller would take the silence for
/// a program that could not run.
pub fn broken_off(error: &Error) -> Outcome {
    refused(None, format!("this cannot be copied: {error:#}"))
}

/// Writes the copy to `content`, and tells what happens in the meantime.
pub fn copy(
    clipboard: &impl Clipboard,
    content: &mut impl Write,
    caller: &mut impl Caller,
) -> Result<Outcome> {
    // Files come first: the Finder adds their icon as an image.
    let paths = clipboard.files();
    if paths.is_empty() {
        return copy_image(clipboard, content, caller);
    }
    let paths: Vec<_> = paths.iter().map(|path| real(path)).collect();
    // Before anything else, because the caller has to know what an error is about. It could tell the VM something about a
    // file that it must not know.
    let text = |path: &PathBuf| path.to_string_lossy().into_owned();
    let names = paths.iter().map(text).collect();
    check_allowed(caller, &Message::Files(names))?;
    let mut files = Vec::new();
    let mut total = 0;
    for path in &paths {
        let name = name(path);
        caller.say(&Message::Reading(name.clone()))?;
        match Source::open(path) {
            Ok(source) => {
                total += source.size;
                files.push((name, source));
            }
            Err(reason) => return Ok(refused(Some(name), reason)),
        }
    }
    if total > MAX_SIZE {
        let name = match files.as_slice() {
            [(name, _)] => Some(name.clone()),
            _ => None,
        };
        let what = name.as_ref().map_or("the files together ", |_| "");
        return Ok(refused(name, format!("{what}{TOO_LARGE}")));
    }
    // Again, because a path can lead somewhere else by now. Nothing was read from the files so far, and because they are
    // open, nobody can replace them any more.
    let open = files.iter().map(|(_, file)| OpenFile {
        path: file.path.clone(),
        size: file.size,
    });
    check_allowed(caller, &Message::Open(open.collect()))?;
    copy_files(clipboard, files, content, caller)
}

fn check_allowed(caller: &mut impl Caller, message: &Message) -> Result<()> {
    caller.say(message)?;
    ensure!(caller.listen()? == COPY, "the caller does not allow it");
    Ok(())
}

fn copy_image(
    clipboard: &impl Clipboard,
    content: &mut impl Write,
    caller: &mut impl Caller,
) -> Result<Outcome> {
    let Some(image) = clipboard.image() else {
        return Ok(Outcome::Nothing);
    };
    let reason = if image.len() as u64 > MAX_SIZE {
        format!("the image {TOO_LARGE}")
    } else {
        match usable(clipboard, &image, caller)? {
            Ok((kind, image)) => {
                content.write_all(&image)?;
                return Ok(Outcome::Image(kind));
            }
            Err(NoImage::Unreadable) => "the image cannot be read".to_owned(),
            Err(NoImage::TooLarge) => "the image is too large to be converted".to_owned(),
        }
    };
    Ok(refused(None, reason))
}

fn copy_files(
    clipboard: &impl Clipboard,
    files: Vec<(String, Source)>,
    content: &mut impl Write,
    caller: &mut impl Caller,
) -> Result<Outcome> {
    let is_single = files.len() == 1;
    let mut copied = Vec::new();
    for (name, mut source) in files {
        caller.say(&Message::Reading(name.clone()))?;
        let start = match source.start() {
            Ok(start) => start,
            Err(reason) => return Ok(refused(Some(name), reason)),
        };
        // The size that was announced, even if somebody changes the file now
        let size = if is_single && (Kind::of(&start).is_some() || is_convertible(&start)) {
            let mut file = Vec::new();
            let size = source.copy(&mut file)?;
            if let Ok((kind, image)) = usable(clipboard, &file, caller)? {
                content.write_all(&image)?;
                return Ok(Outcome::Image(kind));
            }
            // It only looks like an image, or is too large for one.
            content.write_all(&file)?;
            size
        } else {
            source.copy(content)?
        };
        copied.push(Copied { name, size });
    }
    Ok(Outcome::Files(copied))
}

type Usable<'a> = (Kind, Cow<'a, [u8]>);

/// Programs in the VM understand few formats, so others are converted.
fn usable<'a>(
    clipboard: &impl Clipboard,
    image: &'a [u8],
    caller: &mut impl Caller,
) -> Result<Result<Usable<'a>, NoImage>> {
    if let Some(kind) = Kind::of(image) {
        return Ok(Ok((kind, image.into())));
    }
    caller.say(&Message::Converting)?;
    Ok(match clipboard.to_png(image) {
        Ok(png) if png.len() as u64 > MAX_SIZE => Err(NoImage::TooLarge),
        Ok(png) if Kind::of(&png) == Some(Kind::Png) => Ok((Kind::Png, png.into())),
        Ok(_) => Err(NoImage::Unreadable),
        Err(reason) => Err(reason),
    })
}

fn refused(name: Option<String>, reason: String) -> Outcome {
    Outcome::Refused { name, reason }
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    use tempfile::TempDir;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage";
    const ICON: &[u8] = b"MM\0*icon";

    /// Like after copying a file in the Finder: with an icon
    #[derive(Default)]
    struct Fake {
        files: Vec<PathBuf>,
        image: Option<Vec<u8>>,
    }

    struct FakeCaller<F> {
        answer: &'static str,
        on_message: F,
    }

    impl<F: FnMut(&Message)> Caller for FakeCaller<F> {
        fn say(&mut self, message: &Message) -> Result<()> {
            (self.on_message)(message);
            Ok(())
        }

        fn listen(&mut self) -> Result<String> {
            Ok(self.answer.to_owned())
        }
    }

    impl Clipboard for Fake {
        fn files(&self) -> Vec<PathBuf> {
            self.files.clone()
        }

        fn image(&self) -> Option<Vec<u8>> {
            self.image.clone()
        }

        fn to_png(&self, image: &[u8]) -> Result<Vec<u8>, NoImage> {
            if image.ends_with(b"broken") {
                Err(NoImage::Unreadable)
            } else if image.ends_with(b"bomb") {
                Err(NoImage::TooLarge)
            } else if image.ends_with(b"grows") {
                Ok([PNG, &vec![0; 100 << 20]].concat())
            } else {
                Ok([PNG, image].concat())
            }
        }
    }

    fn copied(fake: &Fake) -> (Outcome, Vec<u8>) {
        copied_with(fake, |_| {})
    }

    fn copied_with(fake: &Fake, on_message: impl FnMut(&Message)) -> (Outcome, Vec<u8>) {
        let mut content = Vec::new();
        let mut caller = FakeCaller {
            answer: COPY,
            on_message,
        };
        let outcome = copy(fake, &mut content, &mut caller).unwrap();
        (outcome, content)
    }

    fn file(folder: &TempDir, name: &str, content: &[u8]) -> PathBuf {
        let path = folder.path().canonicalize().unwrap().join(name);
        fs::write(&path, content).unwrap();
        path
    }

    fn with_icon(files: &[&PathBuf]) -> Fake {
        Fake {
            files: files.iter().map(|&path| path.clone()).collect(),
            image: Some(ICON.to_vec()),
        }
    }

    #[test]
    fn images_are_only_converted_if_necessary() {
        assert_eq!(copied(&Fake::default()), (Outcome::Nothing, vec![]));
        for (image, kind, result) in [
            (PNG, Kind::Png, PNG.to_vec()),
            (b"\xff\xd8\xff\xe0", Kind::Jpeg, b"\xff\xd8\xff\xe0".into()),
            (ICON, Kind::Png, [PNG, ICON].concat()),
        ] {
            let fake = Fake {
                image: Some(image.to_vec()),
                ..Fake::default()
            };
            assert_eq!(copied(&fake), (Outcome::Image(kind), result));
        }
    }

    #[test]
    fn a_file_comes_before_its_icon() {
        let folder = TempDir::new().unwrap();
        let photo = file(&folder, "photo", b"\xff\xd8\xff\xe0photo");
        assert_eq!(
            copied(&with_icon(&[&photo])),
            (
                Outcome::Image(Kind::Jpeg),
                b"\xff\xd8\xff\xe0photo".to_vec()
            )
        );
        let scan = file(&folder, "scan.tiff", b"II*\0scan");
        assert_eq!(copied(&with_icon(&[&scan])).0, Outcome::Image(Kind::Png));

        // The name does not make it an image.
        let one = |name: &str, content: &[u8]| {
            let path = file(&folder, name, content);
            let name = name.to_owned();
            let size = content.len() as u64;
            assert_eq!(
                copied(&with_icon(&[&path])),
                (
                    Outcome::Files(vec![Copied { name, size }]),
                    content.to_vec()
                )
            );
        };
        one("a.pdf", b"%PDF-1.4");
        one("empty.png", b"");
        one("broken.tiff", b"II*\0broken");
        one("bomb.tiff", b"II*\0bomb");
        one("grows.tiff", b"II*\0grows");
    }

    #[test]
    fn an_image_that_cannot_be_used_has_a_message() {
        for (image, expected) in [
            ("II*\0broken", "cannot be read"),
            ("II*\0bomb", "too large"),
            ("II*\0grows", "too large"),
        ] {
            let fake = Fake {
                image: Some(image.into()),
                ..Fake::default()
            };
            let Outcome::Refused { name: None, reason } = copied(&fake).0 else {
                panic!("{image} is not refused");
            };
            assert!(reason.contains(expected), "{reason}");
        }
    }

    #[test]
    fn what_is_allowed_is_what_is_copied() {
        let folder = TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        fs::create_dir(root.join("inner")).unwrap();
        let one = file(&folder, "inner/one", b"1");
        let two = file(&folder, "two", b"2");
        let fake = with_icon(&[&one, &two]);
        let mut count = 0;
        let (outcome, content) = copied_with(&fake, |message| {
            let paths = [&one, &two].map(|path| path.to_str().unwrap().to_owned());
            match message {
                Message::Files(files) => {
                    count += 1;
                    assert_eq!(files, &paths);
                    return;
                }
                Message::Open(files) => {
                    count += 1;
                    let files = files.iter().map(|file| (&file.path, file.size));
                    assert!(files.eq(paths.iter().map(|path| (path, 1))));
                }
                _ => return,
            }
            // Both the file and a folder on the way are replaced before the answer.
            fs::rename(root.join("inner"), root.join("old")).unwrap();
            fs::create_dir(root.join("inner")).unwrap();
            fs::write(&one, "secret").unwrap();
            fs::remove_file(&two).unwrap();
            fs::write(&two, "secret").unwrap();
        });
        assert_eq!(count, 2);
        assert!(matches!(outcome, Outcome::Files(_)));
        assert_eq!(content, b"12");
    }

    #[test]
    fn files_that_are_not_allowed_are_all_the_same() {
        let folder = TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let large = file(&folder, "large", b"");
        let resize = fs::File::options().write(true).open(&large).unwrap();
        resize.set_len(MAX_SIZE + 1).unwrap();
        let link = root.join("link");
        symlink(&large, &link).unwrap();
        for path in [large, link, root.join("missing"), root] {
            let mut messages = Vec::new();
            let mut caller = FakeCaller {
                answer: "",
                on_message: |message: &Message| messages.push(message.clone()),
            };
            assert!(copy(&with_icon(&[&path]), &mut Vec::new(), &mut caller).is_err());
            let path = path.to_str().unwrap().to_owned();
            assert_eq!(messages, [Message::Files(vec![path])]);
        }
    }

    #[test]
    fn nothing_is_copied_without_an_answer() {
        let folder = TempDir::new().unwrap();
        let photo = file(&folder, "photo.jpeg", b"\xff\xd8\xff\xe0photo");
        for answer in ["", "no"] {
            let mut caller = FakeCaller {
                answer,
                on_message: |_: &Message| {},
            };
            let mut content = Vec::new();
            assert!(copy(&with_icon(&[&photo]), &mut content, &mut caller).is_err());
            assert_eq!(content, b"");
        }
    }

    #[test]
    fn a_copy_that_breaks_off_has_a_message() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let folder = TempDir::new().unwrap();
        let text = file(&folder, "text", b"text");
        let image = Fake {
            image: Some(PNG.to_vec()),
            ..Fake::default()
        };
        for fake in [with_icon(&[&text]), image] {
            let mut caller = FakeCaller {
                answer: COPY,
                on_message: |_: &Message| {},
            };
            let error = copy(&fake, &mut Full, &mut caller).unwrap_err();
            let Outcome::Refused { name: None, reason } = broken_off(&error) else {
                panic!("it is not refused");
            };
            assert_eq!(reason, "this cannot be copied: no storage space");
        }
    }

    #[test]
    fn several_files_are_never_an_image() {
        let folder = TempDir::new().unwrap();
        let one = file(&folder, "one.png", PNG);
        let two = file(&folder, "two", b"2");
        let (outcome, content) = copied(&with_icon(&[&one, &two]));
        let sizes = [("one.png", PNG.len() as u64), ("two", 1)];
        let sizes = sizes.map(|(name, size)| Copied {
            name: name.to_owned(),
            size,
        });
        assert_eq!(outcome, Outcome::Files(sizes.to_vec()));
        assert_eq!(content, [PNG, b"2"].concat());
    }

    #[test]
    fn what_is_refused() {
        let folder = TempDir::new().unwrap();
        let refused = |fake: &Fake, reason: &str| match copied(fake) {
            (
                Outcome::Refused {
                    name,
                    reason: found,
                },
                content,
            ) if content.is_empty() => {
                assert!(name.is_some() && found.contains(reason), "{found}");
            }
            other => panic!("{other:?}"),
        };
        let root = folder.path().canonicalize().unwrap();
        refused(&with_icon(&[&root]), "is a folder");
        refused(&with_icon(&[&root.join("missing")]), "cannot be read");

        let limit = file(&folder, "limit", b"");
        let large = file(&folder, "large", b"");
        let resize = |path, size| fs::File::options().write(true).open(path)?.set_len(size);
        resize(&limit, MAX_SIZE).unwrap();
        assert!(matches!(copied(&with_icon(&[&limit])).0, Outcome::Files(_)));
        resize(&large, MAX_SIZE + 1).unwrap();
        refused(&with_icon(&[&large]), "limit is 100MB");

        // An agent could have created them, to get another file.
        let secret = file(&folder, "secret", b"secret");
        symlink(&secret, root.join("link")).unwrap();
        refused(&with_icon(&[&root.join("link")]), "link");
        symlink(&root, root.join("folder")).unwrap();
        #[cfg(target_os = "macos")]
        refused(&with_icon(&[&root.join("folder/secret")]), "link");
    }
}
