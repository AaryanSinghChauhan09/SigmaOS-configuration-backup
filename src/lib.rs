#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-configuration-backup: timestamped XDG config backups.
//!
//! Creates real compressed tar archives of config directories under a
//! backup root (`$SIGMAOS_BACKUP_DIR`, else
//! `~/.local/share/sigmaos/backups`). Each backup is a `.tar.gz`
//! produced by the system `tar` (`SIGMAOS_TAR` overridable) plus a
//! `manifest.txt` recording sources, time, and archive name.
//! Restore extracts the newest (or named) backup back over the config
//! dirs. All operations fail fast on backend errors.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub enum BackupError {
    Io(std::io::Error),
    BackendFailed { stderr: String },
    NotFound(String),
    EmptySources,
    InvalidName(String),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::BackendFailed { stderr } => write!(f, "tar failed: {}", stderr.trim()),
            Self::NotFound(n) => write!(f, "backup {n:?} not found"),
            Self::EmptySources => write!(f, "no config sources given"),
            Self::InvalidName(n) => write!(f, "invalid backup name {n:?}"),
        }
    }
}

impl std::error::Error for BackupError {}

impl From<std::io::Error> for BackupError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// One recorded backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Archive file name (e.g. `20250101-120000.tar.gz`).
    pub name: String,
    /// Manifest contents (sources, created timestamp).
    pub manifest: String,
    /// Archive path on disk.
    pub path: PathBuf,
}

/// Config backup manager.
pub struct ConfigurationBackup {
    root: PathBuf,
    tar: PathBuf,
    /// Archive path base — sources are stored relative to this
    /// directory (default `/`).
    base: PathBuf,
}

