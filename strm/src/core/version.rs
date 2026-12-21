pub const BUILD_LABEL: &str = env!("STRM_BUILD_LABEL");
const BUILD_KIND: &str = env!("STRM_BUILD_KIND");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Freshness {
    ReleaseCurrent,
    DevCurrent,
    DevDifferent,
    DevUnverified,
}

pub fn is_dev_build() -> bool {
    BUILD_KIND == "dev"
}

pub fn current_version() -> String {
    display_version(env!("CARGO_PKG_VERSION"), BUILD_LABEL)
}

pub fn display_version(version: &str, build: &str) -> String {
    format!("Storm AI {version} · {build}")
}

#[cfg(test)]
mod tests {
    use super::display_version;

    #[test]
    fn displays_version_and_local_build() {
        assert_eq!(display_version("0.9.0", "local"), "Storm AI 0.9.0 · local");
    }
}
