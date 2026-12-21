use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
};

use super::files::{parent, scratch_name, SystemFiles};
use crate::{
    core::board_workflow::Workflow,
    ports::{Files, GitHub},
    usecases::board_protocol,
};

pub(super) struct Checkout {
    root: PathBuf,
    repo: String,
    workflow: Workflow,
    milestone: Option<String>,
    git: PathBuf,
    pub work: PathBuf,
    base: String,
    retained: Option<String>,
    target_base: String,
    superseded: Option<(String, String)>,
    runtime: PathBuf,
    scope: Vec<String>,
    private: Vec<String>,
    projected: BTreeMap<String, bool>,
    deleted: BTreeMap<String, bool>,
    tracked: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct ExcludedPaths {
    pub refused: Vec<String>,
    pub dropped: Vec<String>,
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Checkout {
    pub fn create(
        state: &Path,
        repo: &str,
        workflow: &Workflow,
        milestone: Option<&str>,
        scope: Vec<String>,
        private: Vec<String>,
    ) -> io::Result<Self> {
        if scope.is_empty() {
            return Err(invalid(
                "Pin board.source_paths before sharing a checkout with the worker",
            ));
        }
        if !workflow.branch.starts_with("card/") {
            return Err(invalid("Board workflow branch must be under card/"));
        }
        let root = state.join(scratch_name("run"));
        let _parent = parent(&root, true)?;
        DirBuilder::new().mode(0o700).create(&root)?;
        let mut checkout = Self {
            git: root.join("publisher"),
            work: root.join("work"),
            runtime: root.join("runtime"),
            root,
            repo: repo.into(),
            workflow: workflow.clone(),
            milestone: milestone.map(str::to_owned),
            base: String::new(),
            retained: None,
            superseded: None,
            target_base: String::new(),
            scope,
            private,
            projected: BTreeMap::new(),
            deleted: BTreeMap::new(),
            tracked: BTreeSet::new(),
        };
        let url = checkout.url();
        git(
            &checkout.root,
            &[
                "clone",
                "--quiet",
                "--no-checkout",
                "--no-tags",
                "--single-branch",
                "--branch",
                &workflow.base,
                "--",
                &url,
                "publisher",
            ],
            None,
        )?;
        checkout.target_base = sha(
            &checkout.git,
            &format!("refs/remotes/origin/{}", workflow.base),
        )?;
        let target = format!("refs/heads/{}", workflow.target);
        let target_tip = remote_tip(&checkout.git, &target)?
            .ok_or_else(|| invalid("Workflow target is missing"))?;
        if target_tip != checkout.target_base {
            return Err(invalid(format!(
                "Target moved before retry; retained work is untouched: {}",
                workflow.branch
            )));
        }
        checkout.base = checkout.target_base.clone();
        let branch = format!("refs/heads/{}", workflow.branch);
        if remote_tip(&checkout.git, &branch)?.is_some() {
            let fetched = format!("refs/board/retained/{}", checkout.workflow.branch);
            git(
                &checkout.git,
                &[
                    "fetch",
                    "--no-tags",
                    "origin",
                    &format!("{branch}:{fetched}"),
                ],
                None,
            )?;
            let retained = sha(&checkout.git, &fetched)?;
            if remote_tip(&checkout.git, &branch)?.as_deref() != Some(&retained) {
                return Err(invalid(format!(
                    "Workflow branch changed while reading; retained work untouched: {} ({retained})",
                    workflow.branch
                )));
            }
            let message = git(
                &checkout.git,
                &["show", "-s", "--format=%B", &retained],
                None,
            )?;
            let message = String::from_utf8_lossy(&message);
            let bound = message
                .trim_end_matches(['\r', '\n'])
                .lines()
                .last()
                .and_then(|line| line.strip_prefix("Storm-Milestone: "));
            if bound == milestone {
                checkout.resume(&retained)?;
                checkout.retained = Some(retained);
            } else if let Some(old) = bound.filter(|id| {
                milestone.is_some() && id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                checkout.superseded = Some((old.to_owned(), retained));
            } else {
                return Err(invalid(format!(
                    "Retained {} is not bound to this milestone; branch left untouched",
                    workflow.branch
                )));
            }
        }
        if milestone.is_some() && checkout.retained.is_none() {
            let tree = sha(&checkout.git, &format!("{}^{{tree}}", checkout.target_base))?;
            checkout.base = checkout.commit_tree(
                &tree,
                &["-p", &checkout.target_base],
                "Start Storm epic milestone",
                milestone,
            )?;
        }
        DirBuilder::new().mode(0o700).create(&checkout.work)?;
        DirBuilder::new().mode(0o700).create(&checkout.runtime)?;
        checkout.project()?;
        Ok(checkout)
    }

    fn resume(&mut self, retained: &str) -> io::Result<()> {
        let fork = String::from_utf8(git(
            &self.git,
            &["merge-base", &self.target_base, retained],
            None,
        )?)
        .map_err(|_| invalid("Invalid retry base"))?;
        let fork = fork.trim();
        self.validate_retained(fork, retained)?;
        self.base = if fork == self.target_base {
            retained.to_owned()
        } else if self.workflow.rebase {
            let base = self.rebase_retained(fork, retained)?;
            let target = self.target_base.clone();
            self.validate_retained(&target, &base)?;
            base
        } else {
            return Err(invalid(
                "Workflow does not rebase; retained work is untouched",
            ));
        };
        Ok(())
    }

    pub fn runtime_state(&self) -> &Path {
        &self.runtime
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn url(&self) -> String {
        format!("https://github.com/{}.git", self.repo)
    }

    fn validate_retained(&mut self, fork: &str, retained: &str) -> io::Result<()> {
        self.deleted.clear();
        let target_tree = git(&self.git, &["ls-tree", "-r", "-z", &self.target_base], None)?;
        for row in records(&target_tree)? {
            let Some((_, name)) = row.split_once('\t') else {
                return Err(invalid("Invalid target source tree"));
            };
            self.tracked.insert(name.to_owned());
        }
        let raw = git(
            &self.git,
            &[
                "diff",
                "--raw",
                "--no-abbrev",
                "-z",
                "--no-renames",
                fork,
                retained,
            ],
            None,
        )?;
        let mut rows = records(&raw)?;
        while let Some(metadata) = rows.next() {
            let name = rows
                .next()
                .ok_or_else(|| invalid("Invalid retained diff path"))?;
            let fields: Vec<_> = metadata.split_ascii_whitespace().collect();
            let deletion = matches!(
                fields.as_slice(),
                [":100644" | ":100755", "000000", _, _, "D"]
            );
            if !deletion
                && (fields.len() != 5
                    || !matches!(fields[0], ":000000" | ":100644" | ":100755")
                    || !matches!(fields[1], "100644" | "100755")
                    || (fields[0] == ":000000" && fields[1] != "100644")
                    || (fields[0] != ":000000" && &fields[0][1..] != fields[1])
                    || !valid_sha(fields[3]))
            {
                return Err(invalid(
                    "Retained work changes file types or modes; branch kept",
                ));
            }
            if !deletion {
                let bytes = git(&self.git, &["cat-file", "blob", fields[3]], None)?;
                if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
                    return Err(invalid(
                        "Retained work contains non-text changes; branch kept",
                    ));
                }
            }
            let allowed = self.writable_path(name)
                && !self
                    .tracked
                    .iter()
                    .any(|old| old != name && paths_overlap(old, name));
            if !allowed {
                return Err(invalid(format!(
                    "Retained work crosses current source policy; branch kept ({name})"
                )));
            }
            if deletion {
                self.deleted.insert(name.to_owned(), fields[0] == ":100755");
            }
        }
        Ok(())
    }

    fn writable_path(&self, name: &str) -> bool {
        self.in_scope(name)
            && !matches!(
                name.rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str(),
                "agents.md" | "claude.md" | "startup.md"
            )
    }

    fn rebase_retained(&self, fork: &str, retained: &str) -> io::Result<String> {
        let patch = git(
            &self.git,
            &[
                "diff",
                "--no-ext-diff",
                "--no-renames",
                "--binary",
                fork,
                retained,
            ],
            None,
        )?;
        git(&self.git, &["read-tree", &self.target_base], None)?;
        if !patch.is_empty() {
            git(
                &self.git,
                &["apply", "--cached", "--3way", "--whitespace=nowarn", "-"],
                Some(&patch),
            )
            .map_err(|_| {
                invalid("Retry conflicts with the latest target; retained branch is untouched")
            })?;
        }
        let tree = String::from_utf8(git(&self.git, &["write-tree"], None)?)
            .map_err(|_| invalid("Invalid rebased tree"))?;
        self.commit_tree(
            tree.trim(),
            &["-p", &self.target_base, "-p", retained],
            "Replay retained Storm card",
            self.milestone.as_deref(),
        )
    }

    fn project(&mut self) -> io::Result<()> {
        let tree = git(
            &self.git,
            &["ls-tree", "-r", "--name-only", "-z", &self.base],
            None,
        )?;
        self.tracked.extend(records(&tree)?.map(str::to_owned));
        for (name, executable) in self.materialize(&self.base, &self.work)? {
            self.projected.insert(name, executable);
        }
        if self.projected.is_empty() && self.retained.is_none() {
            return Err(invalid("The board checkout has no shareable source paths"));
        }
        Ok(())
    }

    pub fn check_projection(&self, revision: &str) -> io::Result<PathBuf> {
        let directory = self.root.join("checks");
        DirBuilder::new().mode(0o700).create(&directory)?;
        self.materialize(revision, &directory)?;
        Ok(directory)
    }

    pub(super) fn verify_check_script(&self, revision: &str, path: &Path) -> io::Result<()> {
        let path = path
            .to_str()
            .filter(|path| self.in_scope(path))
            .ok_or_else(|| invalid("Required check script is outside the projected checkout"))?;
        let entry = |rev| git(&self.git, &["ls-tree", rev, "--", path], None);
        let base = entry(&self.target_base)?;
        if !base.starts_with(b"100755 blob ") || base != entry(revision)? {
            return Err(invalid(
                "Required ./check.sh must match the executable on the workflow target",
            ));
        }
        Ok(())
    }

    fn materialize(&self, revision: &str, directory: &Path) -> io::Result<Vec<(String, bool)>> {
        let tree = git(&self.git, &["ls-tree", "-r", "-z", revision], None)?;
        let mut files = Vec::new();
        for row in records(&tree)? {
            let (meta, name) = row
                .split_once('\t')
                .ok_or_else(|| invalid("Invalid source tree record"))?;
            if !self.in_scope(name) {
                continue;
            }
            let Some((mode, object)) = meta.split_once(" blob ") else {
                continue;
            };
            if !matches!(mode, "100644" | "100755") || !valid_sha(object) {
                continue;
            }
            let bytes = git(&self.git, &["cat-file", "blob", object], None)?;
            let executable = mode == "100755";
            SystemFiles.replace(
                &directory.join(name),
                None,
                &bytes,
                if executable { 0o700 } else { 0o600 },
            )?;
            files.push((name.to_owned(), executable));
        }
        Ok(files)
    }

    fn in_scope(&self, name: &str) -> bool {
        let top = name.split('/').next().unwrap_or_default();
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./ -".contains(&b))
            && name
                .split('/')
                .all(|segment| !segment.is_empty() && !segment.starts_with('.'))
            && !self
                .private
                .iter()
                .any(|root| root.eq_ignore_ascii_case(top))
            && !matches!(
                name.rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .as_deref(),
                Some(
                    "pem"
                        | "key"
                        | "p12"
                        | "pfx"
                        | "jks"
                        | "keystore"
                        | "pdf"
                        | "doc"
                        | "docx"
                        | "xls"
                        | "xlsx"
                        | "csv"
                )
            )
            && self.scope.iter().any(|root| {
                name == root
                    || name
                        .strip_prefix(root)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            })
    }

    fn editable(&self, name: &str) -> bool {
        self.writable_path(name)
            && (self.projected.contains_key(name)
                || self.deleted.contains_key(name)
                || !self.overlaps_tracked(name))
    }

    fn overlaps_tracked(&self, name: &str) -> bool {
        self.tracked
            .iter()
            .any(|tracked| paths_overlap(tracked, name))
    }

    fn exclude_path(&self, name: &str, excluded: &mut ExcludedPaths) {
        let paths = if name.eq_ignore_ascii_case(".git") || self.overlaps_tracked(name) {
            &mut excluded.refused
        } else {
            &mut excluded.dropped
        };
        paths.push(name.to_owned());
    }

    pub fn freeze(&self) -> io::Result<(Vec<u8>, ExcludedPaths)> {
        let mut paths = Vec::new();
        let mut missing: BTreeSet<_> = self.projected.keys().map(String::as_str).collect();
        let mut pending = vec![self.work.clone()];
        let mut excluded = ExcludedPaths::default();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                let name = path
                    .strip_prefix(&self.work)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(|| invalid("Non-text path in candidate"))?;
                let meta = fs::symlink_metadata(&path)?;
                let was_projected = missing.remove(name);
                if name == ".git" && meta.is_dir() && fs::read_dir(&path)?.next().is_none() {
                    continue;
                }
                if meta.is_dir() {
                    if was_projected {
                        excluded.refused.push(name.to_owned());
                    } else if name.split('/').any(|p| p.starts_with('.')) {
                        self.exclude_path(name, &mut excluded);
                    } else {
                        pending.push(path);
                    }
                    continue;
                }
                if !meta.is_file() || meta.nlink() != 1 {
                    excluded.refused.push(name.to_owned());
                    continue;
                }
                if !self.in_scope(name) || (!was_projected && !self.writable_path(name)) {
                    self.exclude_path(name, &mut excluded);
                    continue;
                }
                let bytes = SystemFiles.read(&path)?;
                let expected_exec = self.projected.get(name).copied();
                let projected = expected_exec.is_some();
                let expected_exec = expected_exec
                    .or_else(|| self.deleted.get(name).copied())
                    .unwrap_or(false);
                if (meta.permissions().mode() & 0o111 != 0) != expected_exec {
                    excluded.refused.push(name.to_owned());
                    continue;
                }
                let original = if projected {
                    Some(git(
                        &self.git,
                        &["show", &format!("{}:{name}", self.base)],
                        None,
                    )?)
                } else {
                    None
                };
                if original.as_ref() == Some(&bytes) {
                    continue;
                }
                if !self.editable(name) {
                    excluded.refused.push(name.to_owned());
                    continue;
                }
                if (bytes.contains(&0) || std::str::from_utf8(&bytes).is_err())
                    && !(self.deleted.contains_key(name)
                        && bytes
                            == git(
                                &self.git,
                                &["show", &format!("{}:{name}", self.target_base)],
                                None,
                            )?)
                {
                    excluded.refused.push(name.to_owned());
                    continue;
                }
                paths.push((name.to_owned(), bytes, expected_exec));
            }
        }
        git(&self.git, &["read-tree", &self.base], None)?;
        for name in missing {
            if self.writable_path(name)
                && !excluded
                    .refused
                    .iter()
                    .any(|path| paths_overlap(path, name))
            {
                git(
                    &self.git,
                    &["update-index", "--force-remove", "--", name],
                    None,
                )?;
            } else {
                excluded.refused.push(name.to_owned());
            }
        }
        for (name, contents, executable) in paths {
            let object = String::from_utf8(git(
                &self.git,
                &["hash-object", "-w", "--stdin", "--no-filters"],
                Some(&contents),
            )?)
            .map_err(|_| invalid("Git returned a non-text object identity"))?;
            let object = object.trim();
            if !valid_sha(object) {
                return Err(invalid("Git returned an invalid object identity"));
            }
            let mode = if executable { "100755" } else { "100644" };
            git(
                &self.git,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("{mode},{object},{name}"),
                ],
                None,
            )?;
        }
        let patch = git(
            &self.git,
            &[
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-renames",
                "--binary",
                &self.target_base,
            ],
            None,
        )?;
        excluded.refused.sort();
        excluded.refused.dedup();
        excluded.dropped.sort();
        Ok((patch, excluded))
    }

