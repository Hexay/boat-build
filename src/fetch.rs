//! `ADD <url>` downloads, made on this machine so the cache key can cover the content (see docs/plan.md).

use crate::key::sha256_file;
use crate::shell::local_temp;
use crate::{Error, Result};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Writes the body at a URL to a local path.
pub type Fetcher = Box<dyn Fn(&str, &Path) -> Result<()>>;

#[derive(Debug, Clone)]
pub struct Fetched {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

/// Each URL is downloaded at most once per run; the files are removed on drop.
pub struct Downloads {
    fetcher: Fetcher,
    done: RefCell<BTreeMap<String, Fetched>>,
}

impl Downloads {
    pub fn new(fetcher: Fetcher) -> Self {
        Downloads { fetcher, done: RefCell::new(BTreeMap::new()) }
    }

    pub fn http() -> Self {
        Downloads::new(Box::new(http_get))
    }

    pub fn get(&self, url: &str) -> Result<Fetched> {
        if let Some(f) = self.done.borrow().get(url) {
            return Ok(f.clone());
        }
        let path = local_temp("add-url");
        let fetched = (self.fetcher)(url, &path).and_then(|()| {
            Ok(Fetched { sha256: sha256_file(&path)?, bytes: std::fs::metadata(&path)?.len(), path: path.clone() })
        });
        let fetched = fetched.map_err(|e| {
            let _ = std::fs::remove_file(&path);
            Error::new(format!("ADD {url}: {e}"))
        })?;
        self.done.borrow_mut().insert(url.to_string(), fetched.clone());
        Ok(fetched)
    }

    /// The download, checked against `--checksum` when one is given.
    pub fn verified(&self, url: &str, checksum: Option<&str>) -> Result<Fetched> {
        let f = self.get(url)?;
        match checksum {
            Some(want) if want != f.sha256 => Err(Error::new(format!(
                "ADD {url}: checksum mismatch: expected sha256:{want}, got sha256:{}",
                f.sha256
            ))),
            _ => Ok(f),
        }
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        for f in self.done.borrow().values() {
            let _ = std::fs::remove_file(&f.path);
        }
    }
}

fn http_get(url: &str, out: &Path) -> Result<()> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(30))).build().into();
    let resp = agent.get(url).call().map_err(|e| Error::new(e.to_string()))?;
    let mut body = resp.into_body().into_reader();
    std::io::copy(&mut body, &mut std::fs::File::create(out)?)?;
    Ok(())
}
