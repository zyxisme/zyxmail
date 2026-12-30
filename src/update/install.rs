//! Stage beside the running program. Never unpack archive paths into a directory.
use super::BINARY;
use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use std::{
    fs::{self, File, Metadata},
    io::{Read, copy},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;

const BINARY_LIMIT: u64 = 128 * 1024 * 1024;

struct Target {
    path: PathBuf,
    dir: File,
    // Pin the inode until activation so unlink/recreate cannot reuse its number.
    _original: File,
    metadata: Metadata,
}

fn previous(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".previous");
    PathBuf::from(name)
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.ino() == b.ino() && a.dev() == b.dev()
}

fn executable(meta: &Metadata) -> bool {
    meta.is_file() && meta.mode() & 0o7022 == 0 && meta.mode() & 0o100 != 0
}

impl Target {
    fn open(path: PathBuf) -> Result<Self> {
        let dir = File::open(path.parent().context("install directory")?)?;
        dir.try_lock()?;
        ensure!(dir.metadata()?.mode() & 0o022 == 0, "unsafe directory");
        let metadata = path.symlink_metadata()?;
        ensure!(executable(&metadata), "unsafe executable");
        let original = File::open(&path)?;
        ensure!(
            same_file(&metadata, &original.metadata()?),
            "changed executable"
        );
        Ok(Self {
            _original: original,
            path,
            dir,
            metadata,
        })
    }

    fn running() -> Result<Self> {
        let target = Self::open(std::env::current_exe()?)?;
        ensure!(
            same_file(&target.metadata, &fs::metadata("/proc/self/exe")?),
            "changed executable"
        );
        Ok(target)
    }

    fn replace(&self, from: &Path) -> Result<()> {
        let next = from.symlink_metadata()?;
        ensure!(
            executable(&next)
                && next.uid() == self.metadata.uid()
                && next.gid() == self.metadata.gid()
                && same_file(&self.metadata, &self.path.symlink_metadata()?),
            "unsafe replacement"
        );
        fs::rename(from, &self.path)?;
        // After rename the new version is already active on disk.
        if self.dir.sync_all().is_err() {
            eprintln!("更新已替换，但目录同步失败");
        }
        Ok(())
    }
}

fn extract(bytes: &[u8], dest: &Path) -> Result<()> {
    let reader = GzDecoder::new(bytes).take(BINARY_LIMIT + 1024 * 1024);
    let mut archive = tar::Archive::new(reader);
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path_bytes().as_ref() != BINARY.as_bytes() {
            continue;
        }
        ensure!(
            !found
                && entry.header().entry_type().is_file()
                && (1..=BINARY_LIMIT).contains(&entry.size()),
            "invalid executable entry"
        );
        let mut file = File::create_new(dest)?;
        ensure!(
            copy(&mut entry, &mut file)? == entry.size(),
            "short executable"
        );
        file.sync_all()?;
        found = true;
    }
    ensure!(found, "missing executable");
    Ok(())
}

struct Staged {
    target: Target,
    work: TempDir,
}

impl Staged {
    fn unpack(target: Target, bytes: &[u8]) -> Result<Self> {
        let work = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(target.path.parent().context("directory")?)?;
        let path = work.path().join(BINARY);
        extract(bytes, &path)?;
        fs::set_permissions(&path, target.metadata.permissions())?;
        Ok(Self { target, work })
    }

    async fn probe(&self, version: &str) -> Result<()> {
        let mut command = tokio::process::Command::new(self.work.path().join(BINARY));
        let output = command
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let probe = tokio::time::timeout(Duration::from_secs(15), output).await??;
        ensure!(
            probe.status.success() && probe.stdout == format!("{version}\n").as_bytes(),
            "wrong binary"
        );
        Ok(())
    }

