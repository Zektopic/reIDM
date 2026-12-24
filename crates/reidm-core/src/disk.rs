//! What a download does to the disk, beyond the list: the part file's writes and its size, the
//! move into place, and the note on the finished file that says it came from the internet.
//!
//! Each needs a call the standard library does not offer on every system, so the per-system
//! code lives here, behind functions the engine calls the same way everywhere.

use std::fs::File;
use std::io;
use std::path::Path;

/// Let this program have more files open at once, as far as the system allows without asking.
/// Every connection counts as one, and macOS gives a program 256: a few torrents, or eight
/// downloads of sixteen connections, and the next part file can't be opened.
pub fn raise_open_files() {
    #[cfg(unix)]
    {
        // The most macOS accepts, however high the hard limit is.
        const WANTED: libc::rlim_t = 10_240;
        let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: plain system calls that read and write the structure given.
        let done = unsafe {
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) == 0 && {
                let to = WANTED.min(l.rlim_max);
                l.rlim_cur >= to || {
                    l.rlim_cur = to;
                    libc::setrlimit(libc::RLIMIT_NOFILE, &l) == 0
                }
            }
        };
        if !done {
            tracing::debug!("cannot raise the number of open files: {}", io::Error::last_os_error());
        }
    }
}

/// Have the disk hold what was written to `f`.
///
/// On a Mac the standard library asks the drive itself to empty its cache (`F_FULLFSYNC`), and a
/// share on the network answers that it can't. Nothing downloaded there was ever recorded, and
/// each download failed at 100 %. The ordinary flush hands the data to the server, which is all
/// there is to be had.
pub(crate) fn flush(f: &File) -> io::Result<()> {
    flush_after(f.sync_data(), f)
}

