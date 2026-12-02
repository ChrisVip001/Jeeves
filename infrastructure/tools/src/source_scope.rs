//! A one-turn view over owner-selected local sources and one optional result file.

use crate::{Tool, ToolEffect, ToolRegistry};
use anyhow::{Context, Result, anyhow, ensure};
use jeeves_protocol::LocalSourceScope;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Component, Path},
    sync::Arc,
};

const MAX_SOURCES: usize = 64;
const MAX_PACKET_BYTES: usize = 512 * 1024;

#[derive(Clone)]
pub struct LocalSources {
    files: Arc<BTreeMap<String, String>>,
    output: Option<Arc<secure::Output>>,
    verify_quotes: bool,
}

impl LocalSources {
    pub fn bind(cwd: &Path, scope: &LocalSourceScope) -> Result<Self> {
        ensure!(
            !scope.verify_quotes.unwrap_or_default() || scope.output_path.is_some(),
            "Quote verification requires an output filename"
        );
        ensure!(
            (1..=MAX_SOURCES).contains(&scope.source_paths.len()),
            "Select between 1 and {MAX_SOURCES} local source files"
        );
        let root = secure::open_root(cwd).context("Cannot open the selected working directory")?;
        let mut files = BTreeMap::new();
        let mut identities = Vec::new();
        let mut bytes = 0;
        for name in &scope.source_paths {
            let path = relative_file(name)?;
            let name = path
                .to_str()
                .ok_or_else(|| anyhow!("Invalid source path"))?;
            ensure!(!files.contains_key(name), "Duplicate source path: {name}");
            let (text, identity) = secure::read(&root, path)
                .with_context(|| format!("Cannot bind local source {name}"))?;
            bytes += text.len();
            ensure!(
                bytes <= MAX_PACKET_BYTES,
                "Local source packet is too large"
            );
            files.insert(name.to_owned(), text);
            identities.push(identity);
        }

        let output = scope
            .output_path
            .as_deref()
            .map(|name| {
                let path = relative_file(name)?;
                ensure!(
                    path.components().count() == 1,
                    "Use a plain output filename"
                );
                ensure!(!files.contains_key(name), "Output overlaps a source file");
                secure::Output::new(root, name.to_owned(), identities).map(Arc::new)
            })
            .transpose()?;
        Ok(Self {
            files: Arc::new(files),
            output,
            verify_quotes: scope.verify_quotes.unwrap_or_default(),
        })
    }

    pub fn verified_output(&self) -> Option<&str> {
        self.output
            .as_ref()
            .filter(|_| self.verify_quotes)
            .map(|output| output.name.as_str())
    }

    pub fn snapshot(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    pub fn tools(&self, registry: &ToolRegistry) -> Result<ToolRegistry> {
        ensure!(
            self.output.is_none() || registry.get("write_file").is_some(),
            "Writing the selected result requires file writes to be enabled"
        );
        let mut view = ToolRegistry {
            policy: registry.policy.clone(),
            resources: registry.resources.clone(),
            ..ToolRegistry::default()
        };
        let listing = self
            .files
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        view.register_with_effect(
            Tool {
                name: "glob".into(),
                description: "List the owner-authorized source file paths.".into(),
                input_schema: json!({"type":"object","additionalProperties":false}),
                handler: Arc::new(move |_, _| {
                    let listing = listing.clone();
                    Box::pin(async move { Ok(listing) })
                }),
            },
            ToolEffect::Read,
        );
        let files = self.files.clone();
        view.register_with_effect(
            Tool {
                name: "read_file".into(),
                description: "Read one frozen source from the paths returned by glob.".into(),
                input_schema: json!({"type":"object","properties":{
                    "path":{"type":"string"}
                },"required":["path"],"additionalProperties":false}),
                handler: Arc::new(move |_, args| {
                    let files = files.clone();
                    Box::pin(async move {
                        let path = crate::require_str(&args, "path")?;
                        files.get(&path).cloned().ok_or_else(|| {
                            anyhow!("Path is outside the owner's local source scope")
                        })
                    })
                }),
            },
            ToolEffect::Read,
        );
        if let Some(output) = &self.output {
            let output = output.clone();
            view.register_exclusive(Tool {
                name: "write_file".into(),
                description: format!("Write the result to the authorized file {}.", output.name),
                input_schema: json!({"type":"object","properties":{
                        "path":{"type":"string","enum":[output.name]},
                        "content":{"type":"string"}
                    },"required":["path","content"],"additionalProperties":false}),
                handler: Arc::new(move |_, args| {
                    let output = output.clone();
                    Box::pin(async move {
                        let path = crate::require_str(&args, "path")?;
                        ensure!(
                            path == output.name,
                            "This file is outside the owner's output scope"
                        );
                        let content = args["content"]
                            .as_str()
                            .ok_or_else(|| anyhow!("Expected string content"))?
                            .to_owned();
                        crate::fs_write::check_content(&content, "content")?;
                        tokio::task::spawn_blocking(move || {
                            output.write(&content)?;
                            Ok(format!("Wrote {}", output.name))
                        })
                        .await?
                    })
                }),
            });
        }
        Ok(view)
    }
}

fn relative_file(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    ensure!(
        !name.is_empty()
            && !name.contains('\\')
            && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "Expected a relative file path without path traversal"
    );
    Ok(path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn output_cannot_replace_an_alias_of_a_bound_source() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let source = root.join("Source.txt");
        std::fs::write(&source, "authorized source").unwrap();
        let scope = |name: &str| LocalSourceScope {
            source_paths: vec!["Source.txt".into()],
            output_path: Some(name.into()),
            verify_quotes: None,
        };
        if root.join("source.txt").exists() {
            assert!(LocalSources::bind(root, &scope("source.txt")).is_err());
        }
        let bound = LocalSources::bind(root, &scope("result.txt")).unwrap();
        std::fs::hard_link(&source, root.join("result.txt")).unwrap();
        assert!(bound.output.unwrap().write("overwritten").is_err());
        assert_eq!(
            std::fs::read_to_string(source).unwrap(),
            "authorized source"
        );
    }
}

#[cfg(unix)]
mod secure {
    use super::*;
    use rustix::{
        fd::OwnedFd,
        fs::{
            AtFlags, FileType, Mode, OFlags, Stat, fstat, open, openat, renameat, statat, unlinkat,
        },
    };
    use std::{
        fs::File,
        io::{Read, Write},
        os::unix::fs::MetadataExt,
        sync::atomic::{AtomicU64, Ordering},
    };

    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const READ: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);
    const CREATE: OFlags = OFlags::WRONLY
        .union(OFlags::CREATE)
        .union(OFlags::EXCL)
        .union(OFlags::CLOEXEC);
    const PRIVATE: Mode = Mode::RUSR.union(Mode::WUSR);