    fn activate(self) -> Result<PathBuf> {
        let old = self.work.path().join("previous");
        let backup = previous(&self.target.path);
        if let Ok(meta) = backup.symlink_metadata() {
            ensure!(
                executable(&meta) && meta.uid() == self.target.metadata.uid(),
                "unsafe backup"
            );
        }
        fs::hard_link(&self.target.path, &old)?;
        ensure!(
            same_file(&self.target.metadata, &old.symlink_metadata()?),
            "changed executable"
        );
        fs::rename(old, backup)?;
        self.target.dir.sync_all()?;
        self.target.replace(&self.work.path().join(BINARY))?;
        Ok(self.target.path)
    }
}

pub(super) async fn install(bytes: Vec<u8>, version: &str) -> Result<PathBuf> {
    let staged =
        tokio::task::spawn_blocking(move || Staged::unpack(Target::running()?, &bytes)).await??;
    staged.probe(version).await?;
    staged.activate()
}

// Run only after the old runtime has dropped all listeners, tasks and database handles.
pub(crate) fn restart(path: &Path) -> Result<()> {
    let _ = Command::new(path).args(["serve", "--updated"]).exec();
    restore(Target::open(path.to_owned()))
}

pub(crate) fn recover() -> Result<()> {
    restore(Target::running())
}

fn restore(target: Result<Target>) -> Result<()> {
    let target = target.map_err(|_| anyhow::anyhow!("回退检查失败"))?;
    target
        .replace(&previous(&target.path))
        .map_err(|_| anyhow::anyhow!("回退失败"))?;
    eprintln!("新版启动失败，已回退；本次运行暂停自动安装");
    let _ = Command::new(&target.path)
        .args(["serve", "--recovered"])
        .exec();
    bail!("回退后启动失败")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};

    fn archive(entries: &[(&str, EntryType)]) -> Vec<u8> {
        let mut writer = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(path, kind) in entries {
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            let bytes = super::super::VERSION.as_bytes();
            header.set_size(bytes.len() as u64);
            writer.append_data(&mut header, path, bytes).unwrap();
        }
        writer.into_inner().unwrap().finish().unwrap()
    }

    fn installed(dir: &TempDir) -> PathBuf {
        let path = dir.path().join(BINARY);
        fs::write(&path, BINARY).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn install_is_atomic_and_can_restore_previous() {
        let dir = tempfile::tempdir().unwrap();
        let path = installed(&dir);
        let bytes = archive(&[
            ("README.md", EntryType::Regular),
            (BINARY, EntryType::Regular),
        ]);
        let staged = Staged::unpack(Target::open(path.clone()).unwrap(), &bytes).unwrap();
        assert!(Target::open(path.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), BINARY);
        staged.activate().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), super::super::VERSION);
        assert_eq!(fs::read_to_string(previous(&path)).unwrap(), BINARY);
        assert!(!dir.path().join("README.md").exists());
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o755);
        Target::open(path.clone())
            .unwrap()
            .replace(&previous(&path))
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), BINARY);
        assert!(!previous(&path).exists());
    }

    #[tokio::test]
    async fn failures_do_not_change_installed_program() {
        let dir = tempfile::tempdir().unwrap();
        let path = installed(&dir);
        let open = || Target::open(path.clone()).unwrap();
        let entry = (BINARY, EntryType::Regular);
        for bytes in [
            vec![],
            archive(&[]),
            archive(&[entry, entry]),
            archive(&[(BINARY, EntryType::Symlink)]),
        ] {
            assert!(Staged::unpack(open(), &bytes).is_err());
        }
        let staged = Staged::unpack(open(), &archive(&[entry])).unwrap();
        assert!(staged.probe(super::super::VERSION).await.is_err());
        drop(staged);
        assert_eq!(fs::read_to_string(&path).unwrap(), BINARY);
        assert!(!previous(&path).exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn reject_unsafe_targets_and_stale_staging() {
        let dir = tempfile::tempdir().unwrap();
        let path = installed(&dir);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(Target::open(link).is_err());
        let staged = Staged::unpack(
            Target::open(path.clone()).unwrap(),
            &archive(&[(BINARY, EntryType::Regular)]),
        )
        .unwrap();
        fs::remove_file(&path).unwrap();
        installed(&dir);
        assert!(staged.activate().is_err());
        assert!(!previous(&path).exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), BINARY);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Target::open(path).is_err());
    }
}
