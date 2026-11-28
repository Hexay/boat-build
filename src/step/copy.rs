//! COPY/ADD on the box: one tar per step, built locally with entries at their destination paths.

use crate::context::Context;
use crate::plan::{Archive, Op, Payload};
use crate::shell::{REMOTE_DIR, sq};
use crate::{Error, Result};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn copy_remote_tar(index: usize) -> String {
    format!("{REMOTE_DIR}/copy-{index}.tar")
}

fn staged_dir(index: usize) -> String {
    format!("{REMOTE_DIR}/add-{index}")
}

fn staged_archive(index: usize, n: usize) -> String {
    format!("{}/{n}", staged_dir(index))
}

/// `--chown` as (user, group); a lone user is also the group, as in Docker.
fn owner(chown: Option<&str>) -> (String, String) {
    match chown {
        Some(c) => c.split_once(':').map_or((c.into(), c.into()), |(u, g)| (u.into(), g.into())),
        None => ("root".into(), "root".into()),
    }
}

/// Unpacks the step's tar at `/` as root (owner and mode come from the headers, see `copy_tar`), then each archive.
pub fn copy_extract(index: usize, op: &Op) -> Result<String> {
    let Op::Copy { archives, chown, .. } = op else { return Err(Error::new("copy_extract() needs a COPY op")) };
    let tar = sq(&copy_remote_tar(index));
    let mut cmds = vec![format!("sudo tar -xf {tar} -C / --same-owner --same-permissions && rm -f {tar}")];
    cmds.extend(archives.iter().enumerate().map(|(n, a)| unpack(&staged_archive(index, n), a, chown.as_deref())));
    if !archives.is_empty() {
        cmds.push(format!("sudo rm -rf {}", sq(&staged_dir(index))));
    }
    Ok(cmds.join(" && "))
}

/// GNU tar detects the compression itself. As in Docker, a file `tar` cannot list is copied as it is.
/// Tested on the listing, not the exit code: GNU tar lists a tiny non-tar file as an empty archive, with status 0.
fn unpack(staged: &str, a: &Archive, chown: Option<&str>) -> String {
    let (s, dir, file) = (sq(staged), sq(&a.dir), sq(&a.file_dest));
    let parent = sq(Path::new(&a.file_dest).parent().and_then(|p| p.to_str()).unwrap_or("/"));
    let extract = match chown {
        None => format!("sudo mkdir -p {dir} && sudo tar -xf {s} -C {dir}"),
        Some(c) => {
            let (u, g) = owner(Some(c));
            let tmp = sq(&format!("{staged}.d"));
            format!(
                "sudo mkdir -p {tmp} {dir} && sudo tar -xf {s} -C {tmp} && sudo chown -R {}:{} {tmp} && sudo cp -a {tmp}/. {dir}/",
                sq(&u),
                sq(&g)
            )
        }
    };
    format!(
        "{{ if sudo tar -tf {s} 2>/dev/null | grep -q .; then {extract}; else sudo mkdir -p {parent} && sudo mv {s} {file}; fi; }}"
    )
}

/// Builds the step's tar locally. `--chown` becomes the entries' user and group names, `--chmod` their mode;
/// otherwise files are root-owned with their context mode (heredocs 0644, URLs 0600), as in Docker. ADD archives
/// go to a staging path for `copy_extract`. Returns the number of entries.
pub fn copy_tar(ctx: &Context, index: usize, op: &Op, out: &Path) -> Result<usize> {
    let Op::Copy { srcs, dest, chown, chmod, archives, extras, .. } = op else {
        return Err(Error::new("copy_tar() needs a COPY op"));
    };
    let map = ctx.copy_map(srcs, dest)?;
    let (user, group) = owner(chown.as_deref());
    let mode =
        chmod.as_deref().map(|m| u32::from_str_radix(m, 8)).transpose().map_err(|_| Error::new("bad --chmod"))?;
    let header = |meta: Option<&std::fs::Metadata>| -> Result<tar::Header> {
        let mut h = tar::Header::new_gnu();
        if let Some(meta) = meta {
            h.set_metadata(meta);
        }
        h.set_uid(0);
        h.set_gid(0);
        h.set_username(&user).map_err(|e| Error::new(format!("--chown user: {e}")))?;
        h.set_groupname(&group).map_err(|e| Error::new(format!("--chown group: {e}")))?;
        Ok(h)
    };
    let mut tar = tar::Builder::new(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(out)?));
    tar.follow_symlinks(false);
    let staged: Vec<(String, String)> =
        archives.iter().enumerate().map(|(n, a)| (a.src.clone(), staged_archive(index, n))).collect();
    for (rel, dst) in map.iter().chain(&staged) {
        let src = ctx.root().join(rel);
        let meta = std::fs::symlink_metadata(&src)?;
        let mut h = header(Some(&meta))?;
        if let Some(m) = mode {
            h.set_mode(m);
        }
        let path = dst.trim_start_matches('/');
        if meta.file_type().is_symlink() {
            tar.append_link(&mut h, path, std::fs::read_link(&src)?)?;
        } else {
            tar.append_data(&mut h, path, std::fs::File::open(&src)?)?;
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    for e in extras {
        let mut h = header(None)?;
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(mode.unwrap_or(e.mode));
        h.set_mtime(now);
        let path = e.dest.trim_start_matches('/');
        match &e.payload {
            Payload::Inline(text) => {
                h.set_size(text.len() as u64);
                tar.append_data(&mut h, path, text.as_bytes())?;
            }
            Payload::Url { url, checksum } => {
                let f = ctx.downloads().verified(url, checksum.as_deref())?;
                h.set_size(f.bytes);
                tar.append_data(&mut h, path, std::fs::File::open(&f.path)?)?;
            }
        }
    }
    std::io::Write::flush(&mut tar.into_inner()?)?;
    Ok(map.len() + staged.len() + extras.len())
}
