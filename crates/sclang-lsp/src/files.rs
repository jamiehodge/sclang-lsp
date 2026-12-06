//! Reading source and help files, with the limits a folder from anywhere needs.
//!
//! The server reads whatever `.sc` and `.schelp` files the folders it indexes
//! contain, and a folder can come from anyone: a cloned repository, a quark.
//! A file there can be a symlink to `/dev/zero`, which reads until memory runs
//! out, or to `/proc/self/fd/0`, which is this server's own LSP input. So a
//! file is read only if it is a regular file, symlinked or not, and only up to
//! a size no real source or help file comes near.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// The largest file read. The biggest file in the stock class library is
/// under 200 KB.
pub const MAX_BYTES: u64 = 8 << 20;

/// The whole file, if it is a regular file of at most [`MAX_BYTES`].
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    // Checked before opening as well as after: opening a FIFO would block
    // until something writes to it.
    regular(&std::fs::metadata(path)?)?;
    let file = File::open(path)?;
    regular(&file.metadata()?)?;

    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("larger than {MAX_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

/// As [`read`], as UTF-8.
pub fn read_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write `contents` to `path`, creating its directories private to this user.
///
/// The file is written beside the target under a fresh name and renamed over
/// it, so a symlink planted at `path` is replaced rather than followed, and
/// an editor never opens a half-written page. Help pages are opened to be
/// evaluated, so what lands here has to be what the server wrote.
pub fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent directory"))?;
    private_dir_builder().create(dir)?;

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for attempt in 0..16 {
        let staged = dir.join(format!(".{name}.{}.{attempt}.tmp", std::process::id()));
        // `create_new` is O_EXCL: it fails rather than follow a symlink or
        // reuse a file someone else made.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&staged) {
            Ok(mut file) => {
                let written = io::Write::write_all(&mut file, contents.as_bytes())
                    .and_then(|()| std::fs::rename(&staged, path));
                if written.is_err() {
                    let _ = std::fs::remove_file(&staged);
                }
                return written;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name to stage the file under",
    ))
}

/// Creates missing directories, readable and writable by this user only.
pub fn private_dir_builder() -> std::fs::DirBuilder {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

fn regular(meta: &std::fs::Metadata) -> io::Result<()> {
    if meta.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_regular_file() {
        let dir = std::env::temp_dir().join(format!("sclang-lsp-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("A.sc");
        std::fs::write(&file, "A { }").unwrap();
        assert_eq!(read_to_string(&file).unwrap(), "A { }");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn writing_replaces_a_planted_symlink_instead_of_following_it() {
        let dir = std::env::temp_dir().join(format!("sclang-lsp-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "untouched").unwrap();
        let page = dir.join("Classes").join("SinOsc.scd");
        std::fs::create_dir_all(page.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&page);
        std::os::unix::fs::symlink(&victim, &page).unwrap();

        write_private(&page, "// help").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(std::fs::symlink_metadata(&page).unwrap().is_file());
        assert_eq!(std::fs::read_to_string(&page).unwrap(), "// help");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_devices_and_symlinks_to_them() {
        assert!(read(Path::new("/dev/zero")).is_err());
        let dir = std::env::temp_dir().join(format!("sclang-lsp-devlink-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("Zero.sc");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/dev/zero", &link).unwrap();
        assert!(read(&link).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
