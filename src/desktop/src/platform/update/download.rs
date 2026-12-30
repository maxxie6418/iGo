use super::{Release, native};
use crate::platform::model::release_asset;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(windows)]
mod cache;

const PUBLIC_KEY: &str = include_str!("../../../update.pub");
const INVALID: &str = "更新清单校验失败";
const MISMATCH: &str = "更新包校验失败";
const DISK: &str = "无法写入更新，请检查磁盘空间";
const MAX_SIZE: usize = 256 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    product: String,
    commit: String,
    version: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    name: String,
    size: usize,
    sha256: String,
}

fn package_name(version: &str) -> String {
    #[cfg(windows)]
    let kind = "windows-x64-lite-setup.exe";
    #[cfg(target_os = "macos")]
    let kind = "macos-universal-lite.zip";
    format!("iGo-v{version}-{kind}")
}

fn bytes(hex: &str) -> Result<[u8; 32], &'static str> {
    if hex.len() != 64 || !hex.is_ascii() {
        return Err(INVALID);
    }
    let mut raw = [0; 32];
    for (index, byte) in raw.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&hex[start..start + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(raw)
}

fn authenticate(
    data: &[u8],
    signature: &[u8],
    key: &[u8; 32],
    version: &str,
    name: &str,
) -> Result<Asset, &'static str> {
    let key = VerifyingKey::from_bytes(key).map_err(|_| INVALID)?;
    let signature = Signature::from_slice(signature).map_err(|_| INVALID)?;
    key.verify_strict(data, &signature).map_err(|_| INVALID)?;
    let manifest: Manifest = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if !(2..=3).contains(&manifest.assets.len())
        || manifest.schema != 1
        || manifest.product != "maxxie6418/iGo"
        || manifest.version != version
        || manifest.commit.len() != 40
        || !manifest.commit.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID);
    }
    let mut matches = manifest.assets.into_iter().filter(|a| a.name == name);
    let selected = matches.next().ok_or("缺少当前平台的更新包")?;
    if matches.next().is_some() || !(1..=MAX_SIZE).contains(&selected.size) {
        return Err(INVALID);
    }
    bytes(&selected.sha256)?;
    Ok(selected)
}

fn active(cancel: &AtomicBool) -> Result<(), &'static str> {
    if cancel.load(Ordering::Acquire) {
        Err("已取消")
    } else {
        Ok(())
    }
}

fn verify(path: &Path, asset: &Asset, cancel: &AtomicBool) -> Result<File, &'static str> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        options.share_mode(FILE_SHARE_READ);
    }
    let mut file = options.open(path).map_err(|_| DISK)?;
    if file.metadata().map_err(|_| DISK)?.len() != asset.size as u64 {
        return Err(MISMATCH);
    }
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        active(cancel)?;
        let len = file.read(&mut buf).map_err(|_| DISK)?;
        if len == 0 {
            break;
        }
        hash.update(&buf[..len]);
    }
    if hash.finalize()[..] != bytes(&asset.sha256)? {
        return Err(MISMATCH);
    }
    Ok(file)
}

pub(crate) struct Prepared(native::Prepared);

impl Prepared {
    pub(crate) fn install(self) -> Result<bool, String> {
        self.0.install()
    }
}