/// The second half of [`flush`], given how the first ended.
pub(crate) fn flush_after(first: io::Result<()>, f: &File) -> io::Result<()> {
    #[cfg(unix)]
    if first.as_ref().is_err_and(|e| [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL, libc::ENOTTY].iter().any(|c| e.raw_os_error() == Some(*c))) {
        // SAFETY: a plain call on a file that stays open for it.
        return if unsafe { libc::fsync(std::os::fd::AsRawFd::as_raw_fd(f)) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    }
    #[cfg(not(unix))]
    let _ = f;
    first
}

/// [`flush`] for a file that is being written by an async task.
pub(crate) async fn flush_async(f: &mut tokio::fs::File) -> io::Result<()> {
    tokio::io::AsyncWriteExt::flush(f).await?;
    let f = f.try_clone().await?.into_std().await;
    tokio::task::spawn_blocking(move || flush(&f)).await.map_err(io::Error::other)?
}

/// Write all of `buf` at offset `off`. Positional, so the connections of one download share one
/// file handle and none of them moves a file position the others rely on.
pub(crate) fn write_at(f: &File, buf: &[u8], off: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::write_all_at(f, buf, off)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let (mut buf, mut off) = (buf, off);
        while !buf.is_empty() {
            match f.seek_write(buf, off) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    buf = &buf[n..];
                    off += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// Give the part file its final size before any of it is written, without writing it.
///
/// - **Linux:** the space is reserved (`fallocate`), so a disk that is too small says so now,
///   with nothing downloaded, rather than hours in. File systems that can't reserve get a
///   sparse file, as before.
/// - **Windows:** the file is made sparse first. Otherwise NTFS fills everything below the first
///   write with zeros before that write returns: the last of eight connections on a 4 GB file
///   would wait for 3.5 GB of zeros, tens of seconds on a hard disk, while the server gives up
///   on it.
/// - **macOS:** APFS files are sparse already.
pub(crate) fn preallocate(f: &File, size: u64) -> io::Result<()> {
    if size == 0 {
        return f.set_len(0);
    }
    #[cfg(target_os = "linux")]
    if let Ok(len) = libc::off_t::try_from(size) {
        use std::os::fd::AsRawFd;
        // SAFETY: a system call on a descriptor this function borrows; no memory is passed.
        if unsafe { libc::fallocate(f.as_raw_fd(), 0, 0, len) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // Anything but "this file system can't" is a real answer: no space, most often.
        if !matches!(e.raw_os_error(), Some(libc::EOPNOTSUPP) | Some(libc::ENOSYS) | Some(libc::EINVAL)) {
            return Err(e);
        }
    }
    #[cfg(windows)]
    if let Err(e) = set_sparse(f) {
        // FAT and exFAT have no sparse files; they zero-fill whatever is done.
        tracing::debug!("cannot make a part file sparse: {e}");
    }
    f.set_len(size)
}

#[cfg(windows)]
fn set_sparse(f: &File) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    // CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 49, METHOD_BUFFERED, FILE_SPECIAL_ACCESS)
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            in_buf: *const c_void,
            in_len: u32,
            out_buf: *mut c_void,
            out_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    let mut returned = 0u32;
    // SAFETY: the handle is borrowed from a live `File`; no buffers are passed (a null input
    // means "set sparse"), and the call is synchronous (no OVERLAPPED).
    let ok = unsafe {
        DeviceIoControl(f.as_raw_handle(), FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut())
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Rename `from` to `to`, failing with [`io::ErrorKind::AlreadyExists`] instead of replacing a
/// file already at `to`. A finished download must never destroy a file it did not create.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let (a, b) = (c_path(from)?, c_path(to)?);
        // SAFETY: two NUL-terminated paths that outlive the call.
        if unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // EINVAL: this file system can't refuse a replacement; check by hand below.
        if !matches!(e.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) {
            return Err(e);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let (a, b) = (c_path(from)?, c_path(to)?);
        // SAFETY: two NUL-terminated paths that outlive the call.
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if !matches!(e.raw_os_error(), Some(libc::ENOTSUP) | Some(libc::EINVAL)) {
            return Err(e);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let (a, b) = (wide(from), wide(to));
        // SAFETY: two NUL-terminated UTF-16 paths that outlive the call. Flags 0: no
        // MOVEFILE_REPLACE_EXISTING (which `std::fs::rename` passes) and no copying between
        // drives, so an existing `to` fails with ERROR_ALREADY_EXISTS.
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
    #[cfg(not(windows))]
    {
        // Where the system can't refuse for us, look first. Only a file created under that exact
        // name in the moment between the look and the rename could still be replaced.
        if to.symlink_metadata().is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        std::fs::rename(from, to)
    }
}

#[cfg(unix)]
fn c_path(p: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// The folder unfinished downloads wait in on a drive other than reIDM's data folder's: in the
/// download folder there, hidden, and gone when it is empty.
pub(crate) const BESIDE: &str = ".reidm-parts";

/// Whether `part`, a download's unfinished data, is in such a folder.
pub(crate) fn is_beside(part: &Path) -> bool {
    part.parent().is_some_and(|d| d.ends_with(BESIDE))
}

/// Take away the folder `part` was in, when it is one of those and nothing else is in it
/// (`remove_dir` refuses otherwise).
pub(crate) fn tidy(part: &Path) {
    if let Some(d) = part.parent().filter(|_| is_beside(part)) {
        let _ = std::fs::remove_dir(d);
    }
}

/// Make the folder of `part`, then do `open` in it. Another download that finishes in between
/// takes the folder away as empty: it is made again then.
fn in_its_folder<T>(part: &Path, open: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 0;
    loop {
        if let Some(d) = part.parent().filter(|d| !d.is_dir()) {
            std::fs::create_dir_all(d)?;
            #[cfg(windows)]
            if is_beside(part) {
                hide(d);
            }
        }
        match open() {
            Err(e) if e.kind() == io::ErrorKind::NotFound && tries < 5 => tries += 1,
            r => return r,
        }
    }
}

/// Make the unfinished data `part` of a new download, a file or a folder. One that is there
/// already is someone else's: that is an error.
pub(crate) fn create_part(part: &Path, folder: bool) -> io::Result<()> {
    in_its_folder(part, || if folder { std::fs::create_dir(part) } else { File::create_new(part).map(drop) })
}

/// Open the part file `part`, making it when it isn't there. With `some` of the download in it,
/// its folder beside the downloads can't have gone as empty: then its drive isn't connected, and
/// the download must wait for it rather than start again on whatever drive is there now.
pub(crate) fn open_part(part: &Path, some: bool) -> io::Result<File> {
    if some && is_beside(part) && !part.parent().is_some_and(Path::is_dir) {
        return Err(io::ErrorKind::NotFound.into());
    }
    in_its_folder(part, || std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(part))
}

#[cfg(windows)]
fn hide(dir: &Path) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileAttributesW(name: *const u16, attributes: u32) -> i32;
    }
    const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated path that outlives the call.
    unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
}

/// Whether the drive `path` is on fills a file with zeros up to where it is written: FAT and
/// exFAT, on USB sticks and memory cards. A connection that begins in the middle of a large file
/// would wait there until the server gives up on it.
pub(crate) fn fills_with_zeros(path: &Path) -> bool {
    let Some(p) = existing(path) else { return false };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let Ok(c) = c_path(p) else { return false };
        // SAFETY: a NUL-terminated path and a structure for the call to fill, read only when it did.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            const EXFAT: u32 = 0x2011_BAB0;
            st.f_type == libc::MSDOS_SUPER_MAGIC || st.f_type as u32 == EXFAT
        }
        #[cfg(target_os = "macos")]
        {
            let name: Vec<u8> = st.f_fstypename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
            matches!(&name[..], b"msdos" | b"exfat")
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::null_mut;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetVolumePathNameW(name: *const u16, volume: *mut u16, len: u32) -> i32;
            fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, longest: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
        }
        const FILE_SUPPORTS_SPARSE_FILES: u32 = 0x40;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut root, mut flags) = (vec![0u16; wide.len() + 8], 0u32);
        // SAFETY: NUL-terminated paths and buffers of the lengths given, all outliving the calls;
        // null where an answer isn't wanted.
        let known = unsafe {
            GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
                && GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0) != 0
        };
        known && flags & FILE_SUPPORTS_SPARSE_FILES == 0
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = p;
        false
    }
}

/// The nearest folder that exists at or above `path`: a download's folder may not have been
/// created yet, and the space that matters is that of the drive it will be on.
fn existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| !p.as_os_str().is_empty() && p.exists())
}

