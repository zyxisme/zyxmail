//! Fetch only stable, correctly named assets from the build's release repository.
use super::VERSION;
use anyhow::{Context, Result, ensure};
use reqwest::{Client, header::ACCEPT};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;

const API: &str = "https://api.github.com";
const ARCHIVE_LIMIT: usize = 64 * 1024 * 1024;

pub(super) fn repository() -> Option<String> {
    // Published binaries are pinned. Source builds can opt in at runtime.
    let repo = option_env!("GITHUB_REPOSITORY")
        .map(String::from)
        .or_else(|| std::env::var("GITHUB_REPOSITORY").ok())?;
    let (owner, name) = repo.split_once('/')?;
    let valid = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    (valid(owner) && valid(name)).then_some(repo)
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    id: u64,
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

pub(super) struct Source {
    client: Client,
    base: String,
}

pub(super) struct Latest {
    pub version: Version,
    archive: Asset,
    checksum: Asset,
}

impl Release {
    fn select(mut self) -> Result<Latest> {
        ensure!(!self.draft && !self.prerelease, "not stable");
        let version = Version::parse(self.tag_name.strip_prefix('v').context("tag")?)?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "not stable"
        );
        let name = format!("{}-v{version}-linux-x86_64.tar.gz", env!("CARGO_PKG_NAME"));
        let mut take = |expected: &str| -> Result<Asset> {
            let i = self
                .assets
                .iter()
                .position(|a| a.name == expected)
                .context("missing asset")?;
            let asset = self.assets.swap_remove(i);
            ensure!(
                !self.assets.iter().any(|a| a.name == expected),
                "duplicate asset"
            );
            Ok(asset)
        };
        Ok(Latest {
            version,
            archive: take(&name)?,
            checksum: take(&format!("{name}.sha256"))?,
        })
    }
}

impl Source {
    pub fn new() -> Result<Self> {
        ensure!(
            cfg!(all(target_os = "linux", target_arch = "x86_64")),
            "unsupported platform"
        );
        let repo = repository().context("missing repository")?;
        let client = Client::builder()
            .https_only(true)
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build()?;
        Ok(Self {
            client,
            base: format!("{API}/repos/{repo}/releases"),
        })
    }

    async fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>> {
        let mut response = self
            .client
            .get(format!("{}/{path}", self.base))
            .header(ACCEPT, accept)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "release request failed"
        );
        ensure!(
            response.content_length().unwrap_or_default() <= limit as u64,
            "oversize"
        );
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(chunk.len() <= limit - body.len(), "oversize");
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    pub async fn latest(&self) -> Result<Latest> {
        let json = self
            .get("latest", "application/vnd.github+json", 1024 * 1024)
            .await?;
        serde_json::from_slice::<Release>(&json)?.select()
    }

    async fn asset(&self, asset: &Asset, limit: usize) -> Result<Vec<u8>> {
        self.get(
            &format!("assets/{}", asset.id),
            "application/octet-stream",
            limit,
        )
        .await
    }

    pub async fn download(&self, latest: &Latest) -> Result<Vec<u8>> {
        ensure!(latest.newer()?, "not an upgrade");
        let sum = self.asset(&latest.checksum, 1024).await?;
        let archive = self.asset(&latest.archive, ARCHIVE_LIMIT).await?;
        latest.verify(&sum, &archive)?;
        Ok(archive)
    }
}

impl Latest {
    pub fn newer(&self) -> Result<bool> {
        Ok(self
            .version
            .cmp_precedence(&Version::parse(VERSION)?)
            .is_gt())
    }

    fn verify(&self, sum: &[u8], archive: &[u8]) -> Result<()> {
        let mut fields = std::str::from_utf8(sum)?.split_whitespace();
        let expected = fields.next().context("missing hash")?;
        let path = fields.next().context("missing name")?;
        let mut hash = String::with_capacity(64);
        for byte in Sha256::digest(archive) {
            use std::fmt::Write;
            write!(hash, "{byte:02x}")?;
        }
        ensure!(
            path.strip_prefix("dist/").unwrap_or(path) == self.archive.name
                && fields.next().is_none()
                && expected.eq_ignore_ascii_case(&hash),
            "invalid checksum"
        );
        if let Some(digest) = &self.archive.digest {
            ensure!(
                digest == &format!("sha256:{hash}"),
                "release digest mismatch"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(version: &Version) -> Release {
        let tag_name = format!("v{version}");
        let archive = format!("{}-{tag_name}-linux-x86_64.tar.gz", env!("CARGO_PKG_NAME"));
        let checksum = format!("{archive}.sha256");
        Release {
            tag_name,
            draft: false,
            prerelease: false,
            assets: [archive, checksum]
                .into_iter()
                .enumerate()
                .map(|(i, name)| Asset {
                    name,
                    id: i as u64,
                    digest: None,
                })
                .collect(),
        }
    }

    #[test]
    fn only_complete_stable_releases_can_upgrade() {
        let current = Version::parse(VERSION).unwrap();
        let stable = Version::new(current.major, current.minor, current.patch);
        assert_eq!(
            fixture(&stable).select().unwrap().newer().unwrap(),
            !current.pre.is_empty()
        );
        let next = Version::new(current.major + 1, 0, 0);
        assert!(fixture(&next).select().unwrap().newer().unwrap());
        if current > Version::new(0, 0, 0) {
            assert!(
                !fixture(&Version::new(0, 0, 0))
                    .select()
                    .unwrap()
                    .newer()
                    .unwrap()
            );
        }
        let mut release = fixture(&next);
        release.draft = true;
        assert!(release.select().is_err());
        let mut release = fixture(&next);
        release.prerelease = true;
        assert!(release.select().is_err());
        let mut release = fixture(&next);
        release.tag_name.push_str("-preview");
        assert!(release.select().is_err());
        let mut release = fixture(&next);
        release.assets.pop();
        assert!(release.select().is_err());
        let mut release = fixture(&next);
        release.assets[1].name = release.assets[0].name.clone();
        assert!(release.select().is_err());
    }

    #[test]
    fn checksum_binds_both_bytes_and_archive_name() {
        let mut latest = fixture(&Version::new(0, 0, 0)).select().unwrap();
        let bytes = VERSION.as_bytes();
        let digest = Sha256::digest(bytes);
        let hash = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let sum = format!("{hash}  dist/{}\n", latest.archive.name);
        assert!(latest.verify(sum.as_bytes(), bytes).is_ok());
        let plain = sum.replace("dist/", "");
        latest.archive.digest = Some(format!("sha256:{hash}"));
        assert!(latest.verify(plain.as_bytes(), bytes).is_ok());
        assert!(latest.verify(sum.as_bytes(), &[]).is_err());
        assert!(
            latest
                .verify(sum.trim().trim_end_matches(".gz").as_bytes(), bytes)
                .is_err()
        );
        assert!(latest.verify(sum.repeat(2).as_bytes(), bytes).is_err());
        latest.archive.digest = Some(String::new());
        assert!(latest.verify(sum.as_bytes(), bytes).is_err());
    }
}
