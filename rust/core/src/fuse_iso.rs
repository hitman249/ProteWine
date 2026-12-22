//! FUSE-монтирование ISO9660-образов средствами приложения (без fuseiso).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use fuser::{
    BackgroundSession, Config, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags,
    Generation, INodeNo, MountOption, OpenFlags, ReplyAttr, ReplyData, ReplyDirectory,
    ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, Request, SessionACL, LockOwner,
};

use crate::isofs::{IsoFs, IsoNode, NodeKind};

const ATTR_TTL: Duration = Duration::from_secs(1);
const GENERATION: Generation = Generation(0);

static SESSIONS: OnceLock<Mutex<HashMap<String, BackgroundSession>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<String, BackgroundSession>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn mount_key(mountpoint: &str) -> String {
    std::fs::canonicalize(mountpoint)
        .unwrap_or_else(|_| PathBuf::from(mountpoint))
        .to_string_lossy()
        .into_owned()
}

/// Разобрать версию FUSE-хелпера из вывода `fusermount3 -V` / `fusermount -V`.
fn parse_fusermount_version(output: &str) -> Option<(u32, u32)> {
    let line = output.lines().find(|line| line.contains("version:"))?;
    let rest = line.split_once("version:")?.1.trim();
    let mut parts = rest.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    Some((major, minor))
}

/// `MountOption::AutoUnmount` с `SessionACL::Owner` требует fusermount3 >= 3.15.
/// На старом хелпере монтируем без auto_unmount, чтобы не ломать запуск.
fn supports_auto_unmount() -> bool {
    use std::process::Command;

    let mut candidates: Vec<std::ffi::OsString> = Vec::new();
    if let Some(path) = std::env::var_os("FUSERMOUNT_PATH") {
        candidates.push(path);
    } else {
        for bin in [
            "fusermount3",
            "fusermount",
            "/sbin/fusermount3",
            "/bin/fusermount3",
            "/sbin/fusermount",
            "/bin/fusermount",
        ] {
            candidates.push(bin.into());
        }
    }

    for candidate in candidates {
        let Ok(output) = Command::new(&candidate).arg("-V").output() else {
            continue;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        return parse_fusermount_version(&text)
            .map(|version| version >= (3, 15))
            .unwrap_or(false);
    }
    false
}

fn file_type_of(kind: NodeKind) -> FileType {
    match kind {
        NodeKind::File => FileType::RegularFile,
        NodeKind::Directory => FileType::Directory,
        NodeKind::Symlink => FileType::Symlink,
    }
}

fn attr_of(node: &IsoNode) -> FileAttr {
    FileAttr {
        ino: INodeNo(node.ino),
        size: node.size,
        blocks: node.size.div_ceil(512),
        atime: node.atime,
        mtime: node.mtime,
        ctime: node.ctime,
        crtime: UNIX_EPOCH,
        kind: file_type_of(node.kind),
        perm: node.perm,
        nlink: node.nlink,
        uid: node.uid,
        gid: node.gid,
        rdev: 0,
        blksize: 2048,
        flags: 0,
    }
}

struct IsoFuseFs {
    volume: IsoFs,
}

impl IsoFuseFs {
    fn node_or_none(&self, ino: INodeNo) -> Option<IsoNode> {
        self.volume.node(ino.0)
    }
}

impl Filesystem for IsoFuseFs {
    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let bytes = name.as_bytes();
        if bytes == b"." {
            match self.node_or_none(parent) {
                Some(node) => reply.entry(&ATTR_TTL, &attr_of(&node), GENERATION),
                None => reply.error(Errno::ENOENT),
            }
            return;
        }
        if bytes == b".." {
            match self.node_or_none(parent) {
                Some(node) => match self.node_or_none(INodeNo(node.parent)) {
                    Some(parent_node) => reply.entry(&ATTR_TTL, &attr_of(&parent_node), GENERATION),
                    None => reply.error(Errno::ENOENT),
                },
                None => reply.error(Errno::ENOENT),
            }
            return;
        }

        match self.volume.lookup(parent.0, bytes) {
            Ok(Some(node)) => reply.entry(&ATTR_TTL, &attr_of(&node), GENERATION),
            Ok(None) => reply.error(Errno::ENOENT),
            Err(error) => {
                log::error!("isofs lookup failed: {error:#}");
                reply.error(Errno::EIO);
            }
        }
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        match self.node_or_none(ino) {
            Some(node) => reply.attr(&ATTR_TTL, &attr_of(&node)),
            None => reply.error(Errno::ENOENT),
        }
    }

    fn readlink(&self, _req: &Request, ino: INodeNo, reply: ReplyData) {
        match self.volume.readlink(ino.0) {
            Ok(target) => reply.data(&target),
            Err(error) => {
                log::error!("isofs readlink failed: {error:#}");
                reply.error(Errno::EINVAL);
            }
        }
    }

    fn open(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, _kill: bool, reply: ReplyOpen) {
        match self.node_or_none(ino) {
            Some(node) if node.kind != NodeKind::Directory => {
                reply.opened(FileHandle(0), FopenFlags::empty());
            }
            Some(_) => reply.error(Errno::EISDIR),
            None => reply.error(Errno::ENOENT),
        }
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        match self.volume.read_file(ino.0, offset, size) {
            Ok(data) => reply.data(&data),
            Err(error) => {
                log::error!("isofs read failed: {error:#}");
                reply.error(Errno::EIO);
            }
        }
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        match self.node_or_none(ino) {
            Some(node) if node.kind == NodeKind::Directory => {
                reply.opened(FileHandle(0), FopenFlags::empty());
            }
            Some(_) => reply.error(Errno::ENOTDIR),
            None => reply.error(Errno::ENOENT),
        }
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let entries = match self.volume.readdir(ino.0) {
            Ok(entries) => entries,
            Err(error) => {
                log::error!("isofs readdir failed: {error:#}");
                reply.error(Errno::EIO);
                return;
            }
        };

        for (index, entry) in entries.iter().enumerate().skip(offset as usize) {
            let next_offset = (index + 1) as u64;
            if reply.add(
                INodeNo(entry.ino),
                next_offset,
                file_type_of(entry.kind),
                OsStr::from_bytes(&entry.name),
            ) {
                break;
            }
        }
        reply.ok();
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        reply.statfs(0, 0, 0, 0, 0, 2048, 255, 2048);
    }
}