    pub fn open_root(cwd: &Path) -> Result<OwnedFd> {
        let cwd = cwd.canonicalize()?;
        let expected = std::fs::metadata(&cwd)?;
        let root = File::from(open(&cwd, DIR, Mode::empty())?);
        let actual = root.metadata()?;
        ensure!(
            expected.dev() == actual.dev() && expected.ino() == actual.ino(),
            "Selected working directory changed during admission"
        );
        Ok(root.into())
    }

    pub struct Identity(Stat);

    pub fn read(root: &OwnedFd, path: &Path) -> Result<(String, Identity)> {
        let mut parent = rustix::io::dup(root)?;
        for part in path.parent().into_iter().flat_map(Path::iter) {
            parent = openat(&parent, part, DIR, Mode::empty())?;
        }
        let file = File::from(openat(
            &parent,
            path.file_name().expect("validated relative file"),
            READ,
            Mode::empty(),
        )?);
        let metadata = fstat(&file)?;
        ensure!(
            FileType::from_raw_mode(metadata.st_mode) == FileType::RegularFile
                && metadata.st_nlink == 1,
            "Source must be a regular file without hard links"
        );
        let limit = crate::fs::READ_MAX_BYTES;
        let mut text = String::new();
        file.take(limit as u64 + 1).read_to_string(&mut text)?;
        ensure!(
            text.len() <= limit && !text.contains('\0'),
            "Source exceeds the supported text limits"
        );
        Ok((text, Identity(metadata)))
    }

    pub struct Output {
        pub name: String,
        root: OwnedFd,
        sources: Vec<Identity>,
    }

    impl Output {
        pub fn new(root: OwnedFd, name: String, sources: Vec<Identity>) -> Result<Self> {
            let output = Self {
                root,
                name,
                sources,
            };
            output.check()?;
            Ok(output)
        }

        fn check(&self) -> Result<()> {
            match statat(&self.root, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(meta) => {
                    ensure!(
                        FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile,
                        "Output path must be a regular file or absent"
                    );
                    ensure!(
                        !self
                            .sources
                            .iter()
                            .any(|s| s.0.st_dev == meta.st_dev && s.0.st_ino == meta.st_ino),
                        "Output overlaps a source file"
                    );
                }
                Err(rustix::io::Errno::NOENT) => {}
                Err(error) => return Err(error.into()),
            }
            Ok(())
        }

        pub fn write(&self, content: &str) -> Result<()> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            self.check()?;
            let temp = format!(
                ".jeeves-output-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let mut file = File::from(openat(&self.root, temp.as_str(), CREATE, PRIVATE)?);
            let result = file
                .write_all(content.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(anyhow::Error::from)
                .and_then(|_| {
                    Ok(renameat(
                        &self.root,
                        temp.as_str(),
                        &self.root,
                        self.name.as_str(),
                    )?)
                });
            if result.is_err() {
                let _ = unlinkat(&self.root, temp.as_str(), AtFlags::empty());
            }
            result
        }
    }
}

#[cfg(not(unix))]
mod secure {
    use super::*;

    fn unavailable() -> anyhow::Error {
        anyhow!("Local source scope is unavailable on this platform")
    }

    pub fn open_root(_: &Path) -> Result<()> {
        Err(unavailable())
    }

    pub struct Identity;

    pub fn read(_: &(), _: &Path) -> Result<(String, Identity)> {
        Err(unavailable())
    }

    pub struct Output {
        pub name: String,
    }

    impl Output {
        pub fn new(_: (), _: String, _: Vec<Identity>) -> Result<Self> {
            Err(unavailable())
        }

        pub fn write(&self, _: &str) -> Result<()> {
            Err(unavailable())
        }
    }
}
