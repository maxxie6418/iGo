//! A successful Windows handoff outlives the old process and its TempDir.
//! On the next download reclaim only authenticated iGo files in our own cache.
use super::{Manifest, PUBLIC_KEY, authenticate, bytes, package_name, verify};
use std::{fs, io, os::windows::fs::MetadataExt, path::Path, sync::atomic::AtomicBool};
use tempfile::TempDir;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

fn local(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}

fn reclaim(dir: &Path, key: &[u8; 32]) -> Option<()> {
    if !local(dir).ok()?.is_dir() {
        return None;
    }
    let manifest = dir.join("iGo-update.json");
    let signature = dir.join("iGo-update.sig");
    if local(&manifest).ok()?.len() > 16384 || local(&signature).ok()?.len() != 64 {
        return None;
    }
    let raw = fs::read(&manifest).ok()?;
    let version = serde_json::from_slice::<Manifest>(&raw).ok()?.version;
    if version.len() > 100 || semver::Version::parse(&version).is_err() {
        return None;
    }
    let name = package_name(&version);
    let asset = authenticate(&raw, &fs::read(&signature).ok()?, key, &version, &name).ok()?;
    let path = dir.join(name);
    if !local(&path).ok()?.is_file() {
        return None;
    }
    drop(verify(&path, &asset, &AtomicBool::new(false)).ok()?);
    fs::remove_file(path).ok()?;
    fs::remove_file(manifest).ok()?;
    fs::remove_file(signature).ok()?;
    fs::remove_dir(dir).ok()
}

pub(super) fn stage(manifest: &[u8], signature: &[u8]) -> io::Result<TempDir> {
    let root = std::env::temp_dir().join("iGo-updates");
    fs::create_dir_all(&root)?;
    local(&root)?;
    let key = bytes(PUBLIC_KEY.trim()).map_err(io::Error::other)?;
    for item in fs::read_dir(&root)?.flatten() {
        if item.file_name().to_string_lossy().starts_with("download-") {
            let _ = reclaim(&item.path(), &key);
        }
    }
    let dir = tempfile::Builder::new()
        .prefix("download-")
        .tempdir_in(root)?;
    use io::Write;
    fs::File::create_new(dir.path().join("iGo-update.json"))?.write_all(manifest)?;
    fs::File::create_new(dir.path().join("iGo-update.sig"))?.write_all(signature)?;
    Ok(dir)
}

#[test]
fn cleanup_leaves_unrelated_changed_and_locked_files_alone() {
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join(package_name("1.0.0"));
    let key = SigningKey::from_bytes(&[42; 32]);
    let public = key.verifying_key().to_bytes();
    let asset = |name: &str| {
        json!({"name":name,"size":3,
        "sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"})
    };
    let raw = serde_json::to_vec(&json!({
        "schema":1,"product":"maxxie6418/iGo","version":"1.0.0","commit":"a".repeat(40),
        "assets":[asset(&package_name("1.0.0")),asset("other"),asset("unused")]
    }))
    .unwrap();
    fs::write(dir.join("iGo-update.json"), &raw).unwrap();
    fs::write(dir.join("iGo-update.sig"), key.sign(&raw).to_bytes()).unwrap();
    fs::write(&path, b"xyz").unwrap();
    assert!(reclaim(dir, &public).is_none() && path.exists());
    fs::write(&path, b"abc").unwrap();
    let guard = verify(
        &path,
        &serde_json::from_slice::<Manifest>(&raw).unwrap().assets[0],
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(reclaim(dir, &public).is_none() && path.exists());
    drop(guard);
    fs::write(dir.join("other"), b"keep").unwrap();
    let _ = reclaim(dir, &public);
    assert!(!path.exists() && dir.join("other").exists());
}
