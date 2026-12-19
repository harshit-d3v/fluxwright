//! Optional Linux Fontconfig fallback for read-only homes. Scope the cache to
//! one engine. No profile data or Chromium HTTP cache is shared between jobs.
#[cfg(target_os = "linux")]
use std::path::Path;

#[derive(Default)]
pub struct LaunchCache {
    #[cfg(target_os = "linux")]
    fonts: std::sync::OnceLock<Option<tempfile::TempDir>>,
}

#[cfg(target_os = "linux")]
impl LaunchCache {
    pub(crate) fn configure(&self, cmd: &mut tokio::process::Command) {
        if ["FONTCONFIG_FILE", "FONTCONFIG_PATH", "FONTCONFIG_SYSROOT"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return;
        }
        let dir = self.fonts.get_or_init(|| {
            let root = std::env::var_os("XDG_CACHE_HOME")
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|p| Path::new(&p).join(".cache")))?;
            if !root.is_absolute()
                || writable_parent(&root.join("fontconfig"))
                || !Path::new("/etc/fonts/fonts.conf").is_file()
            {
                return None;
            }
            let dir = tempfile::Builder::new()
                .prefix(&format!("fluxwright-{}-fonts-", std::process::id()))
                .tempdir()
                .ok()?;
            write_config(dir.path()).ok()?;
            Some(dir)
        });
        if let Some(dir) = dir {
            cmd.env("FONTCONFIG_FILE", dir.path().join("fonts.conf"));
        }
    }
}

#[cfg(target_os = "linux")]
fn writable_parent(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    for ancestor in path.ancestors() {
        if ancestor.exists() {
            let Ok(name) = std::ffi::CString::new(ancestor.as_os_str().as_bytes()) else {
                return true;
            };
            // SAFETY: name remains a valid NUL-terminated path for this call.
            return unsafe { libc::access(name.as_ptr(), libc::W_OK | libc::X_OK) == 0 };
        }
    }
    true
}

#[cfg(target_os = "linux")]
fn write_config(dir: &Path) -> std::io::Result<()> {
    let path = dir.canonicalize()?;
    let Some(path) = path.to_str().filter(|s| !s.chars().any(char::is_control)) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let path = path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    std::fs::write(dir.join("fonts.conf"), format!(
        "<fontconfig><include>/etc/fonts/fonts.conf</include><cachedir>{path}</cachedir></fontconfig>\n"
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn missing_cache_in_writable_home_does_not_need_a_fallback() {
        let dir = tempfile::tempdir().unwrap();
        assert!(writable_parent(&dir.path().join(".cache/fontconfig")));
    }

    #[test]
    fn private_cache_extends_system_config_and_escapes_paths() {
        let dir = tempfile::Builder::new()
            .prefix("A&B<test>")
            .tempdir()
            .unwrap();
        let root = dir.path().to_owned();
        write_config(&root).unwrap();
        let config = std::fs::read_to_string(root.join("fonts.conf")).unwrap();
        assert!(config.contains("<include>/etc/fonts/fonts.conf</include>"));
        assert!(config.contains("A&amp;B&lt;test&gt;"));
        let cache = LaunchCache::default();
        cache.fonts.set(Some(dir)).unwrap();
        drop(cache);
        assert!(!root.exists());
    }
}