    pub fn changes_target(&self, revision: &str) -> io::Result<bool> {
        Ok(sha(&self.git, &format!("{revision}^{{tree}}"))?
            != sha(&self.git, &format!("{}^{{tree}}", self.target_base))?)
    }

    fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        title: &str,
        milestone: Option<&str>,
    ) -> io::Result<String> {
        let subject: String = title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(72)
            .collect();
        let mut args = vec![
            "-c",
            "user.name=Storm",
            "-c",
            "user.email=storm@users.noreply.github.com",
            "-c",
            "commit.gpgSign=false",
            "commit-tree",
            tree,
        ];
        args.extend_from_slice(parents);
        args.extend(["-m", &subject]);
        let trailer;
        if let Some(id) = milestone {
            trailer = format!("Storm-Milestone: {id}");
            args.extend(["-m", &trailer]);
        }
        let result = git(&self.git, &args, None)?;
        let result =
            String::from_utf8(result).map_err(|_| invalid("Invalid Git commit identity"))?;
        if !valid_sha(result.trim()) {
            return Err(invalid("Invalid Git commit identity"));
        }
        Ok(result.trim().into())
    }

    pub fn checkpoint(&self, parent: &str, title: &str) -> io::Result<String> {
        let tree = String::from_utf8(git(&self.git, &["write-tree"], None)?)
            .map_err(|_| invalid("Invalid Git tree identity"))?;
        if tree.trim() == sha(&self.git, &format!("{parent}^{{tree}}"))? {
            return Ok(parent.to_owned());
        }
        self.commit_tree(
            tree.trim(),
            &["-p", parent],
            title,
            self.milestone.as_deref(),
        )
    }

    pub fn retained_tip(&self) -> Option<&str> {
        self.retained.as_deref()
    }

    pub fn keep(
        &self,
        remote: &dyn GitHub,
        candidate: &str,
        expected: Option<&str>,
        confirm: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<String> {
        let candidate = candidate.trim();
        if !valid_sha(candidate) || sha(&self.git, candidate)? != candidate {
            return Err(invalid("Invalid board candidate"));
        }
        let branch = format!("refs/heads/{}", self.workflow.branch);
        if git(
            &self.git,
            &["merge-base", "--is-ancestor", &self.target_base, candidate],
            None,
        )
        .is_err()
        {
            return Err(invalid(
                "Candidate does not descend from selected target base",
            ));
        }
        if let Some((milestone, old)) = self.superseded.as_ref().filter(|_| expected.is_none()) {
            let mut width = 7;
            let archive = loop {
                let archive = format!("{branch}-{}", &milestone[..width]);
                if remote_tip(&self.git, &archive)?.is_none() {
                    break archive;
                }
                if width == milestone.len() {
                    return Err(invalid(format!("Archive branch already exists: {archive}")));
                }
                width += 1;
            };
            confirm()?;
            board_protocol::require_private(remote, &self.repo)?;
            self.push(&[
                "push",
                "--atomic",
                &format!("--force-with-lease={branch}:{old}"),
                &format!("--force-with-lease={archive}:"),
                "origin",
                &format!("{old}:{archive}"),
                &format!("{candidate}:{branch}"),
            ])?;
            if !read_tips(&self.git, "origin", &[&branch, &archive]).is_ok_and(|tips| {
                tips[0].as_deref() == Some(candidate) && tips[1].as_deref() == Some(old)
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Archived branch readback differed from requested refs; no further writes",
                ));
            }
            return Ok(format!("Kept {candidate} on {}", self.workflow.branch));
        }
        if remote_tip(&self.git, &branch)?.as_deref() != expected {
            return Err(invalid("Workflow branch moved; remote work is untouched"));
        }
        if expected == Some(candidate) {
            return Ok(format!("Kept {candidate} on {}", self.workflow.branch));
        }
        if let Some(old) = expected {
            git(
                &self.git,
                &["merge-base", "--is-ancestor", old, candidate],
                None,
            )
            .map_err(|_| invalid("Candidate does not contain the retained branch"))?;
        }
        confirm()?;
        board_protocol::require_private(remote, &self.repo)?;
        let lease = format!("--force-with-lease={branch}:{}", expected.unwrap_or(""));
        self.push(&["push", &lease, "origin", &format!("{candidate}:{branch}")])?;
        if !remote_tip(&self.git, &branch).is_ok_and(|tip| tip.as_deref() == Some(candidate)) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Kept branch readback differed from candidate; no further writes",
            ));
        }
        Ok(format!("Kept {candidate} on {}", self.workflow.branch))
    }

    pub fn land(
        &self,
        remote: &dyn GitHub,
        candidate: &str,
        title: &str,
        confirm: &dyn Fn() -> io::Result<()>,
        announce: &dyn Fn(&str, &str, &str) -> io::Result<()>,
    ) -> io::Result<String> {
        let candidate = candidate.trim();
        if !valid_sha(candidate) || sha(&self.git, candidate)? != candidate {
            return Err(invalid("Invalid board candidate"));
        }
        let branch = format!("refs/heads/{}", self.workflow.branch);
        let target = format!("refs/heads/{}", self.workflow.target);
        if remote_tip(&self.git, &branch)?.as_deref() != Some(candidate) {
            return Err(invalid(
                "Reviewed candidate is not the kept workflow branch",
            ));
        }
        let target_tip =
            remote_tip(&self.git, &target)?.ok_or_else(|| invalid("Workflow target is missing"))?;
        if target_tip != self.target_base {
            return Err(invalid(format!(
                "Target moved; kept work: https://github.com/{}/tree/{} ({candidate})",
                self.repo, self.workflow.branch
            )));
        }
        let checked_tree = sha(&self.git, &format!("{candidate}^{{tree}}"))?;
        // Publish the exact checked tree, not the retained branch's unchecked history.
        let landing_commit =
            self.commit_tree(&checked_tree, &["-p", &self.target_base], title, None)?;
        let target_lease = format!("--force-with-lease={target}:{}", self.target_base);
        let branch_lease = format!("--force-with-lease={branch}:{candidate}");
        let landing = format!("{landing_commit}:{target}");
        let delete = format!(":{branch}");
        confirm()?;
        announce(&self.workflow.target, &landing_commit, candidate)?;
        confirm()?;
        board_protocol::require_private(remote, &self.repo)?;
        self.push(&[
            "push",
            "--atomic",
            &target_lease,
            &branch_lease,
            "origin",
            &landing,
            &delete,
        ])?;
        if !read_tips(&self.git, "origin", &[&target, &branch])
            .is_ok_and(|tips| tips[0].as_deref() == Some(&landing_commit) && tips[1].is_none())
        {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Landing readback differed from requested refs; no further writes",
            ));
        }
        Ok(landing_commit)
    }

    fn push(&self, args: &[&str]) -> io::Result<()> {
        let actual = git(
            &self.git,
            &["remote", "get-url", "--push", "--all", "origin"],
            None,
        )?;
        if actual != format!("{}\n", self.url()).as_bytes() {
            return Err(invalid("Unexpected board push destination"));
        }
        git(&self.git, args, None).map(|_| ()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::Interrupted,
                "Git did not confirm the push; reconcile the private refs before retrying",
            )
        })
    }
}

