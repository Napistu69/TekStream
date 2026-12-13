//! Where stream keys live. Never in scene or profile files, never in logs.
//!
//! Windows: Windows Credential Manager (CredWriteW / CredReadW / CredDeleteW), as a "generic"
//! credential named "TekStream/stream-key/<profile>", protected by your Windows sign-in.
//! Linux (v0.1 fallback): a file readable only by you (mode 0600) in TekStream's data folder.
//! Tests use MemoryStore.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub const TARGET_PREFIX: &str = "TekStream/stream-key/";

pub fn target_name(profile: &str) -> String {
    let clean: String = profile.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(64).collect();
    format!("{TARGET_PREFIX}{}", if clean.is_empty() { "default".into() } else { clean })
}

pub trait KeyStore: Send + Sync {
    fn set(&self, profile: &str, secret: &str) -> crate::Result<()>;
    fn get(&self, profile: &str) -> crate::Result<Option<String>>;
    fn delete(&self, profile: &str) -> crate::Result<()>;
    /// Plain words for Settings: where the key is kept.
    fn describe(&self) -> String;
}

#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<HashMap<String, String>>,
}

impl KeyStore for MemoryStore {
    fn set(&self, profile: &str, secret: &str) -> crate::Result<()> {
        self.map.lock().map_err(|_| "store poisoned")?.insert(target_name(profile), secret.to_string());
        Ok(())
    }
    fn get(&self, profile: &str) -> crate::Result<Option<String>> {
        Ok(self.map.lock().map_err(|_| "store poisoned")?.get(&target_name(profile)).cloned())
    }
    fn delete(&self, profile: &str) -> crate::Result<()> {
        self.map.lock().map_err(|_| "store poisoned")?.remove(&target_name(profile));
        Ok(())
    }
    fn describe(&self) -> String {
        "memory only (test store)".into()
    }
}

/// One file per key, owner-only permissions. The Linux fallback until a keyring backend lands.
pub struct FileStore {
    pub dir: PathBuf,
}

impl FileStore {
    fn path(&self, profile: &str) -> PathBuf {
        self.dir.join(target_name(profile).replace('/', "_") + ".key")
    }
}

impl KeyStore for FileStore {
    fn set(&self, profile: &str, secret: &str) -> crate::Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let p = self.path(profile);
        crate::util::atomic_write(&p, secret.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn get(&self, profile: &str) -> crate::Result<Option<String>> {
        match std::fs::read_to_string(self.path(profile)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn delete(&self, profile: &str) -> crate::Result<()> {
        match std::fs::remove_file(self.path(profile)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn describe(&self) -> String {
        format!("a private file (owner-only) in {}", self.dir.display())
    }
}

#[cfg(windows)]
pub struct WindowsStore;

#[cfg(windows)]
mod win {
    use super::target_name;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
    use windows::Win32::Security::Credentials::{CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn set(profile: &str, secret: &str) -> crate::Result<()> {
        let mut target = wide(&target_name(profile));
        let mut user = wide("TekStream");
        let blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            Comment: PWSTR::null(),
            LastWritten: FILETIME::default(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: PWSTR::null(),
            UserName: PWSTR(user.as_mut_ptr()),
        };
        unsafe { CredWriteW(&cred, 0) }.map_err(|e| format!("Windows Credential Manager would not save the key: {e}"))
    }

    pub fn get(profile: &str) -> crate::Result<Option<String>> {
        let target = wide(&target_name(profile));
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        match unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut p) } {
            Ok(()) => {
                let s = unsafe {
                    let c = &*p;
                    let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                    String::from_utf8_lossy(bytes).into_owned()
                };
                unsafe { CredFree(p as *const _) };
                Ok(Some(s))
            }
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(e) => Err(format!("Windows Credential Manager would not read the key: {e}")),
        }
    }

    pub fn delete(profile: &str) -> crate::Result<()> {
        let target = wide(&target_name(profile));
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            Err(e) => Err(format!("Windows Credential Manager would not delete the key: {e}")),
        }
    }
}

#[cfg(windows)]
impl KeyStore for WindowsStore {
    fn set(&self, profile: &str, secret: &str) -> crate::Result<()> {
        win::set(profile, secret)
    }
    fn get(&self, profile: &str) -> crate::Result<Option<String>> {
        win::get(profile)
    }
    fn delete(&self, profile: &str) -> crate::Result<()> {
        win::delete(profile)
    }
    fn describe(&self) -> String {
        "Windows Credential Manager (protected by your Windows sign-in)".into()
    }
}

/// The right store for this system. data_dir is used by the Linux fallback.
pub fn system_store(data_dir: &std::path::Path) -> Box<dyn KeyStore> {
    #[cfg(windows)]
    {
        let _ = data_dir;
        Box::new(WindowsStore)
    }
    #[cfg(not(windows))]
    {
        Box::new(FileStore { dir: data_dir.join("keys") })
    }
}