/// The space free to this user on the drive `path` is (or will be) on.
pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    let p = existing(path).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{} does not exist", path.display())))?;
    #[cfg(unix)]
    {
        let c = c_path(p)?;
        // SAFETY: a NUL-terminated path, and a zeroed struct the call fills in.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Blocks free to an unprivileged user (not the root reserve), in fragment-size units.
        #[allow(clippy::unnecessary_cast)]
        Ok((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut avail = 0u64;
        // SAFETY: a NUL-terminated path, one out-pointer to a local, and nulls for the rest.
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(avail)
    }
}

/// Which drive `path` is on, to tell whether two folders share one.
pub(crate) fn volume(path: &Path) -> Option<String> {
    let p = existing(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        p.metadata().ok().map(|m| m.dev().to_string())
    }
    #[cfg(windows)]
    {
        // The drive letter or `\\server\share` the path starts with.
        match p.components().next()? {
            std::path::Component::Prefix(pre) => Some(pre.as_os_str().to_string_lossy().to_ascii_lowercase()),
            _ => None,
        }
    }
}

/// How much of a part file of `size` bytes still needs space on the drive. Where the space
/// was reserved up front (Linux `fallocate`), nothing; where the file fills in as it is written
/// (sparse files), what is not written yet.
pub(crate) fn unreserved(part: &Path, size: u64, written: u64) -> u64 {
    #[cfg(unix)]
    if let Ok(m) = part.metadata() {
        use std::os::unix::fs::MetadataExt;
        return size.saturating_sub(m.blocks().saturating_mul(512));
    }
    let _ = part;
    size.saturating_sub(written)
}

/// An address as a browser records it next to a download: without a user name or password.
#[cfg(any(windows, test))]
fn public_url(raw: &str) -> Option<String> {
    let mut u = url::Url::parse(raw).ok()?;
    let _ = u.set_username("");
    let _ = u.set_password(None);
    Some(u.to_string())
}

/// The `Zone.Identifier` stream Windows reads to know a file came from the internet (zone 3),
/// and from where: what browsers write, and what SmartScreen and Office's Protected View act on.
#[cfg(any(windows, test))]
fn zone_identifier(url: &str, referrer: Option<&str>) -> String {
    let mut s = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
    if let Some(r) = referrer.and_then(public_url) {
        s.push_str(&format!("ReferrerUrl={r}\r\n"));
    }
    if let Some(u) = public_url(url) {
        s.push_str(&format!("HostUrl={u}\r\n"));
    }
    s
}

/// The `com.apple.quarantine` value macOS's Gatekeeper reads: "downloaded, not yet approved"
/// (0081), when, and by what.
#[cfg(any(target_os = "macos", test))]
fn quarantine_value(unix_secs: u64) -> String {
    format!("0081;{unix_secs:08x};reIDM;")
}

/// Whether the computer's policy lets programs mark what they download (*Do not preserve zone information in
/// file attachments* is off, as it is unless an administrator says otherwise).
#[cfg(windows)]
fn marks_wanted() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide(r"Software\Microsoft\Windows\CurrentVersion\Policies\Attachments"), wide("SaveZoneInformation"));
    ![HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().any(|root| {
        let (mut v, mut len) = (0u32, 4u32);
        // SAFETY: NUL-terminated names, and a value of `len` bytes, all outliving the call.
        let r = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut v).cast(), &mut len) };
        // 1: do not preserve.
        r == 0 && v == 1
    })
}

