//! Konrul's updates: the latest release on GitHub (kasimtmc/Konrul), and its files downloaded with their SHA-256
//! checked against the release's SHA256SUMS. What to do with a file (replace the AppImage, run the installer, open
//! the APK...) is the app's. Used by the C++ app's bridge (airlink-capi's airlink_update_*) and by app-rs.

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

const LATEST: &str = "https://api.github.com/repos/kasimtmc/Konrul/releases/latest";

#[derive(Serialize, Debug, Clone)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub page: String,
    pub assets: Vec<Asset>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

fn client() -> Result<reqwest::Client> {
    // rustls with ring, as the rest of the core.
    static PROVIDER: Once = Once::new();
    PROVIDER.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let builder = reqwest::Client::builder()
        .user_agent(concat!("AirLink/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30)); // a stalled connection fails instead of hanging
    // On Android reqwest's platform verifier needs JNI set up first (without it the TLS handshake
    // panics): the system's own CA store is read instead.
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(android_roots()?);
    Ok(builder.build()?)
}

/// The certificate authorities Android trusts: the Conscrypt APEX's store (Android 14 and later,
/// updated with the system) and the older system one.
#[cfg(target_os = "android")]
fn android_roots() -> Result<Vec<reqwest::Certificate>> {
    let mut roots = Vec::new();
    for dir in ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"] {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if let Ok(pem) = std::fs::read(entry.path())
                && let Ok(cert) = reqwest::Certificate::from_pem(&pem)
            {
                roots.push(cert);
            }
        }
        if !roots.is_empty() {
            break; // the APEX's, when there is one: it supersedes the system's
        }
    }
    if roots.is_empty() {
        bail!("no certificate authorities found on this device");
    }
    Ok(roots)
}

/// "0.3.1" newer than "0.3.0" (numbers compared one by one; a "-beta" part is left out).
pub fn newer(candidate: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or_default()
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// The latest published release when it is newer than this build, else None.
pub async fn check() -> Result<Option<Release>> {
    let response = client()?
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("GitHub'a bağlanılamadı")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None); // no release published yet
    }
    if !response.status().is_success() {
        bail!("GitHub: HTTP {}", response.status().as_u16());
    }
    let v: Value = response.json().await?;
    let tag = v["tag_name"].as_str().unwrap_or_default().to_owned();
    let version = tag.trim_start_matches('v').to_owned();
    // (AIRLINK_UPDATE_FROM: as if this were that version, to try an update)
    let current = std::env::var("AIRLINK_UPDATE_FROM")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned());
    if version.is_empty()
        || v["draft"] == true
        || v["prerelease"] == true
        || !newer(&version, &current)
    {
        return Ok(None);
    }
    let assets = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| Asset {
            name: a["name"].as_str().unwrap_or_default().to_owned(),
            url: a["browser_download_url"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            size: a["size"].as_u64().unwrap_or(0),
        })
        .collect();
    Ok(Some(Release {
        version,
        tag,
        notes: v["body"].as_str().unwrap_or_default().to_owned(),
        page: v["html_url"].as_str().unwrap_or_default().to_owned(),
        assets,
    }))
}

/// Downloads `url` into `dir` (its name the URL's last part), checks it against the SHA256SUMS at
/// `sums` (when given), and returns its path.
pub async fn download(
    url: &str,
    sums: &str,
    dir: &Path,
    progress: impl Fn(u64, u64),
) -> Result<PathBuf> {
    let name = url
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && !n.contains(".."))
        .ok_or_else(|| anyhow!("dosya adı yok: {url}"))?;
    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("{} oluşturulamadı", dir.display()))?;
    let http = client()?;
    let response = http.get(url).send().await.context("indirilemedi")?;
    if !response.status().is_success() {
        bail!("indirilemedi: HTTP {}", response.status().as_u16());
    }
    let total = response.content_length().unwrap_or(0);
    let target = dir.join(name);
    let part = dir.join(format!("{name}.part"));
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut stream = response.bytes_stream();
    progress(0, total);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        hash.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        progress(done, total.max(done));
    }
    file.flush().await?;
    drop(file);
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !sums.is_empty() {
        let list = http
            .get(sums)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let expected = list
            .lines()
            .filter_map(|l| l.split_once(char::is_whitespace))
            .find(|(_, file)| file.trim().trim_start_matches('*') == name)
            .map(|(sum, _)| sum.to_ascii_lowercase())
            .ok_or_else(|| anyhow!("SHA256SUMS'ta {name} yok"))?;
        if expected != digest {
            let _ = tokio::fs::remove_file(&part).await;
            bail!("{name} bozuk indi (SHA-256 tutmuyor)");
        }
    }
    tokio::fs::rename(&part, &target).await?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn versions() {
        assert!(newer("0.3.1", "0.3.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.99.1"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
        assert!(!newer("0.3.0-beta", "0.3.0"));
    }
}