fn git(path: &Path, args: &[&str], input: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let mut command = super::release_source::git(path, args);
    if args.first() == Some(&"apply") {
        // The work projection is not a Git checkout. Never discover an enclosing repository.
        let boundary = path
            .parent()
            .ok_or_else(|| invalid("Missing work projection parent"))?;
        command.env("GIT_CEILING_DIRECTORIES", boundary);
    }
    command.envs([
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "http.followRedirects"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ]);
    command.envs([
        ("GIT_ALLOW_PROTOCOL", "https"),
        ("GH_HOST", "github.com"),
        ("GH_PROMPT_DISABLED", "1"),
    ]);
    if let Some(input) = input {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let wrote = child
            .stdin
            .take()
            .ok_or_else(|| invalid("Git input unavailable"))?
            .write_all(input);
        let output = child.wait_with_output()?;
        wrote?;
        if output.status.success() {
            return Ok(output.stdout);
        }
    } else {
        let output = command.output()?;
        if output.status.success() {
            return Ok(output.stdout);
        }
    }
    Err(invalid(
        "Git did not complete in the isolated board checkout",
    ))
}

fn paths_overlap(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|tail| tail.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|tail| tail.starts_with('/'))
}

fn sha(path: &Path, reference: &str) -> io::Result<String> {
    let value = String::from_utf8(git(path, &["rev-parse", "--verify", reference], None)?)
        .map_err(|_| invalid("Invalid Git source identity"))?;
    if !valid_sha(value.trim()) {
        return Err(invalid("Invalid Git source identity"));
    }
    Ok(value.trim().into())
}

