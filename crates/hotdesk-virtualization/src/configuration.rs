//! Describes a VM to the framework.

use std::{
    fs::File,
    os::fd::{IntoRawFd, OwnedFd},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_vm::{Disk, Machine};
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSArray, NSDictionary, NSFileHandle, NSString, NSURL};
use objc2_virtualization::{
    VZDirectoryShare, VZDirectorySharingDeviceConfiguration, VZDiskImageCachingMode,
    VZDiskImageStorageDeviceAttachment, VZDiskImageSynchronizationMode,
    VZFileHandleSerialPortAttachment, VZGenericPlatformConfiguration, VZLinuxBootLoader,
    VZLinuxRosettaDirectoryShare, VZMultipleDirectoryShare, VZSerialPortConfiguration,
    VZSharedDirectory, VZSingleDirectoryShare, VZStorageDeviceConfiguration,
    VZVirtioBlockDeviceConfiguration, VZVirtioConsoleDeviceSerialPortConfiguration,
    VZVirtioEntropyDeviceConfiguration, VZVirtioFileSystemDeviceConfiguration,
    VZVirtioSocketDeviceConfiguration, VZVirtualMachineConfiguration,
};

use crate::{check_nesting, check_translator, queue::on_new_queue, refused};

/// Fails if the framework would refuse every VM.
pub fn check() -> Result<()> {
    on_new_queue(|_| {
        // SAFETY: On the queue. The numbers are ones that the framework has named itself.
        unsafe {
            let configuration = VZVirtualMachineConfiguration::new();
            configuration.setCPUCount(VZVirtualMachineConfiguration::minimumAllowedCPUCount());
            configuration.setMemorySize(VZVirtualMachineConfiguration::minimumAllowedMemorySize());
            // Nobody reads it before the start.
            configuration.setBootLoader(Some(&*system(Path::new("/dev/null"), "")?));
            configuration
                .validateWithError()
                .map_err(|error| refused(&error))
        }
    })
}

/// Has to run on the queue of the VM. The VM reads the folders at their paths, some time later.
pub fn create(
    machine: &Machine,
    console: OwnedFd,
) -> Result<Retained<VZVirtualMachineConfiguration>> {
    let bytes = machine.memory_mib.checked_mul(1 << 20);
    let bytes = bytes.context("no computer has that much memory")?;
    let disks: Result<Vec<_>> = machine.disks.iter().map(disk).collect();
    let mut folders = Vec::new();
    for share in &machine.shares {
        folders.push(device(
            &share.tag,
            &*folder(&share.folder, share.read_only)?,
        )?);
    }
    if let Some(all) = &machine.group {
        folders.push(device(&all.tag, &*group(&all.folders)?)?);
    }
    if let Some(tag) = machine.translator {
        folders.push(device(tag, &*translator()?)?);
    }
    // The framework only says that something with the kernel is invalid.
    check_file(&machine.kernel)?;

    // SAFETY: On the queue. Every setter gets an object of its type, and copies what it needs or keeps it alive. None of
    // them throws: wrong amounts, too many devices and tags that are used twice only count in `validateWithError` or at the
    // start.
    unsafe {
        let configuration = VZVirtualMachineConfiguration::new();
        configuration.setCPUCount(usize::try_from(machine.cpus)?);
        configuration.setMemorySize(bytes);
        configuration.setBootLoader(Some(&*system(&machine.kernel, &machine.cmdline)?));
        if machine.nested {
            // The setter throws without it.
            check_nesting()?;
            let platform = VZGenericPlatformConfiguration::new();
            platform.setNestedVirtualizationEnabled(true);
            configuration.setPlatform(&platform);
        }
        let random = VZVirtioEntropyDeviceConfiguration::new().into_super();
        configuration.setEntropyDevices(&NSArray::from_retained_slice(&[random]));
        let socket = VZVirtioSocketDeviceConfiguration::new().into_super();
        configuration.setSocketDevices(&NSArray::from_retained_slice(&[socket]));
        configuration.setSerialPorts(&NSArray::from_retained_slice(&[output(console)]));
        configuration.setStorageDevices(&NSArray::from_retained_slice(&disks?));
        configuration.setDirectorySharingDevices(&NSArray::from_retained_slice(&folders));
        configuration
            .validateWithError()
            .map_err(|error| refused(&error))?;
        Ok(configuration)
    }
}

/// Reasons of the framework, such as "Operation not supported", do not name the file.
fn check_file(path: &Path) -> Result<()> {
    let file = File::open(path).and_then(|file| file.metadata());
    let file = file.with_context(|| format!("cannot open {}", path.display()))?;
    ensure!(file.is_file(), "{} is not a file", path.display());
    Ok(())
}

