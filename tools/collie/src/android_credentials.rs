//! File framing and atomic migration for credentials protected by Android Keystore.
use anyhow::{Context, Result, ensure};
use std::{fs, io, io::Write, path::Path};

const HEADER: &[u8] = b"collie-credential-v1\0";

#[derive(Clone, Copy)]
enum Operation {
    Encrypt,
    Decrypt,
}

pub(crate) struct Credential<'a> {
    directory: &'a Path,
    name: &'static str,
    crypt: fn(Operation, &str, &[u8]) -> Result<Vec<u8>>,
}

impl<'a> Credential<'a> {
    #[cfg(target_os = "android")]
    pub(crate) fn new(directory: &'a Path, name: &'static str) -> Self {
        Self {
            directory,
            name,
            crypt: keystore,
        }
    }

    pub(crate) fn load<T>(&self, decode: impl FnOnce(&[u8]) -> Result<T>) -> Result<Option<T>> {
        let data = match fs::read(self.directory.join(self.name)) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if let Some(data) = data.strip_prefix(HEADER) {
            return decode(&(self.crypt)(Operation::Decrypt, self.name, data)?).map(Some);
        }
        let value = decode(&data)?;
        self.save(&data)?;
        Ok(Some(value))
    }

    fn write(&self, data: &[u8], replacing: bool) -> Result<bool> {
        let sealed = (self.crypt)(Operation::Encrypt, self.name, data)?;
        ensure!(
            (self.crypt)(Operation::Decrypt, self.name, &sealed)? == data,
            "Android Keystore did not recover the saved credential"
        );
        let mut file = tempfile::NamedTempFile::new_in(self.directory)?;
        file.write_all(HEADER)?;
        file.write_all(&sealed)?;
        file.as_file().sync_all()?;
        let path = self.directory.join(self.name);
        if replacing {
            file.persist(path)?;
        } else {
            match file.persist_noclobber(path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    return Ok(false);
                }
                Err(error) => return Err(error.error.into()),
            }
        }
        fs::File::open(self.directory)?.sync_all()?;
        Ok(true)
    }

    pub(crate) fn save(&self, data: &[u8]) -> Result<()> {
        self.write(data, true).map(|_| ())
    }

    pub(crate) fn create(&self, data: &[u8]) -> Result<bool> {
        self.write(data, false)
    }
}

#[cfg(target_os = "android")]
fn keystore(operation: Operation, name: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    use jni::errors::Error;
    use jni::objects::{JByteArray, JObject, JValue};

    crate::android_host::with_activity(|env, activity| {
        env.with_local_frame(8, |env| {
            let purpose = JObject::from(env.new_string(name)?);
            let input = JObject::from(env.byte_array_from_slice(bytes)?);
            let encrypt = matches!(operation, Operation::Encrypt);
            let result = env.call_method(
                activity,
                "cryptCollieCredential",
                "(Ljava/lang/String;Z[B)[B",
                &[
                    JValue::Object(&purpose),
                    JValue::Bool(encrypt.into()),
                    JValue::Object(&input),
                ],
            );
            if matches!(&result, Err(Error::JavaException)) {
                env.exception_clear()?;
            }
            let output = JByteArray::from(result?.l()?);
            env.convert_byte_array(output)
        })
    })
    .with_context(|| format!("Use Android Keystore to protect {name}"))?
    .context("Android secure storage is unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    fn fixture_cipher(operation: Operation, name: &str, data: &[u8]) -> Result<Vec<u8>> {
        match operation {
            Operation::Encrypt => {
                let mut sealed = vec![u8::try_from(name.len())?];
                sealed.extend(name.bytes());
                sealed.extend(data.iter().rev().map(|byte| byte ^ 0xa5));
                Ok(sealed)
            }
            Operation::Decrypt => {
                let (_, body) = data.split_first().context("Truncated test credential")?;
                let data = body
                    .strip_prefix(name.as_bytes())
                    .context("Wrong credential")?;
                Ok(data.iter().rev().map(|byte| byte ^ 0xa5).collect())
            }
        }
    }

    #[test]
    fn upgrades_the_existing_identity_and_keeps_its_bytes_on_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let credential = Credential {
            directory: temp.path(),
            name: "rex-ssh-key",
            crypt: fixture_cipher,
        };
        let path = temp.path().join(credential.name);
        let identity = b"existing OpenSSH identity";
        fs::write(&path, identity)?;
        assert_eq!(
            credential.load(|bytes| Ok(bytes.to_vec()))?,
            Some(identity.to_vec())
        );
        let migrated = fs::read(&path)?;
        assert!(migrated.starts_with(HEADER));
        assert!(
            !migrated
                .windows(identity.len())
                .any(|bytes| bytes == identity)
        );
        assert_eq!(
            credential.load(|bytes| Ok(bytes.to_vec()))?,
            Some(identity.to_vec())
        );
        assert_eq!(fs::read(&path)?, migrated);
        assert!(!credential.create(b"replacement identity")?);
        assert_eq!(fs::read(&path)?, migrated);
        Ok(())
    }

    #[test]
    fn an_unavailable_keystore_leaves_legacy_credentials_intact() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut credential = Credential {
            directory: temp.path(),
            name: "rex-server.json",
            crypt: |operation, name, data| match operation {
                Operation::Encrypt => fixture_cipher(operation, name, data),
                Operation::Decrypt => bail!("Key unavailable"),
            },
        };
        let path = temp.path().join(credential.name);
        let profile = br#"{"host":"fixture","hq":{"port":8765,"token":"sample"}}"#;
        fs::write(&path, profile)?;
        let load = |bytes: &[u8]| Ok(serde_json::from_slice::<serde_json::Value>(bytes)?);
        assert!(credential.load(load).is_err());
        assert_eq!(fs::read(&path)?, profile);
        credential.crypt = fixture_cipher;
        assert_eq!(
            credential.load(load)?.context("Missing profile")?["hq"]["token"],
            "sample"
        );
        Ok(())
    }

    #[test]
    fn cannot_fall_back_to_plaintext_after_a_failed_decryption() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut credential = Credential {
            directory: temp.path(),
            name: "rex-ssh-key",
            crypt: fixture_cipher,
        };
        assert!(credential.load(|bytes| Ok(bytes.to_vec()))?.is_none());
        assert!(credential.create(b"new identity")?);
        credential.crypt = |_, _, _| bail!("Key unavailable");
        let path = temp.path().join(credential.name);
        let sealed = fs::read(&path)?;
        let result =
            credential.load::<()>(|_| panic!("must not decode a sealed file as plaintext"));
        assert!(result.is_err());
        assert_eq!(fs::read(&path)?, sealed);
        Ok(())
    }
}