pub(super) fn origin_tips(repo: &str, branches: &[&str]) -> io::Result<Vec<Option<String>>> {
    let url = format!("https://github.com/{repo}.git");
    let refs: Vec<_> = branches
        .iter()
        .map(|branch| format!("refs/heads/{branch}"))
        .collect();
    read_tips(
        Path::new("/"),
        &url,
        &refs.iter().map(String::as_str).collect::<Vec<_>>(),
    )
}

fn remote_tip(root: &Path, reference: &str) -> io::Result<Option<String>> {
    Ok(read_tips(root, "origin", &[reference])?.pop().flatten())
}

fn read_tips(root: &Path, remote: &str, refs: &[&str]) -> io::Result<Vec<Option<String>>> {
    let mut args = vec!["ls-remote", "--refs", remote];
    args.extend_from_slice(refs);
    let value = git(root, &args, None)?;
    let value = std::str::from_utf8(&value).map_err(|_| invalid("Invalid Git remote identity"))?;
    let mut tips = vec![None; refs.len()];
    for row in value.lines() {
        let (sha, name) = row
            .split_once('\t')
            .ok_or_else(|| invalid("Invalid Git remote identity"))?;
        let position = refs
            .iter()
            .position(|reference| *reference == name)
            .filter(|&index| tips[index].is_none() && valid_sha(sha))
            .ok_or_else(|| invalid("Invalid Git remote identity"))?;
        tips[position] = Some(sha.into());
    }
    Ok(tips)
}

fn valid_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn records(data: &[u8]) -> io::Result<impl Iterator<Item = &str>> {
    std::str::from_utf8(data)
        .map(|text| text.split_terminator('\0'))
        .map_err(|_| invalid("Git returned non-text source paths"))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