/// Mark a finished download as having come from the internet, as the browser that handed it
/// over would have: the system then warns before it runs, and opens documents in protected
/// mode. Without this, taking a download from the browser would quietly lower the user's
/// protection. A file system that can't hold the mark (FAT, a network share) just goes without.
///
/// Folders are left alone; a torrent's files are marked one by one.
pub(crate) fn mark_from_internet(path: &Path, url: &str, referrer: Option<&str>) {
    if !path.is_file() {
        return;
    }
    #[cfg(windows)]
    {
        if !marks_wanted() {
            return;
        }
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        // Writing the mark counts as a change to the file, whose date may be the server's or an
        // archive's.
        let dated = path.metadata().and_then(|m| m.modified());
        if let Err(e) = std::fs::write(std::path::PathBuf::from(ads), zone_identifier(url, referrer)) {
            tracing::debug!("cannot mark {} as downloaded: {e}", path.display());
        }
        if let Ok(t) = dated {
            let _ = set_date(path, t);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (url, referrer);
        let value = quarantine_value(crate::now_secs());
        if let (Ok(p), Ok(name)) = (c_path(path), std::ffi::CString::new("com.apple.quarantine")) {
            // SAFETY: NUL-terminated path and name, and a value buffer with its length, all
            // outliving the call.
            let r = unsafe { libc::setxattr(p.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
            if r != 0 {
                tracing::debug!("cannot mark {} as downloaded: {}", path.display(), io::Error::last_os_error());
            }
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (url, referrer);
}

/// Date the file at `path`.
pub(crate) fn set_date(path: &Path, at: std::time::SystemTime) -> io::Result<()> {
    std::fs::OpenOptions::new().write(true).open(path)?.set_modified(at)
}

/// [`mark_from_internet`] for every file in `dir`: what an archive held came from where the
/// archive did. Links are not followed.
pub(crate) fn mark_tree(dir: &Path, url: &str, referrer: Option<&str>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => mark_from_internet(&e.path(), url, referrer),
                _ => {}
            }
        }
    }
}

/// Move `path` — a file, or a folder with what is in it — to the Trash (the Recycle Bin on
/// Windows), where the user can get it back. When it can't go there, it fails and the file stays:
/// a removal the user meant to be undoable must never become a deletion without saying so.
///
/// Windows deletes outright a file too large for its Recycle Bin, as Explorer does after asking.
pub(crate) fn to_trash(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NO_UI, FO_DELETE, SHFILEOPSTRUCTW};
        // A list of paths, each ended by a NUL and the list by another.
        let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
        let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: from.as_ptr(), fFlags: (FOF_ALLOWUNDO | FOF_NO_UI) as u16, ..Default::default() };
        // SAFETY: `op` points at a double-NUL-terminated list that outlives the call; no window,
        // no other pointers.
        let r = unsafe { SHFileOperationW(&mut op) };
        if r != 0 || op.fAnyOperationsAborted != 0 {
            return Err(io::Error::other(format!("Windows could not move it to the Recycle Bin (error {r})")));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        let s = path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path is not valid UTF-8"))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| io::Error::other(e.localizedDescription().to_string()))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local").join("share")))
            .ok_or_else(|| io::Error::other("there is no home folder to hold the Trash"))?
            .join("Trash");
        freedesktop_trash(&path, &home, chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string())
    }
}

/// Fails unless `dir` is a real folder (not a link to one) of the user `uid`'s own.
#[cfg(all(unix, not(target_os = "macos")))]
fn belongs_to(dir: &Path, uid: u32) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = dir.symlink_metadata()?;
    if !m.is_dir() || m.uid() != uid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a folder of your own", dir.display())));
    }
    Ok(())
}