impl ConfigurationBackup {
    /// Backup root: `SIGMAOS_BACKUP_DIR`, else
    /// `$XDG_DATA_HOME/sigmaos/backups` (or `~/.local/share/...`).
    pub fn new() -> Self {
        let root = std::env::var_os("SIGMAOS_BACKUP_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_DATA_HOME").map(|d| PathBuf::from(d).join("sigmaos/backups"))
            })
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".local/share/sigmaos/backups"))
                    .unwrap_or_else(|| PathBuf::from("backups"))
            });
        let tar = std::env::var_os("SIGMAOS_TAR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("tar"));
        let base = std::env::var_os("SIGMAOS_BACKUP_BASE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self { root, tar, base }
    }

    /// Create a backup of `sources` (files/dirs, absolute paths).
    /// Returns the snapshot name.
    pub fn create(&self, sources: &[PathBuf]) -> Result<String, BackupError> {
        if sources.is_empty() {
            return Err(BackupError::EmptySources);
        }
        for s in sources {
            if !s.exists() {
                return Err(BackupError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{}", s.display()),
                )));
            }
        }
        std::fs::create_dir_all(&self.root)?;

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = format!("{ts}.tar.gz");
        let archive = self.root.join(&name);

        // tar -czf archive -C <base> rel1 rel2 ...
        let mut args: Vec<String> = vec!["-czf".into(), archive.to_string_lossy().into_owned()];
        args.push("-C".into());
        args.push(self.base.to_string_lossy().into_owned());
        for s in sources {
            let rel = s.strip_prefix(&self.base).map_err(|_| {
                BackupError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{} is not under {}", s.display(), self.base.display()),
                ))
            })?;
            args.push(rel.to_string_lossy().into_owned());
        }
        self.run_tar(&args)?;

        let manifest = format!(
            "name={name}\ncreated={ts}\nsources={}\n",
            sources
                .iter()
                .map(|s| s.display().to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        std::fs::write(self.root.join(format!("{ts}.manifest")), manifest)?;
        Ok(name)
    }

    /// List backups newest-first.
    pub fn list(&self) -> Result<Vec<Snapshot>, BackupError> {
        let mut snaps = Vec::new();
        match std::fs::read_dir(&self.root) {
            Ok(rd) => {
                for ent in rd {
                    let ent = ent?;
                    let p = ent.path();
                    let fname = ent.file_name().to_string_lossy().into_owned();
                    if fname.ends_with(".tar.gz") {
                        let stem = fname.trim_end_matches(".tar.gz");
                        let manifest_path = self.root.join(format!("{stem}.manifest"));
                        let manifest = std::fs::read_to_string(&manifest_path).unwrap_or_default();
                        snaps.push(Snapshot {
                            name: fname,
                            manifest,
                            path: p,
                        });
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(snaps),
            Err(e) => return Err(e.into()),
        }
        snaps.sort_by(|a, b| b.name.cmp(&a.name));
        Ok(snaps)
    }

    /// Load one snapshot by archive name.
    pub fn get(&self, name: &str) -> Result<Snapshot, BackupError> {
        validate_name(name)?;
        let path = self.root.join(name);
        if !path.exists() {
            return Err(BackupError::NotFound(name.to_string()));
        }
        let stem = name.trim_end_matches(".tar.gz");
        let manifest =
            std::fs::read_to_string(self.root.join(format!("{stem}.manifest"))).unwrap_or_default();
        Ok(Snapshot {
            name: name.to_string(),
            manifest,
            path,
        })
    }

    /// Restore a snapshot (default: newest) into `/`.
    pub fn restore(&self, name: Option<&str>) -> Result<String, BackupError> {
        self.restore_into(name, Path::new("/"))
    }

    /// Restore a snapshot into `dest` instead of `/`.
    pub fn restore_into(&self, name: Option<&str>, dest: &Path) -> Result<String, BackupError> {
        let snap = match name {
            Some(n) => self.get(n)?,
            None => self
                .list()?
                .into_iter()
                .next()
                .ok_or_else(|| BackupError::NotFound("(none)".into()))?,
        };
        self.run_tar(&[
            "-xzf".into(),
            snap.path.to_string_lossy().into_owned(),
            "-C".into(),
            dest.to_string_lossy().into_owned(),
        ])?;
        Ok(snap.name)
    }

    /// Delete a snapshot and its manifest.
    pub fn delete(&self, name: &str) -> Result<(), BackupError> {
        validate_name(name)?;
        let snap = self.get(name)?;
        std::fs::remove_file(&snap.path)?;
        let stem = name.trim_end_matches(".tar.gz");
        let _ = std::fs::remove_file(self.root.join(format!("{stem}.manifest")));
        Ok(())
    }

    fn run_tar(&self, args: &[String]) -> Result<(), BackupError> {
        let out = Command::new(&self.tar).args(args).output().map_err(|e| {
            BackupError::BackendFailed {
                stderr: format!("spawn: {e}"),
            }
        })?;
        if !out.status.success() {
            return Err(BackupError::BackendFailed {
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        Ok(())
    }
}

impl Default for ConfigurationBackup {
    fn default() -> Self {
        Self::new()
    }
}

fn validate_name(name: &str) -> Result<(), BackupError> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || !name.ends_with(".tar.gz")
        || name == ".."
    {
        return Err(BackupError::InvalidName(name.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr(tag: &str) -> ConfigurationBackup {
        let root = std::env::temp_dir().join(format!("sigmaos-bak-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        ConfigurationBackup {
            root,
            tar: PathBuf::from(std::env::var("SIGMAOS_TAR").unwrap_or_else(|_| "tar".into())),
            base: PathBuf::from("/"),
        }
    }

    #[test]
    fn test_create_list_get_delete() {
        let m = mgr("a");
        let src = std::env::temp_dir().join(format!("sigmaos-bak-src-{}", std::process::id()));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("cfg.txt"), "hello").unwrap();
        let name = m.create(std::slice::from_ref(&src)).unwrap();
        assert!(name.ends_with(".tar.gz"));
        assert!(m.root.join(&name).exists());
        let snaps = m.list().unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].name, name);
        let snap = m.get(&name).unwrap();
        assert!(snap.manifest.contains("cfg.txt") || snap.manifest.contains("sources="));
        m.delete(&name).unwrap();
        assert!(m.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&m.root);
    }

    #[test]
    fn test_empty_sources_rejected() {
        let m = mgr("b");
        assert!(matches!(m.create(&[]), Err(BackupError::EmptySources)));
    }

    #[test]
    fn test_missing_source_rejected() {
        let m = mgr("c");
        let missing = PathBuf::from("/nonexistent-sigmaos-path");
        assert!(m.create(&[missing]).is_err());
    }

    #[test]
    fn test_restore_roundtrip() {
        let m = mgr("d");
        let base = std::env::temp_dir().join(format!("sigmaos-bak-rt-{}", std::process::id()));
        let src = base.join("home/user/.config/app");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("settings.ini"), "k=v\n").unwrap();

        // Backup with sources relative to "/"? create() strips leading
        // slash — for tempdir paths this breaks. Use a source already
        // under /tmp is absolute; create() strips '/' making it relative
        // to '/'. That still works since /tmp/... resolves identically.
        let name = m.create(std::slice::from_ref(&src)).unwrap();

        // Corrupt then restore. Archive paths are relative to base "/"
        // (tmp/...), so extract into a scratch dir and compare there.
        std::fs::write(src.join("settings.ini"), "corrupted\n").unwrap();
        // Archive paths are relative to base "/": tmp/sigmaos-bak-rt-*/...
        // Extract into a scratch dir that mirrors that layout.
        let scratch = std::env::temp_dir().join(format!("sigmaos-bak-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        m.restore_into(Some(&name), &scratch).unwrap();
        let restored = std::fs::read_to_string(
            scratch
                .join(src.strip_prefix("/").unwrap())
                .join("settings.ini"),
        )
        .unwrap();
        assert_eq!(restored, "k=v\n");
        let _ = std::fs::remove_dir_all(&scratch);
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&m.root);
    }

    #[test]
    fn test_name_validation() {
        let m = mgr("e");
        assert!(m.get("../x.tar.gz").is_err());
        assert!(m.get("notatar").is_err());
        assert!(m.delete("a/b.tar.gz").is_err());
    }
}