/// Смонтировать образ в `mountpoint` силами приложения.
pub fn mount_image(image: &str, mountpoint: &str) -> Result<()> {
    let volume = IsoFs::open(image).with_context(|| format!("open image {image}"))?;
    let mount_path = Path::new(mountpoint);
    if !mount_path.is_dir() {
        bail!("mountpoint is not a directory: {mountpoint}");
    }

    let key = mount_key(mountpoint);
    let mut map = sessions().lock().map_err(|_| anyhow!("ISO sessions mutex poisoned"))?;
    if let Some(old) = map.remove(&key) {
        let _ = old.umount_and_join();
    }

    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::RO,
        MountOption::FSName("protewine-iso".to_string()),
        MountOption::Subtype("protewine-iso".to_string()),
    ];
    if supports_auto_unmount() {
        config.mount_options.push(MountOption::AutoUnmount);
    }
    config.acl = SessionACL::Owner;
    config.n_threads = Some(1);
    let session = fuser::spawn_mount(IsoFuseFs { volume }, mountpoint, &config)
        .with_context(|| format!("mount {mountpoint}"))?;
    map.insert(key, session);
    Ok(())
}

/// Размонтировать ранее смонтированный образ. Неизвестный mountpoint — не ошибка.
pub fn unmount_image(mountpoint: &str) -> Result<()> {
    let key = mount_key(mountpoint);
    let session = sessions()
        .lock()
        .map_err(|_| anyhow!("ISO sessions mutex poisoned"))?
        .remove(&key);
    if let Some(session) = session {
        session
            .umount_and_join()
            .with_context(|| format!("unmount {mountpoint}"))?;
    }
    Ok(())
}

/// Снять все активные FUSE-сессии процесса. Идемпотентно; вызывается при
/// завершении runtime даже если JS не успел выполнить свой shutdown.
pub fn unmount_all() {
    let sessions: Vec<(String, BackgroundSession)> = match sessions().lock() {
        Ok(mut map) => map.drain().collect(),
        Err(_) => {
            log::error!("isofs: session mutex poisoned");
            return;
        }
    };

    for (mountpoint, session) in sessions {
        if let Err(error) = session.umount_and_join() {
            log::warn!("isofs: unmount {mountpoint} failed: {error:#}");
        }
    }
}

/// Проверить, смонтирован ли образ в этой точке.
pub fn is_mounted(mountpoint: &str) -> bool {
    sessions()
        .lock()
        .map(|map| map.contains_key(&mount_key(mountpoint)))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fusermount_version() {
        assert_eq!(parse_fusermount_version("fusermount3 version: 3.18.2"), Some((3, 18)));
        assert_eq!(parse_fusermount_version("fusermount version: 2.9.9"), Some((2, 9)));
        assert_eq!(parse_fusermount_version("no version here"), None);
    }
}