/// The freedesktop.org Trash (GNOME, KDE, Xfce…): the home Trash for a file on the same drive as
/// the home folder, otherwise that drive's own `.Trash-<uid>` at its top. Each item is moved into
/// `files/`, with a `.trashinfo` in `info/` saying where it was and when, so the file manager can
/// put it back.
#[cfg(all(unix, not(target_os = "macos")))]
fn freedesktop_trash(path: &Path, home: &Path, when: String) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let dev = path.symlink_metadata()?.dev();
    let on_drive = |p: &Path| existing(p).and_then(|e| e.metadata().ok()).is_some_and(|m| m.dev() == dev);
    // The Path a .trashinfo holds: absolute in the home Trash, relative to the drive's top in a
    // drive's own one.
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let at_home = on_drive(home);
    let (trash, recorded) = if at_home {
        (home.to_path_buf(), path.to_path_buf())
    } else {
        let top = path.ancestors().skip(1).take_while(|a| a.metadata().is_ok_and(|m| m.dev() == dev)).last().ok_or_else(|| io::Error::other("the drive's top folder can't be found"))?;
        (top.join(format!(".Trash-{uid}")), path.strip_prefix(top).map_err(io::Error::other)?.to_path_buf())
    };
    let (files, info) = (trash.join("files"), trash.join("info"));
    for d in [&trash, &files, &info] {
        match std::fs::DirBuilder::new().mode(0o700).recursive(d == &trash).create(d) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        // The top of a shared drive (or /tmp) is open to everyone: a Trash made there by someone
        // else, or a link to somewhere else, would hand them what the user deletes.
        if !at_home {
            belongs_to(d, uid)?;
        }
    }
    const KEEP: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    let entry = format!("[Trash Info]\nPath={}\nDeletionDate={when}\n", percent_encoding::percent_encode(recorded.as_os_str().as_bytes(), KEEP));
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nothing to move to the Trash"))?.to_string_lossy().into_owned();
    for n in 1..1000 {
        let unique = if n == 1 { name.clone() } else { format!("{name}.{n}") };
        let info_file = info.join(format!("{unique}.trashinfo"));
        // The info file is created first, and only if new: it claims the name.
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&info_file) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let moved = f.write_all(entry.as_bytes()).and_then(|_| rename_noreplace(path, &files.join(&unique)));
        match moved {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&info_file);
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
        }
    }
    Err(io::Error::other("the Trash has too many items of that name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn more_files_can_be_open_at_once() {
        let limits = || {
            let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) }, 0);
            (l.rlim_cur, l.rlim_max)
        };
        let (before, most) = limits();
        raise_open_files();
        assert_eq!(limits(), (before.max(most.min(10_240)), most));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_drive_s_trash_made_by_someone_else_or_leading_elsewhere_is_refused() {
        let base = std::env::temp_dir().join(format!("reidm-trash-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("mine")).unwrap();
        let uid = unsafe { libc::getuid() };
        assert!(belongs_to(&base.join("mine"), uid).is_ok());
        std::os::unix::fs::symlink(base.join("mine"), base.join("link")).unwrap();
        assert!(belongs_to(&base.join("link"), uid).is_err(), "a link, even to one's own folder");
        assert!(belongs_to(&base.join("mine"), uid.wrapping_add(1)).is_err(), "someone else's");
        assert!(belongs_to(&base.join("none"), uid).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// What Windows and macOS read before they run a program from the internet.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn everything_out_of_an_archive_is_marked_as_from_the_internet() {
        let base = std::env::temp_dir().join(format!("reidm-mark-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("b")).unwrap();
        let files = [base.join("setup.exe"), base.join("a").join("b").join("deep.exe")];
        for f in &files {
            std::fs::write(f, b"MZ").unwrap();
        }
        mark_tree(&base, "https://example.com/tools.zip", None);
        for f in &files {
            #[cfg(windows)]
            {
                let zone = std::fs::read_to_string(format!("{}:Zone.Identifier", f.display())).unwrap();
                assert!(zone.contains("ZoneId=3"), "{}: {zone}", f.display());
            }
            #[cfg(target_os = "macos")]
            {
                let out = std::process::Command::new("/usr/bin/xattr").arg(f).output().unwrap();
                assert!(String::from_utf8_lossy(&out.stdout).contains("com.apple.quarantine"), "{}", f.display());
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_trash_keeps_where_each_item_was_and_never_mixes_two_of_one_name() {
        let base = std::env::temp_dir().join(format!("reidm-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dl = base.join("Down loads");
        std::fs::create_dir_all(dl.join("Album")).unwrap();
        std::fs::write(dl.join("a b.iso"), b"first").unwrap();
        std::fs::write(dl.join("Album").join("one.flac"), b"song").unwrap();
        // The home Trash, here under the test's own folder (the same drive as the files).
        let t = base.join("data").join("Trash");
        freedesktop_trash(&dl.join("a b.iso"), &t, "2026-12-21T10:00:00".into()).unwrap();
        std::fs::write(dl.join("a b.iso"), b"second").unwrap();
        freedesktop_trash(&dl.join("a b.iso"), &t, "2026-12-21T10:01:00".into()).unwrap();
        freedesktop_trash(&dl.join("Album"), &t, "2026-12-21T10:02:00".into()).unwrap();
        assert!(!dl.join("a b.iso").exists() && !dl.join("Album").exists());
        assert_eq!(std::fs::read(t.join("files").join("a b.iso")).unwrap(), b"first");
        assert_eq!(std::fs::read(t.join("files").join("a b.iso.2")).unwrap(), b"second", "a second of the same name takes another");
        assert_eq!(std::fs::read(t.join("files").join("Album").join("one.flac")).unwrap(), b"song", "a folder goes whole");
        let info = std::fs::read_to_string(t.join("info").join("a b.iso.trashinfo")).unwrap();
        let want = format!("[Trash Info]\nPath={}/Down%20loads/a%20b.iso\nDeletionDate=2026-12-21T10:00:00\n", base.display());
        assert_eq!(info, want);
        assert!(freedesktop_trash(&dl.join("gone.iso"), &t, String::new()).is_err(), "nothing there: an error, not a silent success");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_zone_identifier_says_internet_and_drops_credentials() {
        let z = zone_identifier("https://user:secret@dl.example/a.exe?x=1", Some("https://dl.example/page"));
        assert_eq!(z, "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://dl.example/page\r\nHostUrl=https://dl.example/a.exe?x=1\r\n");
        assert_eq!(zone_identifier("not a url", None), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[test]
    fn the_quarantine_value_is_what_gatekeeper_reads() {
        assert_eq!(quarantine_value(0x6500_0000), "0081;65000000;reIDM;");
    }

    #[test]
    fn free_space_is_measured_for_folders_that_do_not_exist_yet() {
        let d = std::env::temp_dir();
        let free = free_space(&d.join("not-yet").join("deeper")).unwrap();
        assert!(free > 0);
        assert_eq!(volume(&d.join("not-yet")), volume(&d));
        let p = d.join(format!("reidm-unreserved-{}", std::process::id()));
        let f = std::fs::File::create(&p).unwrap();
        preallocate(&f, 4 << 20).unwrap();
        // Reserved (Linux) or sparse: either way, never more than the file's size is asked for,
        // and what is written is never asked for again.
        assert!(unreserved(&p, 4 << 20, 0) <= 4 << 20);
        write_at(&f, &vec![1u8; 1 << 20], 0).unwrap();
        assert!(unreserved(&p, 4 << 20, 1 << 20) <= 3 << 20);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_rename_never_replaces() {
        let d = std::env::temp_dir().join(format!("reidm-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"theirs").unwrap();
        assert_eq!(rename_noreplace(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), b"theirs");
        std::fs::remove_file(&b).unwrap();
        rename_noreplace(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
    }

    #[test]
    fn preallocation_sizes_the_file_and_keeps_what_is_written() {
        let p = std::env::temp_dir().join(format!("reidm-prealloc-{}", std::process::id()));
        let f = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&p).unwrap();
        write_at(&f, b"head", 0).unwrap();
        preallocate(&f, 3 << 20).unwrap();
        write_at(&f, b"tail", (3 << 20) - 4).unwrap();
        let got = std::fs::read(&p).unwrap();
        assert_eq!(got.len(), 3 << 20);
        assert_eq!(&got[..4], b"head");
        assert_eq!(&got[got.len() - 4..], b"tail");
        let _ = std::fs::remove_file(&p);
    }
}
