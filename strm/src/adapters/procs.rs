use std::ffi::OsStr;
use std::io;
use std::process::{Command, ExitStatus};

use crate::ports::Procs;

#[derive(Debug, Default)]
pub struct SystemProcs;

impl Procs for SystemProcs {
    fn run(&self, program: &OsStr, arguments: &[&OsStr]) -> io::Result<ExitStatus> {
        Command::new(program).args(arguments).status()
    }
}
