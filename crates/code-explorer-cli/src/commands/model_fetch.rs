use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use code_explorer_core::storage::repo_manager;
use sha2::{Digest, Sha256};

const BASE_URL: &str = "https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/751bff37182d3f1213fa05d7196b954e230abad9";
const BASE_URL_ENV: &str = "CODE_EXPLORER_MODEL_BASE_URL";
pub(super) const MODEL_NAME: &str = "model.onnx";
pub(super) const TOKENIZER_NAME: &str = "tokenizer.json";

struct Asset {
    name: &'static str,
    remote_path: &'static str,
    sha256: &'static str,
}

const ASSETS: [Asset; 2] = [
    Asset {
        name: MODEL_NAME,
        remote_path: "onnx/model_quantized.onnx?download=true",
        sha256: "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
    },
    Asset {
        name: TOKENIZER_NAME,
        remote_path: TOKENIZER_NAME,
        sha256: "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
    },
];

pub(super) fn default_model_dir() -> PathBuf {
    repo_manager::get_global_dir()
        .join("models")
        .join("all-MiniLM-L6-v2")
}

pub(super) fn fetch_default() -> Result<()> {
    let dir = default_model_dir();
    let base_url = std::env::var(BASE_URL_ENV).unwrap_or_else(|_| BASE_URL.to_owned());
    if install(&dir, &base_url)? {
        println!("Installed MiniLM-L6-v2 in {}", dir.display());
    } else {
        println!("MiniLM-L6-v2 is already installed in {}", dir.display());
    }
    Ok(())
}

fn install(dir: &Path, base_url: &str) -> Result<bool> {
    let mut pending = Vec::new();
    for asset in &ASSETS {
        let destination = dir.join(asset.name);
        match File::open(&destination) {
            Ok(file) => {
                let cached =
                    sha256(file).with_context(|| format!("Checking {}", destination.display()))?;
                if cached == asset.sha256 {
                    continue;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Opening {}", destination.display()));
            }
        }
        pending.push((asset, destination));
    }
    if pending.is_empty() {
        return Ok(false);
    }

    fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .build()?;
    let mut verified = Vec::with_capacity(pending.len());
    for (asset, destination) in pending {
        let url = format!("{}/{}", base_url.trim_end_matches('/'), asset.remote_path);
        let mut response = client
            .get(url)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .with_context(|| format!("Downloading {}", asset.name))?;
        let mut temporary = tempfile::Builder::new()
            .prefix(asset.name)
            .suffix(".tmp")
            .tempfile_in(dir)
            .with_context(|| format!("Creating temporary file for {}", asset.name))?;
        (|| -> Result<()> {
            io::copy(&mut response, temporary.as_file_mut())?;
            temporary.as_file_mut().rewind()?;
            let received = sha256(temporary.as_file_mut())?;
            if received != asset.sha256 {
                bail!(
                    "SHA-256 mismatch for {}: expected {}, received {received}",
                    asset.name,
                    asset.sha256
                );
            }
            temporary.as_file().sync_all()?;
            Ok(())
        })()
        .with_context(|| format!("Verifying download for {}", asset.name))?;
        verified.push((temporary.into_temp_path(), destination));
    }

    // Validate the full download before replacing any cached asset.
    for (temporary, destination) in verified {
        fs::rename(&temporary, &destination)
            .with_context(|| format!("Installing {}", destination.display()))?;
    }
    Ok(true)
}

fn sha256(mut file: impl Read) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}
