# Terminal

A session behaves like a program on the host. Colours, resizing, Ctrl-C and piped input work, and text can be
copied and pasted.

If input or output is not a terminal, the program in the VM does not get one either. The output of a command
can therefore be used in scripts:

```sh
hotdesk shell -c 'git log --oneline' > log.txt
```

A program that suspends itself with Ctrl-Z continues at once, because there is no shell to return to.

## Pasting images and files

With Ctrl+V, the user can give the VM an image or a file that they have copied on the host. The terminal's own
key for pasting, such as Cmd+V, can only do this with text.

A screenshot, a copied picture or a single copied image file can be read in the VM for a few seconds, or until
the key is pressed again. Agents attach it as they do outside of a VM, and formats that they may not know are
converted.

Any other file is copied into the VM, and the path of the copy is typed into the prompt. This also works for
several files at once. The copies disappear with the VM, and changing them does not change the originals. The
program has to tell pasted text from typed text, as Claude and Bash do. Others may show a few additional
characters.

While a file is in the clipboard, Ctrl+V only pastes, and loses any other meaning, such as the selection of a
block in Vim. With an image, the program gets the key as well. With text, or nothing, it only gets the key.

The clipboard may contain passwords. A VM therefore cannot ask for it: only the key makes something available,
and only the image or the files that are in the clipboard at that moment. Text is never passed on with this
key, and pasted text never copies a file, even if it is a path. File names are simplified, so that they cannot
do anything in the prompt.

Files can only be pasted from [mounted folders](mounts.md), such as the project. A file there that the VM does not
see, for example because a cache covers it, is refused as well. All of this also applies to image files, but not
to screenshots and copied pictures, which are not files. Some terminals let a program change the clipboard, so an
agent could otherwise put any file of the host there, and wait for the key.

Folders, links, very large files and unusable images are refused, and the reason appears in the prompt. An image
file that cannot be converted is pasted like any other file. Links are refused because an agent could replace a
file in the project with one. For a file outside of the mounted folders, the reason is always the same, so that an
agent does not learn whether it exists.

The keyboard waits while something is copied. If this takes too long, for example because macOS asks for
permission or a file has to be downloaded first, hotdesk gives up, and the user can paste again. Ctrl-C ends the
wait at once. Nothing is pasted then, and the program gets the Ctrl-C as well.

## Later

- Pasting files from everywhere, after the user has confirmed it
- Pasting images and files on a Linux host, which would also make it work for a VM inside a VM
