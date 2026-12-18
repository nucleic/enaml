use enaml_formatter::format;
use std::io::{self, Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().len() != 1 {
        return Err("enaml-format currently supports stdin only".into());
    }

    let mut source = String::new();
    io::stdin().read_to_string(&mut source)?;
    let formatted = format(&source)?;
    io::stdout().write_all(formatted.as_bytes())?;
    Ok(())
}
