use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const EMBEDDED_FILES: &[&str] = &[
    "../controller/defaults.yml",
    "../controller/lock.json",
    "../controller/lib/banner.txt",
    "../controller/policy.json",
    "../controller/themes/dusk.json",
    "../packs/board/card-rule.json",
    "../packs/board/contract.yml",
    "../packs/board/SKILL.md",
];

fn main() {
    let Some(repo) = env!("CARGO_PKG_REPOSITORY").strip_prefix("https://github.com/") else {
        panic!("package repository must be a GitHub HTTPS URL");
    };
    let component = |s: &str| {
        !s.is_empty()
            && !matches!(s, "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
    };
    assert!(
        repo.split_once('/')
            .is_some_and(|(owner, name)| component(owner) && component(name)),
        "package repository must specify a lowercase owner and repository"
    );
    println!("cargo:rustc-env=STRM_REPOSITORY={repo}");
    for path in ["Cargo.toml", "Cargo.lock", "build.rs", "src", "tests"] {
        println!("cargo:rerun-if-changed={path}");
    }
    for path in EMBEDDED_FILES {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=STRM_DEV_BUILD");
    println!("cargo:rerun-if-env-changed=STRM_DEV_DIRTY");

    let is_local = env::var("PROFILE").as_deref() == Ok("debug");
    let is_dev = env::var_os("STRM_DEV_BUILD").as_deref() == Some(OsStr::new("1"));
    let build_kind = if is_dev {
        "dev"
    } else if is_local {
        "local"
    } else {
        "release"
    };
    let label = if is_dev {
        for path in ["HEAD", "index", "refs", "packed-refs"] {
            if let Some(path) = git_path(path) {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        dev_label().unwrap_or_else(|| "local".into())
    } else {
        "local".into()
    };
    let tree = if is_dev && env::var("STRM_DEV_DIRTY").as_deref() == Ok("0") {
        // The product can be a standalone checkout or a subtree of a larger repo.
        git_output(&["rev-parse", "--verify", "HEAD:../"])
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .unwrap_or_default()
    } else {
        String::new()
    };
    println!("cargo:rustc-env=STRM_DEV_TREE={}", tree.trim());
    println!("cargo:rustc-env=STRM_BUILD_LABEL={label}");
    println!("cargo:rustc-env=STRM_BUILD_KIND={build_kind}");
}

fn dev_label() -> Option<String> {
    let dirty = match env::var("STRM_DEV_DIRTY").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => return None,
    };
    let output = git_output(&["rev-parse", "--short=7", "HEAD"])?;
    let commit = std::str::from_utf8(&output.stdout).ok()?.trim();
    if commit.len() < 7 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }

    // The installer probes Git before Cargo so mode-only edits also invalidate the label.
    let suffix = if dirty { "-dirty" } else { "" };
    Some(format!("dev.{commit}{suffix}"))
}

fn git_path(name: &str) -> Option<String> {
    let output = git_output(&["rev-parse", "--git-path", name])?;
    let value = std::str::from_utf8(&output.stdout).ok()?.trim();
    if value.is_empty() || value.contains('\n') || value.contains('\r') {
        return None;
    }
    let path = PathBuf::from(value);
    let path = if path.is_absolute() {
        path
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
    };
    Some(path.to_string_lossy().into_owned())
}

fn git_output(args: &[&str]) -> Option<Output> {
    git_output_at(Path::new(env!("CARGO_MANIFEST_DIR")), args)
}

fn git_output_at(directory: &Path, args: &[&str]) -> Option<Output> {
    let output = Command::new("git")
        .current_dir(directory)
        .args(args)
        .output()
        .ok()?;
    output.status.success().then_some(output)
}
