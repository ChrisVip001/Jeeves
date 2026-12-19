//! Terminal input and connection helpers shared by the Jeeves CLIs.
use std::fs::File;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};

pub fn confirm(tty: &mut BufReader<File>, prompt: &str) -> io::Result<bool> {
    write!(tty.get_mut(), "{prompt}\nType yes to continue: ")?;
    tty.get_mut().flush()?;
    let mut line = String::new();
    tty.read_line(&mut line)?;
    Ok(line == "yes\n")
}

pub fn connect(vendor: &str, model: &str) -> io::Result<agent_local::Client> {
    if io::stdin().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pipe one line containing the API key to stdin. Interactive key entry is disabled.",
        ));
    }
    let mut key = String::new();
    io::stdin().read_line(&mut key)?;
    agent_local::model(vendor, model, key.trim_end_matches(['\r', '\n']))
}
