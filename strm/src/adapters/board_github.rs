use std::{
    io::{self, Write},
    process::{Command, Stdio},
};

use crate::{
    core::{
        config_format::flow,
        yaml::{self, Value},
    },
    ports::GitHub,
};

pub(crate) struct Gh;

impl GitHub for Gh {
    fn rest(
        &self,
        method: &str,
        endpoint: &str,
        body: Option<&Value>,
        paginate: bool,
    ) -> io::Result<Value> {
        if !matches!(method, "GET" | "POST" | "DELETE" | "PATCH")
            || endpoint.is_empty()
            || endpoint.starts_with(['/', '-'])
            || endpoint.contains("..")
        {
            return Err(io::Error::other("Invalid GitHub API request"));
        }
        let mut command = Command::new("/usr/bin/timeout");
        command
            .args([
                "30s",
                "gh",
                "api",
                "--hostname",
                "github.com",
                "--method",
                method,
            ])
            .current_dir("/")
            .env("GH_HOST", "github.com")
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if paginate {
            command.args(["--paginate", "--slurp"]);
        }
        if body.is_some() {
            command.args(["--input", "-"]).stdin(Stdio::piped());
        }
        let mut child = command
            .arg(endpoint)
            .spawn()
            .map_err(|_| io::Error::other("Install the GitHub CLI (gh) and sign in first"))?;
        let write = if let (Some(mut stdin), Some(body)) = (child.stdin.take(), body) {
            stdin.write_all(flow(body, true).as_bytes())
        } else {
            Ok(())
        };
        let output = child.wait_with_output()?;
        if write.is_err() || !output.status.success() {
            return Err(io::Error::other(
                "GitHub request failed; check sign-in and board access",
            ));
        }
        let bytes = output.stdout;
        if bytes.is_empty() && method == "DELETE" {
            return Ok(Value::Null);
        }
        let value = yaml::parse_bytes(&bytes).map_err(|_| {
            io::Error::other(
                "GitHub returned an unreadable response; check the board before retrying",
            )
        })?;
        if !paginate {
            return Ok(value);
        }
        let malformed = || io::Error::other("GitHub returned invalid paginated data");
        let Value::Sequence(pages) = value else {
            return Err(malformed());
        };
        let mut rows = Vec::new();
        for page in pages {
            let Value::Sequence(page) = page else {
                return Err(malformed());
            };
            rows.extend(page);
        }
        Ok(Value::Sequence(rows))
    }

    fn graphql(&self, query: &str, variables: Value) -> io::Result<Value> {
        let payload = Value::Mapping(
            [
                ("query".into(), Value::String(query.into())),
                ("variables".into(), variables),
            ]
            .into_iter()
            .collect(),
        );
        let Value::Mapping(mut response) = self.rest("POST", "graphql", Some(&payload), false)?
        else {
            return Err(io::Error::other(
                "GitHub returned an invalid Projects response",
            ));
        };
        match response.get("errors") {
            None => (),
            Some(Value::Sequence(errors)) if errors.is_empty() => (),
            Some(Value::Sequence(errors)) if errors.iter().any(|error| matches!(error,
                Value::Mapping(fields) if matches!(fields.get("type"), Some(Value::String(kind)) if kind == "INSUFFICIENT_SCOPES"))) => {
                return Err(io::Error::other("GitHub Projects needs permission: run gh auth refresh --hostname github.com --scopes project"));
            }
            Some(_) => return Err(io::Error::other("GitHub Projects request failed; check the board before retrying")),
        }
        response
            .remove("data")
            .filter(|value| matches!(value, Value::Mapping(_)))
            .ok_or_else(|| {
                io::Error::other("GitHub Projects request failed; check the board before retrying")
            })
    }
}
