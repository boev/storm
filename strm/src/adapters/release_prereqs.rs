use std::{fs, io, os::unix::fs::PermissionsExt, process::Command};

fn has_bwrap() -> bool {
    fs::metadata("/usr/bin/bwrap").is_ok_and(|f| f.is_file() && f.permissions().mode() & 0o111 != 0)
}

pub(crate) fn require_bwrap(allow_system_deps: bool) -> io::Result<()> {
    if has_bwrap() {
        return Ok(());
    }
    if !allow_system_deps {
        return Err(io::Error::other("Bubblewrap is required; run the installer with --system-deps or install bubblewrap first"));
    }
    let release = fs::read_to_string("/etc/os-release")?;
    let commands = packages(&release).ok_or_else(|| io::Error::other("Install bubblewrap with your distribution's package manager, then run the installer again"))?;
    for &(program, flags) in commands {
        let sudo = rustix::process::geteuid().as_raw() != 0;
        let mut command = if sudo {
            let mut command = Command::new("/usr/bin/sudo");
            command.arg(program);
            command
        } else {
            Command::new(program)
        };
        if !command.args(flags).status()?.success() {
            return Err(io::Error::other(
                "Could not install bubblewrap; no release activated",
            ));
        }
    }
    if !has_bwrap() {
        return Err(io::Error::other(
            "The package manager did not provide /usr/bin/bwrap; no release activated",
        ));
    }
    Ok(())
}

type PackageCommand = (&'static str, &'static [&'static str]);

fn packages(release: &str) -> Option<&'static [PackageCommand]> {
    for (key, value) in release.lines().filter_map(|line| line.split_once('=')) {
        if !matches!(key, "ID" | "ID_LIKE") {
            continue;
        }
        for id in value.trim_matches(['\'', '"']).split_whitespace() {
            match id {
                "ubuntu" | "debian" => {
                    return Some(&[
                        ("/usr/bin/apt-get", &["-qq", "update"]),
                        ("/usr/bin/apt-get", &["-qq", "install", "-y", "bubblewrap"]),
                    ])
                }
                "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => {
                    return Some(&[("/usr/bin/dnf", &["-q", "install", "-y", "bubblewrap"])])
                }
                _ => continue,
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opted_in_install_requests_only_bubblewrap_on_supported_linux() {
        let ubuntu = packages("ID=ubuntu\nID_LIKE=debian\n");
        assert_eq!(
            ubuntu,
            Some(
                &[
                    ("/usr/bin/apt-get", &["-qq", "update"][..]),
                    (
                        "/usr/bin/apt-get",
                        &["-qq", "install", "-y", "bubblewrap"][..]
                    )
                ][..]
            )
        );
        let fedora = packages("ID=fedora\n");
        assert_eq!(
            fedora,
            Some(&[("/usr/bin/dnf", &["-q", "install", "-y", "bubblewrap"][..])][..])
        );
        assert!(packages("ID=alpine\n").is_none());
    }
}
