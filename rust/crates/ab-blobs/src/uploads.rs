use crate::{Digest, Error, Store};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const LIMIT: i64 = 100 << 20;
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UploadRequest {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chunk_id: String,
    pub action: String,
    pub upload_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: i64,
    pub size: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
}
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &i64) -> bool {
    *value == 0
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UploadStatus {
    pub upload_id: String,
    pub offset: i64,
    pub size: i64,
    pub state: String,
    pub expires_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
}
#[derive(Debug, Deserialize, Serialize)]
struct Lease {
    #[serde(flatten)]
    status: UploadStatus,
    pin: String,
    owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    expected_digest: String,
}
fn remove_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

impl Store {
    pub fn stage_message(&mut self, owner: &str, bytes: &[u8]) -> Result<UploadStatus, Error> {
        if bytes.len() > 100 << 20 || owner.is_empty() {
            return Err(Error::Invalid);
        }
        let (digest, pin) = self.stage(bytes)?;
        let status = UploadStatus {
            upload_id: pin.clone(),
            offset: i64::try_from(bytes.len()).map_err(|_| Error::Invalid)?,
            size: i64::try_from(bytes.len()).map_err(|_| Error::Invalid)?,
            state: "ready".into(),
            expires_at: expiry()?,
            digest: digest.as_str().into(),
        };
        if let Err(error) = self.save_upload(&Lease {
            status: status.clone(),
            pin: pin.clone(),
            owner: owner.into(),
            expected_digest: digest.as_str().into(),
        }) {
            self.release_pin(&pin)?;
            return Err(error);
        }
        Ok(status)
    }

    pub fn message_upload(&mut self, owner: &str, id: &str) -> Result<(String, u64), Error> {
        let lease = self.load_upload(owner, id)?;
        if lease.status.state != "ready" {
            return Err(Error::Invalid);
        }
        Ok((
            lease.status.digest,
            u64::try_from(lease.status.size).map_err(|_| Error::Invalid)?,
        ))
    }

    pub fn message_file(
        &self,
        command: &str,
        index: usize,
        name: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, Error> {
        if name.is_empty()
            || name == "."
            || name == ".."
            || std::path::Path::new(name)
                .file_name()
                .and_then(|s| s.to_str())
                != Some(name)
        {
            return Err(Error::Invalid);
        }
        let parent = self
            .root
            .join("command-uploads")
            .join(ab_trust::fingerprint(command.as_bytes()))
            .join(index.to_string())
            .join("message-uploads");
        fs::create_dir_all(&parent)?;
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700))?;
        let path = parent.join(name);
        ab_trust::atomic_write(&path, bytes)?;
        Ok(path)
    }

    pub fn photo_file(
        &self,
        name: &str,
        bytes: &[u8],
        now: jiff::Timestamp,
    ) -> Result<PathBuf, Error> {
        if name.is_empty()
            || name.starts_with('.')
            || std::path::Path::new(name)
                .file_name()
                .and_then(|s| s.to_str())
                != Some(name)
        {
            return Err(Error::Invalid);
        }
        let base = self.root.join("photo-files");
        fs::create_dir_all(&base)?;
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700))?;
        let cutoff = std::time::SystemTime::from(now) - std::time::Duration::from_hours(24);
        for entry in fs::read_dir(&base)?.flatten() {
            if entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|modified| modified < cutoff)
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        let parent = base.join(&ab_trust::fingerprint(bytes)[..16]);
        fs::create_dir_all(&parent)?;
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700))?;
        let path = parent.join(name);
        ab_trust::atomic_write(&path, bytes)?;
        Ok(path)
    }

    pub fn message_bytes(&self, digest: &str, size: u64) -> Result<Vec<u8>, Error> {
        let digest = Digest::try_from(digest.to_owned())?;
        let bytes = fs::read(self.path(&digest))?;
        if bytes.len() as u64 != size || ab_trust::fingerprint(&bytes) != digest.as_str() {
            return Err(Error::Corrupt);
        }
        Ok(bytes)
    }

    pub fn clear_message_files(&self, command: &str) -> Result<(), Error> {
        let path = self
            .root
            .join("command-uploads")
            .join(ab_trust::fingerprint(command.as_bytes()));
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn upload_path(&self, owner: &str, id: &str) -> PathBuf {
        self.root
            .join("upload-leases")
            .join(ab_trust::fingerprint(format!("{owner}/{id}").as_bytes()))
    }
    fn save_upload(&self, lease: &Lease) -> Result<(), Error> {
        let path = self
            .upload_path(&lease.owner, &lease.status.upload_id)
            .with_extension("json");
        fs::create_dir_all(path.parent().ok_or(Error::Invalid)?)?;
        ab_trust::atomic_write(&path, &serde_json::to_vec(lease)?)?;
        Ok(())
    }
    fn load_upload(&mut self, owner: &str, id: &str) -> Result<Lease, Error> {
        let lease: Lease = serde_json::from_slice(&fs::read(
            self.upload_path(owner, id).with_extension("json"),
        )?)?;
        if lease.owner != owner || lease.status.upload_id != id || lease.pin.is_empty() {
            return Err(Error::Corrupt);
        }
        if lease
            .status
            .expires_at
            .parse::<jiff::Timestamp>()
            .map_err(|_| Error::Corrupt)?
            <= jiff::Timestamp::now()
        {
            self.discard_upload(&lease)?;
            return Err(Error::Invalid);
        }
        Ok(lease)
    }
    fn upload_alias(&self, path: &Path) -> Result<PathBuf, Error> {
        Ok(self
            .root
            .join("message-uploads")
            .join(path.file_name().ok_or(Error::Invalid)?))
    }
    fn discard_upload(&mut self, lease: &Lease) -> Result<(), Error> {
        let path = self.upload_path(&lease.owner, &lease.status.upload_id);
        remove_if_present(&self.upload_alias(&path)?)?;
        remove_if_present(&path.with_extension("part"))?;
        self.release_pin(&lease.pin)?;
        remove_if_present(&path.with_extension("json"))
    }
    #[allow(clippy::too_many_lines)]
    pub fn upload(&mut self, owner: &str, request: &UploadRequest) -> Result<UploadStatus, Error> {
        if owner.is_empty()
            || request.upload_id.len() > 128
            || !(request.upload_id.starts_with("upload_") || request.upload_id.starts_with("pin_"))
            || !request
                .upload_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            || request.size > LIMIT
        {
            return Err(Error::Invalid);
        }
        let loaded = self.load_upload(owner, &request.upload_id);
        let mut lease = match loaded {
            Ok(lease) => lease,
            Err(Error::Io(e))
                if e.kind() == std::io::ErrorKind::NotFound && request.action == "begin" =>
            {
                if request.size < 0 {
                    return Err(Error::Invalid);
                }
                Digest::try_from(request.digest.clone())?;
                let path = self.upload_path(owner, &request.upload_id);
                fs::create_dir_all(path.parent().ok_or(Error::Invalid)?)?;
                let part = path.with_extension("part");
                remove_if_present(&part)?;
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(part)?
                    .sync_all()?;
                let lease = Lease {
                    status: UploadStatus {
                        upload_id: request.upload_id.clone(),
                        offset: 0,
                        size: request.size,
                        state: "uploading".into(),
                        expires_at: expiry()?,
                        digest: String::new(),
                    },
                    pin: format!(
                        "upload-pin:{}",
                        path.file_name().ok_or(Error::Invalid)?.to_string_lossy()
                    ),
                    owner: owner.into(),
                    expected_digest: request.digest.clone(),
                };
                self.save_upload(&lease)?;
                return Ok(lease.status);
            }
            Err(e) => return Err(e),
        };
        match request.action.as_str() {
            "begin"
                if request.size != lease.status.size || request.digest != lease.expected_digest =>
            {
                return Err(Error::Invalid);
            }
            "begin" | "status" => {}
            "prepare" => {
                if lease.status.state != "uploading"
                    || request.offset != lease.status.offset
                    || request.digest != lease.expected_digest
                {
                    return Err(Error::Invalid);
                }
            }
            "commit" => {
                if request.digest != lease.expected_digest {
                    return Err(Error::Corrupt);
                }
                let path = self.upload_path(owner, &request.upload_id);
                let part = path.with_extension("part");
                if lease.status.state == "ready" {
                    remove_if_present(&part)?;
                    return Ok(lease.status);
                }
                if lease.status.offset != lease.status.size {
                    return Err(Error::Invalid);
                }
                let mut file = fs::OpenOptions::new().read(true).write(true).open(&part)?;
                file.set_len(u64::try_from(lease.status.offset).map_err(|_| Error::Invalid)?)?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                if ab_trust::fingerprint(&bytes) != request.digest {
                    self.discard_upload(&lease)?;
                    return Err(Error::Corrupt);
                }
                let (digest, temporary_pin) = self.stage(&bytes)?;
                self.manifest
                    .pins
                    .insert(lease.pin.clone(), digest.as_str().into());
                self.save()?;
                self.release_pin(&temporary_pin)?;
                lease.status.digest = digest.as_str().into();
                lease.status.state = "ready".into();
                let alias = self.upload_alias(&path)?;
                fs::create_dir_all(alias.parent().ok_or(Error::Invalid)?)?;
                match fs::hard_link(self.path(&digest), &alias) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
                self.save_upload(&lease)?;
                remove_if_present(&part)?;
            }
            "abandon" => self.discard_upload(&lease)?,
            _ => return Err(Error::Invalid),
        }
        Ok(lease.status)
    }
    pub fn append_upload(
        &mut self,
        owner: &str,
        id: &str,
        offset: i64,
        bytes: &[u8],
    ) -> Result<UploadStatus, Error> {
        let mut lease = self.load_upload(owner, id)?;
        let next = offset
            .checked_add(i64::try_from(bytes.len()).map_err(|_| Error::Invalid)?)
            .ok_or(Error::Invalid)?;
        if offset < 0
            || offset != lease.status.offset
            || lease.status.state != "uploading"
            || bytes.is_empty()
            || bytes.len() > 1 << 20
            || next > LIMIT
            || next > lease.status.size
        {
            return Err(Error::Invalid);
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(self.upload_path(owner, id).with_extension("part"))?;
        let offset = u64::try_from(offset).map_err(|_| Error::Invalid)?;
        file.set_len(offset)?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        lease.status.offset = next;
        lease.status.expires_at = expiry()?;
        self.save_upload(&lease)?;
        Ok(lease.status)
    }
}
fn expiry() -> Result<String, Error> {
    Ok(jiff::Timestamp::now()
        .checked_add(std::time::Duration::from_secs(600))
        .map_err(|_| Error::Invalid)?
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retried_upload_reclaims_both_staging_paths() -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let mut store = Store::open(home.path(), 0)?;
        let owner = "agent:fixture";
        let bytes = b"synthetic upload";
        let mut request = UploadRequest {
            action: "begin".into(),
            upload_id: "upload_fixture".into(),
            size: i64::try_from(bytes.len())?,
            digest: ab_trust::fingerprint(bytes),
            ..UploadRequest::default()
        };
        let path = store.upload_path(owner, &request.upload_id);
        let part = path.with_extension("part");
        fs::create_dir_all(path.parent().ok_or("upload parent")?)?;
        fs::write(&part, b"interrupted begin")?;
        assert_eq!(store.upload(owner, &request)?.offset, 0);
        store.append_upload(owner, &request.upload_id, 0, bytes)?;
        request.action = "commit".into();
        assert_eq!(store.upload(owner, &request)?.state, "ready");
        assert!(!part.exists());
        let alias = store.upload_alias(&path)?;
        assert_eq!(fs::read(&alias)?, bytes);
        drop(store);

        let mut store = Store::open(home.path(), 0)?;
        assert_eq!(store.upload(owner, &request)?.state, "ready");
        request.action = "abandon".into();
        store.upload(owner, &request)?;
        assert!(!alias.exists());
        assert!(!path.with_extension("json").exists());
        Ok(())
    }
}
