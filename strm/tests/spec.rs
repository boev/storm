#[derive(Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub arguments: &'static [&'static str],
    pub exit_code: i32,
    pub stdout_contains: Vec<&'static str>,
    pub stderr_contains: Vec<&'static str>,
}

pub struct Given {
    name: &'static str,
}
pub struct When {
    name: &'static str,
    arguments: &'static [&'static str],
}
pub struct Then {
    name: &'static str,
    arguments: &'static [&'static str],
    exit_code: i32,
    stdout_contains: Vec<&'static str>,
    stderr_contains: Vec<&'static str>,
}

pub fn given(name: &'static str) -> Given {
    Given { name }
}

impl Given {
    pub fn when(self, arguments: &'static [&'static str]) -> When {
        When {
            name: self.name,
            arguments,
        }
    }
}

impl When {
    pub fn then(self) -> Then {
        Then {
            name: self.name,
            arguments: self.arguments,
            exit_code: 0,
            stdout_contains: Vec::new(),
            stderr_contains: Vec::new(),
        }
    }
}

impl Then {
    pub fn exits(mut self, code: i32) -> Self {
        self.exit_code = code;
        self
    }
    pub fn stdout_contains(mut self, text: &'static str) -> Self {
        self.stdout_contains.push(text);
        self
    }
    pub fn stderr_contains(mut self, text: &'static str) -> Self {
        self.stderr_contains.push(text);
        self
    }
    pub fn build(self) -> Scenario {
        Scenario {
            name: self.name,
            arguments: self.arguments,
            exit_code: self.exit_code,
            stdout_contains: self.stdout_contains,
            stderr_contains: self.stderr_contains,
        }
    }
}

pub fn scenarios() -> [Scenario; 3] {
    [
        given("version")
            .when(&["--version"])
            .then()
            .stdout_contains(concat!(
                "Storm AI ",
                env!("CARGO_PKG_VERSION"),
                " · ",
                env!("STRM_BUILD_LABEL")
            ))
            .build(),
        given("unknown command")
            .when(&["strm-wp0-unknown"])
            .then()
            .exits(2)
            .stderr_contains("invalid choice: 'strm-wp0-unknown'")
            .stderr_contains("Run strm --help for usage.")
            .build(),
        given("help")
            .when(&["--help"])
            .then()
            .stdout_contains("usage: strm [--version] <command> ...")
            .stdout_contains("Show and edit configuration")
            .stdout_contains("Show the installed version")
            .build(),
    ]
}
