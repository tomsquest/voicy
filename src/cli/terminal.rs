//! What voicy prints on the terminal, and asks there.

use std::io::{BufRead as _, ErrorKind, Write as _};

/// Prints `text`, perhaps into a pipe closed early (`| head`).
pub fn print(text: &str) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Asks a yes or no question on the terminal; Enter answers `default`, and
/// no terminal (end of input) answers no.
pub fn ask(question: &str, default: bool) -> Result<bool, String> {
    let choices = if default { "[Y/n]" } else { "[y/N]" };
    let answer = read_answer(&format!("{question} {choices} "))?;
    Ok(match answer.as_deref() {
        None => false,
        Some("") => default,
        Some(answer) => matches!(answer.to_lowercase().as_str(), "y" | "yes"),
    })
}

/// Asks for a line on the terminal, trimmed; None at the end of input.
pub fn prompt(question: &str) -> Result<Option<String>, String> {
    read_answer(&format!("{question}\n> "))
}

fn read_answer(question: &str) -> Result<Option<String>, String> {
    print!("{question}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if read == 0 {
        println!();
        return Ok(None);
    }
    Ok(Some(answer.trim().to_owned()))
}
