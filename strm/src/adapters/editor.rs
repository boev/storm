use super::files::{scratch_name, SystemFiles};
use crate::ports::{Editor, Files};
use std::{
    env, fs,
    io::{self, Write},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::ExitStatusExt,
    },
    path::PathBuf,
    process::Command,
};

pub(crate) struct SystemEditor;

impl Editor for SystemEditor {
    fn edit(&self, contents: &[u8]) -> io::Result<Vec<u8>> {
        let editor = env::var("EDITOR").unwrap_or_else(|_| "vi".into());
        let words = arguments(&editor)?;
        let (program, flags) = words
            .split_first()
            .ok_or_else(|| io::Error::other("EDITOR is empty"))?;
        let directory = env::temp_dir()
            .canonicalize()?
            .join(scratch_name("config-edit"));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let scratch = Scratch(directory);
        let file = scratch.0.join("storm.yml");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)?
            .write_all(contents)?;
        let status = Command::new(program).args(flags).arg(&file).status()?;
        if !status.success() {
            let code = status
                .code()
                .or_else(|| status.signal().map(|signal| -signal))
                .unwrap_or(1);
            return Err(io::Error::other(format!(
                "editor exited with status {code}"
            )));
        }
        SystemFiles.read(&file)
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn arguments(editor: &str) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    let mut word = None::<String>;
    let mut quote = None;
    let mut chars = editor.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, ' ' | '\t' | '\r' | '\n') => result.extend(word.take()),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (Some(mark), c) if c == mark => quote = None,
            (None | Some('"'), '\\') => {
                let next = chars
                    .next()
                    .ok_or_else(|| io::Error::other("No escaped character"))?;
                let word = word.get_or_insert_with(String::new);
                if quote.is_some() && !matches!(next, '\\' | '"') {
                    word.push('\\');
                }
                word.push(next);
            }
            _ => word.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return Err(io::Error::other("No closing quotation"));
    }
    result.extend(word);
    Ok(result)
}