fn url(path: &Path, is_folder: bool) -> Result<Retained<NSURL>> {
    let url = if is_folder {
        NSURL::from_directory_path(path)
    } else {
        NSURL::from_file_path(path)
    };
    url.with_context(|| format!("macOS cannot use the path {}", path.display()))
}

fn system(kernel: &Path, cmdline: &str) -> Result<Retained<VZLinuxBootLoader>> {
    let kernel = url(kernel, false)?;
    // SAFETY: On the queue. Both calls accept every value.
    unsafe {
        let system = VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &kernel);
        system.setCommandLine(&NSString::from_str(cmdline));
        Ok(system)
    }
}

/// The VM gets no input.
fn output(console: OwnedFd) -> Retained<VZSerialPortConfiguration> {
    // From here on, the handle owns the descriptor, and closes it.
    let console = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
        NSFileHandle::alloc(),
        console.into_raw_fd(),
        true,
    );
    // SAFETY: On the queue. The handle has a descriptor that is open, which is the only condition.
    unsafe {
        let console =
            VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                VZFileHandleSerialPortAttachment::alloc(),
                None,
                Some(&console),
            );
        let port = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        port.setAttachment(Some(&console));
        port.into_super()
    }
}

fn disk(disk: &Disk) -> Result<Retained<VZStorageDeviceConfiguration>> {
    check_file(&disk.path)?;
    let path = url(&disk.path, false)?;
    // SAFETY: On the queue. The setter throws if the serial number is invalid, so that is checked before.
    unsafe {
        // The framework finds out the format of the file by itself, and nothing can forbid that. `is_clean` of
        // `hotdesk-disk` makes sure that no disk is kept on which a VM has written the start of another format.
        //
        // With the default, data can get lost, see https://github.com/utmapp/UTM/issues/4840.
        let image = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_cachingMode_synchronizationMode_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &path,
            false,
            VZDiskImageCachingMode::Cached,
            VZDiskImageSynchronizationMode::Fsync,
        )
        .map_err(|error| refused(&error))
        .with_context(|| format!("cannot use the disk {}", disk.path.display()))?;
        let device = VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &image,
        );
        if let Some(serial) = &disk.serial {
            let serial = NSString::from_str(serial);
            VZVirtioBlockDeviceConfiguration::validateBlockDeviceIdentifier_error(&serial)
                .map_err(|error| refused(&error))?;
            device.setBlockDeviceIdentifier(&serial);
        }
        Ok(device.into_super())
    }
}

fn folder(path: &Path, read_only: bool) -> Result<Retained<VZDirectoryShare>> {
    let path = url(path, true)?;
    // SAFETY: On the queue. Whether the folder exists only counts later.
    unsafe {
        let folder =
            VZSharedDirectory::initWithURL_readOnly(VZSharedDirectory::alloc(), &path, read_only);
        let share =
            VZSingleDirectoryShare::initWithDirectory(VZSingleDirectoryShare::alloc(), &folder);
        Ok(share.into_super())
    }
}

/// Nobody can write to any of them.
fn group(all: &[(String, PathBuf)]) -> Result<Retained<VZDirectoryShare>> {
    let mut names = Vec::new();
    let mut folders = Vec::new();
    for (name, path) in all {
        let path = url(path, true)?;
        names.push(NSString::from_str(name));
        // SAFETY: As in `folder`
        folders.push(unsafe {
            VZSharedDirectory::initWithURL_readOnly(VZSharedDirectory::alloc(), &path, true)
        });
    }
    let names: Vec<_> = names.iter().map(|name| &**name).collect();
    let folders = NSDictionary::from_retained_objects(&names, &folders);
    // SAFETY: On the queue. The names are numbers, which are valid.
    let share = unsafe {
        VZMultipleDirectoryShare::initWithDirectories(VZMultipleDirectoryShare::alloc(), &folders)
    };
    Ok(share.into_super())
}

fn translator() -> Result<Retained<VZDirectoryShare>> {
    check_translator()?;
    // SAFETY: On the queue
    let share = unsafe {
        VZLinuxRosettaDirectoryShare::initWithError(VZLinuxRosettaDirectoryShare::alloc())
    };
    Ok(share.map_err(|error| refused(&error))?.into_super())
}

fn device(
    tag: &str,
    share: &VZDirectoryShare,
) -> Result<Retained<VZDirectorySharingDeviceConfiguration>> {
    let tag = NSString::from_str(tag);
    // SAFETY: On the queue. The initializer throws if the tag is invalid, so that is checked before.
    unsafe {
        VZVirtioFileSystemDeviceConfiguration::validateTag_error(&tag)
            .map_err(|error| refused(&error))?;
        let device = VZVirtioFileSystemDeviceConfiguration::initWithTag(
            VZVirtioFileSystemDeviceConfiguration::alloc(),
            &tag,
        );
        device.setShare(Some(share));
        Ok(device.into_super())
    }
}