impl Release {
    pub(crate) fn download(
        &self,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u8),
    ) -> Result<Prepared, String> {
        let version = self.tag.strip_prefix('v').ok_or(INVALID)?;
        let name = package_name(version);
        let get = |name: &str, limit| -> Result<Vec<u8>, &'static str> {
            let mut data = Vec::new();
            release_asset(&self.tag, name, limit, cancel, |chunk| {
                data.extend_from_slice(chunk);
                Ok(false)
            })
            .map_err(|_| "无法获取更新清单")?;
            Ok(data)
        };
        let manifest = get("iGo-update.json", 16 * 1024)?;
        let signature = get("iGo-update.sig", 64)?;
        let asset = authenticate(
            &manifest,
            &signature,
            &bytes(PUBLIC_KEY.trim())?,
            version,
            &name,
        )?;

        #[cfg(windows)]
        let stage = cache::stage(&manifest, &signature).map_err(|_| DISK)?;
        #[cfg(target_os = "macos")]
        let stage = {
            use std::os::unix::fs::PermissionsExt;
            tempfile::Builder::new()
                .prefix("iGo-download-")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .map_err(|_| DISK)?
        };
        // Construct the path locally. Neither a feed link nor a manifest field
        // can supply a file path, command line or alternative repository.
        let path = stage.path().join(&name);
        let mut file = File::create_new(&path).map_err(|_| DISK)?;
        let mut received = 0;
        let mut percent = 0;
        release_asset(&self.tag, &name, asset.size, cancel, |chunk| {
            file.write_all(chunk).map_err(|_| DISK)?;
            received += chunk.len();
            let next = (received * 100 / asset.size) as u8;
            if next > percent {
                percent = next;
                progress(next);
            }
            Ok(false)
        })?;
        file.sync_all().map_err(|_| DISK)?;
        drop(file);
        let guard = verify(&path, &asset, cancel)?;
        #[cfg(windows)]
        let prepared = native::prepare(path, version, guard, stage)?;
        #[cfg(target_os = "macos")]
        let prepared = native::prepare(&path, version)?;
        #[cfg(target_os = "macos")]
        drop(guard);
        active(cancel)?;
        Ok(Prepared(prepared))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    #[test]
    fn release_signature_binds_product_version_and_exact_platform() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = key.verifying_key().to_bytes();
        let embedded = bytes(PUBLIC_KEY.trim()).unwrap();
        assert!(!VerifyingKey::from_bytes(&embedded).unwrap().is_weak());
        let version = "1.0.0";
        let name = package_name(version);
        let assets = ["windows-x64-lite-setup.exe","windows-x64-lite-portable.zip","macos-universal-lite.zip"]
            .map(|kind| json!({"name":format!("iGo-v{version}-{kind}"),"size":3,"sha256":"0".repeat(64)}));
        let mut manifest = json!({
            "schema": 1, "product": "maxxie6418/iGo", "version": version, "commit": "a".repeat(40),
            "assets": assets
        });
        let mut windows = manifest.clone();
        windows["assets"].as_array_mut().unwrap().pop();
        let pair = serde_json::to_vec(&windows).unwrap();
        let signed = key.sign(&pair).to_bytes();
        assert_eq!(
            authenticate(&pair, &signed, &public, version, &name).is_ok(),
            cfg!(windows)
        );
        let mut raw = serde_json::to_vec_pretty(&manifest).unwrap();
        let sig = key.sign(&raw).to_bytes();
        assert!(authenticate(&raw, &sig, &public, version, &name).is_ok());
        assert!(authenticate(&raw, &sig, &embedded, version, &name).is_err());
        assert!(authenticate(&raw, &sig, &public, "0.9.0", &name).is_err());
        assert!(authenticate(&raw, &sig, &public, version, "../iGo.exe").is_err());
        raw.push(b' ');
        assert!(authenticate(&raw, &sig, &public, version, &name).is_err());
        for asset in manifest["assets"].as_array_mut().unwrap() {
            asset["size"] = json!(MAX_SIZE + 1);
        }
        let raw = serde_json::to_vec(&manifest).unwrap();
        assert!(authenticate(&raw, &key.sign(&raw).to_bytes(), &public, version, &name).is_err());
    }

    #[test]
    fn only_complete_unmodified_files_can_reach_the_native_installer() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("test.zip");
        let cancel = AtomicBool::new(false);
        let asset = Asset {
            name: "test.zip".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        for payload in ["a", "abcd", "abx", "abc"] {
            std::fs::write(&file, payload).unwrap();
            assert_eq!(verify(&file, &asset, &cancel).is_ok(), payload == "abc");
        }
        cancel.store(true, Ordering::Release);
        assert!(verify(&file, &asset, &cancel).is_err());
    }
}
